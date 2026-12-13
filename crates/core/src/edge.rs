//! The ends of the time range of a sum (`group::aggregate`): the spans of a part of one hour.
//!
//! The whole hours of a sum come from the saved rows (rollup.rs), and the part of an hour at each end from the spans.
//! `started_at` has no terms (schema 12), so a range reads its column, and Tantivy asks the column for each candidate, one
//! at a time: "the tokens of the last 7 days" read the time of every second span of the segment that holds the hour where
//! the 7 days start, to find the few hundred spans of that hour. So the price of the query was the size of that segment.
//!
//! Here the first query with an end in a segment keeps the first and the last time of each block of `BLOCK` documents, for
//! about the price of one such query, and from then on a query reads only the blocks that can hold its part of the hour. A
//! segment holds its spans in about the order of their times, so these are few. (Spans in no order of time: every block is
//! read, for less than before, because a block is read as one.)

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use tantivy::columnar::Column;
use tantivy::index::SegmentId;
use tantivy::query::{BooleanQuery, ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{DocId, DocSet, Score, SegmentReader, TERMINATED};

use crate::span::f;

pub(crate) const BLOCK: u32 = 512;
/// The blocks that the process keeps, of every segment of every store: 16 MB. Over it, all are forgotten.
// ponytail: forget all; an LRU if one process sums over more than 500 million spans in segments that hold an end
const KEEP: usize = 1 << 20;

/// The first and the last time of each block of a segment.
pub(crate) type Blocks = Arc<[(i64, i64)]>;

/// By segment: its id is its own in the world, and its columns never change.
static KNOWN: LazyLock<Mutex<HashMap<SegmentId, Blocks>>> = LazyLock::new(Default::default);

/// The documents of `q` with `from <= started_at < to`.
pub(crate) fn within(q: Box<dyn Query>, from: i64, to: i64) -> Box<dyn Query> {
    Box::new(BooleanQuery::intersection(vec![q, Box::new(Edge { from, to })]))
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    from: i64,
    to: i64,
}

impl Query for Edge {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(*self))
    }
}

impl Weight for Edge {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let times = seg.fast_fields().i64(f::STARTED_AT)?;
        if times.max_value() < self.from || times.min_value() >= self.to {
            return Ok(Box::new(EmptyScorer));
        }
        let blocks = blocks_of(seg, &times);
        let cost = BLOCK * blocks.iter().filter(|b| self.reads(b)).count() as u32;
        let mut docs = EdgeDocs { edge: *self, times, max_doc: seg.max_doc(), blocks, next: 0, docs: Vec::new(), at: 0, cost };
        docs.load();
        Ok(Box::new(ConstScorer::new(docs, boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        let t = seg.fast_fields().i64(f::STARTED_AT)?.first(doc);
        Ok(Explanation::new_with_string(format!("{t:?} in {self:?}"), 1.0))
    }
}

impl Edge {
    /// Can the block hold a document of the range?
    fn reads(&self, (first, last): &(i64, i64)) -> bool {
        *last >= self.from && *first < self.to
    }
}

/// The times of the documents from `start`, at most `BLOCK` of them. None: a document with no time (a span has one).
fn read(times: &Column<i64>, start: DocId, max_doc: DocId, out: &mut Vec<Option<i64>>) {
    let docs: Vec<DocId> = (start..max_doc.min(start + BLOCK)).collect();
    out.clear();
    out.resize(docs.len(), None);
    times.first_vals(&docs, out);
}

pub(crate) fn blocks_of(seg: &SegmentReader, times: &Column<i64>) -> Blocks {
    if let Some(b) = KNOWN.lock().unwrap().get(&seg.segment_id()) {
        return b.clone();
    }
    let mut now = Vec::new();
    let blocks: Blocks = (0..seg.max_doc())
        .step_by(BLOCK as usize)
        .map(|start| {
            read(times, start, seg.max_doc(), &mut now);
            now.iter().flatten().fold((i64::MAX, i64::MIN), |(first, last), &t| (first.min(t), last.max(t)))
        })
        .collect();
    let mut known = KNOWN.lock().unwrap();
    if known.values().map(|b| b.len()).sum::<usize>() + blocks.len() > KEEP {
        known.clear();
    }
    known.insert(seg.segment_id(), blocks.clone());
    blocks
}

struct EdgeDocs {
    edge: Edge,
    times: Column<i64>,
    max_doc: DocId,
    blocks: Blocks,
    /// The block to look at after the one that `docs` came from.
    next: usize,
    /// The documents of one block, and the place in it. Empty: the end.
    docs: Vec<DocId>,
    at: usize,
    cost: u32,
}

impl EdgeDocs {
    /// Goes to the next block that has a document of the range.
    fn load(&mut self) {
        (self.docs, self.at) = (Vec::new(), 0);
        let mut now = Vec::new();
        while self.docs.is_empty() && self.next < self.blocks.len() {
            if self.edge.reads(&self.blocks[self.next]) {
                let start = self.next as u32 * BLOCK;
                read(&self.times, start, self.max_doc, &mut now);
                let Edge { from, to } = self.edge;
                self.docs.extend((start..).zip(&now).filter(|(_, t)| t.is_some_and(|t| t >= from && t < to)).map(|(doc, _)| doc));
            }
            self.next += 1;
        }
    }
}

impl DocSet for EdgeDocs {
    fn advance(&mut self) -> DocId {
        self.at += 1;
        if self.at >= self.docs.len() {
            self.load();
        }
        self.doc()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        let block = (target / BLOCK) as usize;
        if block >= self.next {
            self.next = block;
            self.load();
        }
        while self.doc() < target {
            self.advance();
        }
        self.doc()
    }

    fn doc(&self) -> DocId {
        self.docs.get(self.at).copied().unwrap_or(TERMINATED)
    }

    fn size_hint(&self) -> u32 {
        self.cost
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Bound;

    use tantivy::collector::{Count, DocSetCollector};
    use tantivy::query::{AllQuery, RangeQuery, TermQuery};
    use tantivy::schema::{IndexRecordOption, Schema, FAST, STRING};
    use tantivy::{doc, Index, IndexWriter, Term};

    use super::*;

    /// The answers of Tantivy's own range, for spans in order of time, in almost that order and in none; alone and with
    /// a frequent and a rare condition; with deleted documents; for ranges in, at and outside the ends of the blocks.
    #[test]
    fn the_same_documents_as_a_range_of_tantivy() {
        let mut schema = Schema::builder();
        let (time, kind) = (schema.add_i64_field(f::STARTED_AT, FAST), schema.add_text_field("kind", STRING));
        let index = Index::create_in_ram(schema.build());
        let mut w: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
        w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        let mut seed = 7u64;
        let mut rnd = |n: i64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as i64 % n
        };
        let mut ends = vec![0, 3_000];
        for (n, mix) in [(5_000, 0), (5_000, 300), (3_000, 1_000_000), (BLOCK as i64, 0), (BLOCK as i64 + 1, 5), (1, 0)] {
            for i in 0..n {
                let t = i * 10 + rnd(mix + 1);
                w.add_document(doc!(time => t, kind => ["many", "some", "rare"][usize::from(i % 2 == 0) + usize::from(i % 700 == 0)])).unwrap();
                if i % 512 < 2 || i == n - 1 {
                    ends.push(t);
                }
            }
            w.commit().unwrap();
        }
        w.delete_query(Box::new(RangeQuery::new(Bound::Included(Term::from_field_i64(time, 20_000)), Bound::Excluded(Term::from_field_i64(time, 20_300))))).unwrap();
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        assert_eq!(s.segment_readers().len(), 6);
        let term = |v: &str| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(kind, v), IndexRecordOption::Basic)) };
        let mut found = 0;
        for i in 0..1_200 {
            let from = ends[rnd(ends.len() as i64) as usize] + rnd(3) - 1;
            let to = if i % 3 == 0 { ends[rnd(ends.len() as i64) as usize] + rnd(3) - 1 } else { from + rnd(4_000) };
            let conditions: [Box<dyn Query>; 4] = [Box::new(AllQuery), term("many"), term("some"), term("rare")];
            for q in conditions {
                let range = RangeQuery::new(Bound::Included(Term::from_field_i64(time, from)), Bound::Excluded(Term::from_field_i64(time, to)));
                let want = s.search(&BooleanQuery::intersection(vec![q.box_clone(), Box::new(range)]), &DocSetCollector).unwrap();
                let got = within(q, from, to);
                assert_eq!(s.search(&*got, &DocSetCollector).unwrap(), want, "{from}..{to} {got:?}");
                assert_eq!(s.search(&*got, &Count).unwrap(), want.len());
                found += want.len();
            }
        }
        assert!(found > 100_000, "{found}");
    }
}
