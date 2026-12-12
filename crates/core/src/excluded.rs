//! The `not` side of a query, asked the way that Tantivy's scorers want to be asked.
//!
//! Tantivy 0.27's `Exclude` (`query/exclude.rs`) calls `seek_danger(doc)` of the excluded scorer for every document of
//! the other side, also for one that lies BEFORE the place of the excluded scorer. Some scorers check that this never
//! happens, in a build with debug assertions or overflow checks: a phrase (`phrase_scorer.rs:578`) and a range
//! (`fast_field_range_doc_set.rs:113`). Such a build is what a user of the crate gets from `cargo run` and
//! `cargo test`: there "every span without this phrase" stopped the program. A release build has no such check, and its
//! answers were right (ANU-139, docs/FINDINGS.md F-R-3). The main branch of Tantivy has the same code (2026-12-12).
//!
//! `Excluded` keeps the first document that the scorer can still have, and answers every document before it alone.

use tantivy::query::{AllScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{DocId, DocSet, Score, SeekDangerResult, SegmentReader, Term};

/// The query of a `not`: the same documents as the query in it.
#[derive(Debug)]
pub(crate) struct Excluded(pub(crate) Box<dyn Query>);

impl Clone for Excluded {
    fn clone(&self) -> Self {
        Excluded(self.0.box_clone())
    }
}

impl Query for Excluded {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(ExcludedWeight(self.0.weight(scoring)?)))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.0.query_terms(visitor)
    }
}

struct ExcludedWeight(Box<dyn Weight>);

impl Weight for ExcludedWeight {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let inner = self.0.scorer(seg, boost)?;
        if inner.is::<EmptyScorer>() || inner.is::<AllScorer>() {
            return Ok(inner); // Tantivy looks for these two by type, and takes them out of the query
        }
        let next = inner.doc();
        Ok(Box::new(ExcludedScorer { inner, next }))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.0.explain(seg, doc)
    }

    fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
        self.0.count(seg)
    }
}

struct ExcludedScorer {
    inner: Box<dyn Scorer>,
    /// No document from the last one asked for to this one (without it) is in `inner`.
    next: DocId,
}

impl DocSet for ExcludedScorer {
    fn advance(&mut self) -> DocId {
        self.next = self.inner.advance();
        self.next
    }

    fn seek(&mut self, target: DocId) -> DocId {
        self.next = self.inner.seek(target);
        self.next
    }

    fn seek_danger(&mut self, target: DocId) -> SeekDangerResult {
        if target < self.next {
            return SeekDangerResult::SeekLowerBound(self.next);
        }
        let found = self.inner.seek_danger(target);
        self.next = match found {
            SeekDangerResult::Found => target,
            SeekDangerResult::SeekLowerBound(next) => next,
        };
        found
    }

    fn doc(&self) -> DocId {
        self.inner.doc()
    }

    fn size_hint(&self) -> u32 {
        self.inner.size_hint()
    }

    fn cost(&self) -> u64 {
        self.inner.cost()
    }
}

impl Scorer for ExcludedScorer {
    fn score(&mut self) -> Score {
        self.inner.score()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::collector::DocSetCollector;
    use tantivy::query::{AllQuery, ConstScorer};
    use tantivy::schema::{Schema, STRING};
    use tantivy::{Index, IndexWriter, TantivyDocument, TERMINATED};

    /// Documents 5, 6, 9 and 40 of a segment. It refuses, in every build, what `DocSet::seek_danger` forbids: a target
    /// before its own place, and a target that is not after the last one.
    #[derive(Clone, Debug)]
    struct Strict;
    struct StrictSet {
        docs: Vec<DocId>,
        at: usize,
        last: Option<DocId>,
    }

    impl Query for Strict {
        fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
            Ok(Box::new(Strict))
        }
    }
    impl Weight for Strict {
        fn scorer(&self, _: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
            Ok(Box::new(ConstScorer::new(StrictSet { docs: vec![5, 6, 9, 40], at: 0, last: None }, boost)))
        }
        fn explain(&self, _: &SegmentReader, _: DocId) -> tantivy::Result<Explanation> {
            unreachable!()
        }
    }
    impl DocSet for StrictSet {
        fn advance(&mut self) -> DocId {
            self.at += 1;
            self.doc()
        }
        fn doc(&self) -> DocId {
            self.docs.get(self.at).copied().unwrap_or(TERMINATED)
        }
        fn size_hint(&self) -> u32 {
            4
        }
        fn seek_danger(&mut self, target: DocId) -> SeekDangerResult {
            assert!(target >= self.doc(), "asked for {target}, and the scorer is at {}", self.doc());
            assert!(self.last.is_none_or(|l| target > l), "asked for {target} after {:?}", self.last);
            self.last = Some(target);
            match self.seek(target) {
                d if d == target => SeekDangerResult::Found,
                d => SeekDangerResult::SeekLowerBound(d),
            }
        }
    }

    fn index(docs: usize) -> Index {
        let mut schema = Schema::builder();
        schema.add_text_field("x", STRING);
        let index = Index::create_in_ram(schema.build());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        for _ in 0..docs {
            w.add_document(TantivyDocument::default()).unwrap();
        }
        w.commit().unwrap();
        index
    }

    /// The `not` of every filter (`query::all_of`) keeps the rules of `seek_danger`. Without `Excluded` Tantivy asks
    /// for document 0 while the scorer is at 5: this test fails in a release build too.
    #[test]
    fn a_not_never_asks_for_a_document_before_the_place_of_its_scorer() {
        let s = index(50).reader().unwrap().searcher();
        let q = crate::query::all_of(Vec::new(), vec![Box::new(Strict)], Box::new(AllQuery));
        let mut got: Vec<DocId> = s.search(&*q, &DocSetCollector).unwrap().into_iter().map(|a| a.doc_id).collect();
        got.sort_unstable();
        assert_eq!(got, (0..50).filter(|d| ![5, 6, 9, 40].contains(d)).collect::<Vec<_>>());
    }
}
