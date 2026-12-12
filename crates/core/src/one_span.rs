//! The delete of one span: what the index keeps in memory for every `upsert` of a stored span, until the next commit
//! (and for as long as a merge runs).
//!
//! An intersection of two `TermQuery` took 2.1 KB: Tantivy prepares a query when it gets the delete, and a prepared
//! `TermQuery` has a table of 256 scores, also when nothing is scored. A second load of 810,000 spans into a full store
//! held 1.7 GB of them (ANU-131, F-G-1). This one holds the two ids and finds the documents when it is asked.

use std::fmt;

use tantivy::postings::SegmentPostings;
use tantivy::query::{EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocId, DocSet, SegmentReader, TERMINATED, Term};

/// What one such delete takes: the two ids, and its place in Tantivy's list. (Its span id is in `Pending::replaced` too.)
pub(crate) const DELETE_BYTES: usize = 256;

/// The documents of one span: those with this trace id and this span id.
#[derive(Clone)]
pub(crate) struct OneSpan {
    trace: Term,
    span: Term,
}

impl OneSpan {
    /// `fields`: the trace id and the span id.
    pub fn new(fields: [Field; 2], trace_id: &str, span_id: &str) -> OneSpan {
        OneSpan { trace: Term::from_field_text(fields[0], trace_id), span: Term::from_field_text(fields[1], span_id) }
    }
}

impl fmt::Debug for OneSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneSpan")
    }
}

impl Query for OneSpan {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for OneSpan {
    /// Only for a delete, which asks for the documents (below).
    fn scorer(&self, _: &SegmentReader, _: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        Err(tantivy::TantivyError::InternalError("the delete of one span has no scorer".into()))
    }

    fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
        Ok(Explanation::new("OneSpan", 1.0))
    }

    fn for_each_no_score(&self, seg: &SegmentReader, docs: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        let list = |term: &Term| -> tantivy::Result<Option<SegmentPostings>> { Ok(seg.inverted_index(term.field())?.read_postings(term, IndexRecordOption::Basic)?) };
        // The span id first: most segments do not have it.
        let Some(mut span) = list(&self.span)? else { return Ok(()) };
        let Some(mut trace) = list(&self.trace)? else { return Ok(()) };
        let mut doc = span.doc();
        while doc != TERMINATED {
            // `seek` gives the first document from `doc` on. Never back: each list is asked for what the other has.
            let of_trace = if trace.doc() < doc { trace.seek(doc) } else { trace.doc() };
            if of_trace == doc {
                docs(&[doc]);
                doc = span.advance();
            } else {
                doc = if of_trace == TERMINATED { TERMINATED } else { span.seek(of_trace) };
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tantivy::query::{BooleanQuery, TermQuery};
    use tantivy::schema::{STRING, Schema};
    use tantivy::{Index, IndexWriter, TantivyDocument};

    use super::*;

    /// The same documents as the intersection of the two terms, in segments where the ids of the two fields meet in
    /// every way: short and long lists (over 128 documents: more than one block), the same span id in many traces,
    /// more than one copy of a span, ids that are not there.
    #[test]
    fn finds_what_the_intersection_finds() {
        let mut schema = Schema::builder();
        let fields = [schema.add_text_field("trace", STRING), schema.add_text_field("span", STRING)];
        let index = Index::create_in_ram(schema.build());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
        let mut n = 7u64;
        let mut some = |of: u64| {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (n >> 33) % of
        };
        for docs in [1, 300, 5_000] {
            for _ in 0..docs {
                // Trace 0 and span 0 have half of the documents each.
                let (t, s) = (if some(2) == 0 { 0 } else { some(40) }, if some(2) == 0 { 0 } else { some(60) });
                let mut d = TantivyDocument::new();
                d.add_text(fields[0], format!("t{t}"));
                d.add_text(fields[1], format!("s{s}"));
                w.add_document(d).unwrap();
            }
            w.commit().unwrap();
        }
        let searcher = index.reader().unwrap().searcher();
        let of = |q: &dyn Query| -> Vec<Vec<DocId>> {
            let weight = q.weight(EnableScoring::disabled_from_searcher(&searcher)).unwrap();
            let each = |seg: &SegmentReader| {
                let mut all = Vec::new();
                weight.for_each_no_score(seg, &mut |d| all.extend_from_slice(d)).unwrap();
                all
            };
            searcher.segment_readers().iter().map(each).collect()
        };
        let mut found = 0;
        for t in 0..42 {
            for s in 0..62 {
                let (t, s) = (format!("t{t}"), format!("s{s}"));
                let term = |f: usize, v: &str| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(fields[f], v), IndexRecordOption::Basic)) };
                let want = of(&BooleanQuery::intersection(vec![term(0, &t), term(1, &s)]));
                assert_eq!(of(&OneSpan::new(fields, &t, &s)), want, "{t} {s}");
                found += want.concat().len();
            }
        }
        assert_eq!(found, 5_301, "every document has one pair of ids");
    }
}
