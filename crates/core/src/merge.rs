//! The merge rule of both indexes.
//!
//! Tantivy's `LogMergePolicy` has two problems for us.
//!
//! 1. No size limit. It merges all segments of one size level at once (8 or more), so segment sizes depend on
//!    chance: one merge can put most of an index into one segment. A query works on one segment per thread, so it
//!    then runs on about one thread. Seen in FINDINGS F21: one `traces/` segment held 86% of the summaries, and
//!    the list of all traces took twice as long.
//! 2. No time. It groups segments by size only. A commit of a bulk load makes one big and one small segment, next
//!    to each other in time; the big ones merged with big ones and the small with small, so two rows of segments
//!    covered the same time twice (F28, F29). A segment that covers one stretch of time, and no other segment
//!    covers it, can be skipped by a time filter and dropped as a whole file when it is older than the retention
//!    limit.
//!
//! This rule puts the segments in the order of their newest document and merges only neighbours in that order,
//! the way Lucene's `LogMergePolicy` does with its own order (Quickwit's rule: "a similar size, and a close time
//! span"). Size levels decide when: 8 neighbours of about one size make one segment of the next level. A cap
//! limits the result. A segment over half the cap is not merged again, unless a third of it is deleted.
//!
//! Retention (`Store::drop_before`) deletes the oldest documents. A segment wholly before the cutoff goes as a
//! file, with no merge. The one segment that crosses the cutoff keeps dead documents at its old end, and each
//! later drop adds some, until it is wholly old and goes too. Such a segment is not written again for its dead
//! documents, if all of it is old within 7 days. On 10 M spans with one drop per day, the rule "a third dead:
//! write it again" wrote 5.7 M documents again to drop 9.7 M; without it, none (ANU-37,
//! `results/retention-10m-daily*.json`). The price: the dead documents of that one segment stay on disk until it
//! goes.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use tantivy::index::SegmentId;
use tantivy::merge_policy::{MergeCandidate, MergePolicy};
use tantivy::{Index, SegmentMeta, SegmentReader};

/// A finished segment with more deleted documents than this share is written again, alone.
const DEAD_RATIO: f32 = 0.3;
/// A segment that crosses the retention cutoff keeps its dead documents if all of it is old within this time (ms):
/// 7 days. A store with little traffic can have a segment that covers months; that one is written again by the rule
/// above, so dropped spans do not stay in a file for months.
const RETIRE_WITHIN_MS: i64 = 7 * 86_400_000;
/// Neighbours per merge (Tantivy's default `min_num_segments`).
const MERGE_FACTOR: usize = 8;
/// A size level spans `MERGE_FACTOR ^ LEVEL_SPAN` = 4.8 times in documents (Lucene's `LEVEL_LOG_SPAN`). Tantivy's
/// levels span 1.7 times: too narrow to hold the two segment sizes of one commit.
const LEVEL_SPAN: f64 = 0.75;
/// All segments under this size are one level (Tantivy's default `min_layer_size`).
const MIN_LEVEL_DOCS: u32 = 10_000;
/// `Cap::Share` never goes below this: smaller indexes are searched on one thread anyway (`query.rs`, `run`).
const MIN_SHARE_DOCS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cap {
    /// No merge makes a segment with more documents than this.
    Docs(usize),
    /// The cap is all documents divided by this, so a query can use that many threads.
    Share(usize),
}

/// The times of a segment's oldest and newest document (ms), deleted ones included. None: not known, or the
/// segment has no document with a time.
pub(crate) type TimesOf = Arc<dyn Fn(&SegmentMeta) -> Option<(i64, i64)> + Send + Sync>;

/// A `TimesOf` that reads the smallest and the largest value of the column `field` from the segment's files, once
/// per segment. One of these lives as long as its index writer: a store makes a new `CappedMerges` when its cap
/// moves.
pub(crate) fn segment_times(index: Index, field: &'static str) -> TimesOf {
    let known: Mutex<HashMap<SegmentId, Option<(i64, i64)>>> = Mutex::new(HashMap::new());
    Arc::new(move |meta: &SegmentMeta| {
        if let Some(t) = known.lock().unwrap().get(&meta.id()) {
            return *t;
        }
        // A segment that cannot be read now (a merge just took its files) is not remembered.
        let col = SegmentReader::open(&index.segment(meta.clone())).ok()?.fast_fields().i64(field).ok()?;
        let t = (col.values.num_vals() > 0).then(|| (col.min_value(), col.max_value()));
        let mut known = known.lock().unwrap();
        if known.len() >= 100_000 {
            known.clear(); // ids of merged segments never come back; the live ones are read again
        }
        known.insert(meta.id(), t);
        t
    })
}

/// Every committed segment of the index. Tantivy gives a merge rule only the segments that no running merge
/// holds; the rule needs the others too, to see that two segments are not neighbours (`CappedMerges`).
pub(crate) type Committed = Arc<dyn Fn() -> Vec<SegmentMeta> + Send + Sync>;

/// A `Committed` that reads the index's `meta.json` (it is written before the merge rule is asked).
pub(crate) fn committed_of(index: Index) -> Committed {
    Arc::new(move || index.searchable_segment_metas().unwrap_or_default())
}

pub(crate) struct CappedMerges {
    cap: Cap,
    times: TimesOf,
    committed: Committed,
    /// The cutoff of the last retention drop (ms); `i64::MIN`: none. A segment with a document older than this is
    /// on its way out: it is not written again for its dead documents.
    retire_before: Arc<AtomicI64>,
}

impl std::fmt::Debug for CappedMerges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CappedMerges").field("cap", &self.cap).finish_non_exhaustive()
    }
}

impl CappedMerges {
    pub fn new(cap: Cap, times: TimesOf, committed: Committed, retire_before: Arc<AtomicI64>) -> CappedMerges {
        CappedMerges { cap, times, committed, retire_before }
    }

    fn cap(&self, segments: &[SegmentMeta]) -> usize {
        match self.cap {
            Cap::Docs(n) => n.max(2),
            Cap::Share(parts) => (segments.iter().map(|s| s.num_docs() as usize).sum::<usize>() / parts.max(1)).max(MIN_SHARE_DOCS),
        }
    }

    /// Is this segment worth writing again alone, to drop its deleted documents?
    fn dead(&self, s: &SegmentMeta) -> bool {
        if s.max_doc() == 0 || s.num_deleted_docs() as f32 / s.max_doc() as f32 <= DEAD_RATIO {
            return false;
        }
        // A segment that crosses the retention cutoff: its dead documents are the old ones, and the rest of it
        // gets old too, soon. It goes as a whole file then (module doc).
        let cutoff = self.retire_before.load(Relaxed);
        let retiring = (self.times)(s).is_some_and(|(oldest, newest)| oldest < cutoff && newest.saturating_sub(cutoff) <= RETIRE_WITHIN_MS);
        !retiring || crate::store::testing::REWRITE_RETIRING.load(Relaxed)
    }
}

/// The merges inside one run of neighbours (oldest first), all at most half the cap. Lucene's rule: take the size
/// level of the biggest segment from `start` on, and the last segment of that level; smaller segments between two
/// of the level go with them, because they are their neighbours. In that stretch each merge takes the next
/// `MERGE_FACTOR` neighbours, or fewer when the cap is reached. What is left at the end waits for the next segments.
///
/// 8 neighbours of a bulk load are just over half the cap, so the finished segments are half full. Waiting until
/// neighbours fill a part was tried: it leaves up to 15 small segments at the newest end, where most queries
/// look, and was slower at 10 M spans and no faster at 100 M (F29).
// ponytail: a few small segments with an old time, between two finished ones (a late import of old spans), wait for
// neighbours that may never come. Give such a run its own rule if `Store::segments` shows them pile up.
fn merge_run(run: &[&SegmentMeta], cap: usize, dead: &dyn Fn(&SegmentMeta) -> bool, out: &mut Vec<MergeCandidate>) {
    if let [one] = run {
        if dead(one) {
            out.push(MergeCandidate(vec![one.id()])); // no neighbour will take it: written again alone
        }
        return;
    }
    let levels: Vec<f64> = run.iter().map(|s| (s.num_docs().max(MIN_LEVEL_DOCS) as f64).ln() / (MERGE_FACTOR as f64).ln()).collect();
    let mut start = 0;
    while start < run.len() {
        let top = levels[start..].iter().copied().fold(f64::MIN, f64::max);
        let upto = (start..run.len()).rev().find(|&i| levels[i] >= top - LEVEL_SPAN).expect("the biggest is in its own level");
        let mut i = start;
        while i <= upto {
            let rest = &run[i..=upto];
            let most = rest.len().min(MERGE_FACTOR);
            let (mut n, mut sum) = (0, 0);
            while n < most && sum + rest[n].num_docs() as usize <= cap {
                sum += rest[n].num_docs() as usize;
                n += 1;
            }
            // `n < most`: the cap stopped it (never before two segments: each is at most half the cap).
            if n == most && n < MERGE_FACTOR {
                break; // too few neighbours yet
            }
            out.push(MergeCandidate(rest[..n].iter().map(|s| s.id()).collect()));
            i += n;
        }
        start = upto + 1;
    }
}

impl MergePolicy for CappedMerges {
    fn compute_merge_candidates(&self, segments: &[SegmentMeta]) -> Vec<MergeCandidate> {
        let cap = self.cap(segments);
        // Segments that a running merge holds are not in `segments`. Without them, the segments on both sides of
        // a running merge look like neighbours, and their merge covers the time of the one in between (seen on
        // 10 M spans: a segment over 43% of the time range). They stand in the order as walls.
        let listed: HashSet<SegmentId> = segments.iter().map(|s| s.id()).collect();
        let held: Vec<SegmentMeta> = (self.committed)().into_iter().filter(|s| !listed.contains(&s.id())).collect();
        // Oldest first, by the newest document. A segment with no known time counts as the newest.
        let time = |s: &SegmentMeta| (self.times)(s).map_or(i64::MAX, |t| t.1);
        let dead = |s: &SegmentMeta| self.dead(s);
        let mut order: Vec<(i64, SegmentId, Option<&SegmentMeta>)> = segments.iter().map(|s| (time(s), s.id(), Some(s))).collect();
        order.extend(held.iter().map(|s| (time(s), s.id(), None)));
        order.sort_by_key(|x| (x.0, x.1));
        let mut out = vec![];
        let mut run: Vec<&SegmentMeta> = vec![];
        for (_, _, s) in order {
            if let Some(s) = s {
                if s.num_docs() as usize <= cap / 2 {
                    run.push(s); // open: a merge with its neighbours also drops its deleted documents
                    continue;
                }
                // A finished segment is written again, alone, only to drop its deleted documents.
                if dead(s) {
                    out.push(MergeCandidate(vec![s.id()]));
                }
            }
            // A finished segment, or one in a running merge, ends the run: only neighbours merge.
            merge_run(&run, cap, &dead, &mut out);
            run.clear();
        }
        merge_run(&run, cap, &dead, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::merge_policy::LogMergePolicy;
    use tantivy::schema::{Schema, INDEXED};

    fn metas(sizes: &[u32]) -> (Index, Vec<SegmentMeta>) {
        let mut b = Schema::builder();
        b.add_u64_field("x", INDEXED);
        let index = Index::create_in_ram(b.build());
        let m = sizes.iter().map(|&n| index.new_segment_meta(SegmentId::generate_random(), n)).collect();
        (index, m)
    }

    fn none_held() -> Committed {
        Arc::new(Vec::new)
    }

    /// No times known: every segment counts as the newest, in the order of its id.
    fn no_time() -> TimesOf {
        Arc::new(|_| None)
    }

    /// All documents of segment i have the time `times[i]`.
    fn times_of(metas: &[SegmentMeta], times: &[i64]) -> TimesOf {
        let map: HashMap<SegmentId, i64> = metas.iter().map(|m| m.id()).zip(times.iter().copied()).collect();
        Arc::new(move |m| map.get(&m.id()).map(|t| (*t, *t)))
    }

    /// No retention drop yet.
    fn never() -> Arc<AtomicI64> {
        Arc::new(AtomicI64::new(i64::MIN))
    }

    fn docs_of(metas: &[SegmentMeta], c: &MergeCandidate) -> Vec<u32> {
        c.0.iter().map(|id| metas.iter().find(|m| m.id() == *id).unwrap().num_docs()).collect()
    }

    #[test]
    fn no_merge_goes_over_the_cap() {
        let (_i, m) = metas(&[30_000; 16]);
        let got = CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m);
        assert!(!got.is_empty());
        for c in &got {
            let d = docs_of(&m, c);
            assert!(d.len() >= 2 && d.iter().sum::<u32>() <= 100_000, "{d:?}");
        }
        // Tantivy's own rule makes one merge of all 16 (480,000 documents).
        let mut log = LogMergePolicy::default();
        log.set_max_docs_before_merge(100_000);
        assert_eq!(log.compute_merge_candidates(&m).iter().map(|c| c.0.len()).collect::<Vec<_>>(), vec![16]);
    }

    #[test]
    fn a_share_keeps_big_segments_out() {
        // 8 small segments next to one that holds most documents: the cap is 1/8 of all, the big one stays.
        // (The big one is the oldest. In the middle it would also cut the small ones into two runs that wait.)
        let (_i, m) = metas(&[750_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000]);
        let got = CappedMerges::new(Cap::Share(8), times_of(&m, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), none_held(), never()).compute_merge_candidates(&m);
        let cap = (750_000 + 8 * 15_000) / 8;
        assert!(!got.is_empty());
        for c in &got {
            let d = docs_of(&m, c);
            assert!(!d.contains(&750_000) && d.iter().sum::<u32>() as usize <= cap, "{d:?}");
        }
    }

    #[test]
    fn parts_are_neighbours_in_time_and_the_newest_end_waits() {
        // 10 segments of 30,000 documents, given in an order that is not the order of their times.
        let (_i, m) = metas(&[30_000; 10]);
        let times = [50, 10, 90, 30, 70, 20, 100, 40, 80, 60];
        let got = CappedMerges::new(Cap::Docs(100_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        let time = |id: &SegmentId| times[m.iter().position(|x| x.id() == *id).unwrap()];
        let mut parts: Vec<Vec<i64>> = got.iter().map(|c| { let mut t: Vec<i64> = c.0.iter().map(time).collect(); t.sort(); t }).collect();
        parts.sort();
        // Three full parts of three neighbours each. The newest one (time 100) is alone after them: it waits.
        assert_eq!(parts, [vec![10, 20, 30], vec![40, 50, 60], vec![70, 80, 90]]);
        // 8 neighbours that fit under the cap step up one level; 7 wait for the eighth.
        let (_i, m) = metas(&[10_000; 8]);
        let cap = Cap::Docs(100_000);
        let got = CappedMerges::new(cap, times_of(&m, &[8, 7, 6, 5, 4, 3, 2, 1]), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.iter().map(|c| c.0.len()).collect::<Vec<_>>(), vec![8]);
        assert!(CappedMerges::new(cap, times_of(&m[..7], &[7, 6, 5, 4, 3, 2, 1]), none_held(), never()).compute_merge_candidates(&m[..7]).is_empty());
    }

    #[test]
    fn neighbours_of_two_sizes_merge_together_and_a_big_one_does_not_pull_small_ones() {
        let time = |m: &[SegmentMeta], id: &SegmentId| m.iter().position(|x| x.id() == *id).unwrap() as i64;
        // A bulk load: each commit makes one segment of 180,000 and one of 90,000 documents. Tantivy's rule puts the
        // two sizes in two levels and merges each with its own kind; neighbours in time must go together.
        let sizes: Vec<u32> = (0..16).map(|i| if i % 2 == 0 { 180_000 } else { 90_000 }).collect();
        let (_i, m) = metas(&sizes);
        let times: Vec<i64> = (0..16).collect();
        let got = CappedMerges::new(Cap::Docs(3_000_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        let mut parts: Vec<Vec<i64>> = got.iter().map(|c| { let mut t: Vec<i64> = c.0.iter().map(|id| time(&m, id)).collect(); t.sort(); t }).collect();
        parts.sort();
        assert_eq!(parts, [(0..8).collect::<Vec<i64>>(), (8..16).collect()]);
        let mut log = LogMergePolicy::default();
        log.set_max_docs_before_merge(3_000_000);
        let by_size: Vec<Vec<u32>> = log.compute_merge_candidates(&m).iter().map(|c| docs_of(&m, c)).collect();
        assert!(by_size.iter().all(|d| d.iter().all(|n| *n == d[0])), "Tantivy merges each size apart: {by_size:?}");

        // A segment 100 times bigger than its 7 newer neighbours is not written again with them: they wait for
        // an eighth. With the eighth, the 8 small ones merge, without the big one.
        let (_i, m) = metas(&[1_000_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000]);
        let times: Vec<i64> = (0..9).collect();
        assert!(CappedMerges::new(Cap::Docs(3_000_000), times_of(&m[..8], &times), none_held(), never()).compute_merge_candidates(&m[..8]).is_empty());
        let got = CappedMerges::new(Cap::Docs(3_000_000), times_of(&m, &times), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.iter().map(|c| docs_of(&m, c)).collect::<Vec<_>>(), [vec![10_000; 8]]);
    }

    #[test]
    fn a_segment_in_a_running_merge_is_a_wall() {
        // 9 small segments in time order; the one in the middle (time 4) is in a running merge, so Tantivy does not
        // list it. The 4 before it and the 4 after it are not neighbours: no merge of 8 across it.
        let (_i, all) = metas(&[10_000; 9]);
        let times: Vec<i64> = (0..9).collect();
        let listed: Vec<SegmentMeta> = all.iter().enumerate().filter(|(i, _)| *i != 4).map(|(_, m)| m.clone()).collect();
        let every = all.clone();
        let committed: Committed = Arc::new(move || every.clone());
        let cap = Cap::Docs(1_000_000);
        assert!(CappedMerges::new(cap, times_of(&all, &times), committed, never()).compute_merge_candidates(&listed).is_empty());
        // Without the wall the same 8 look like one run and merge.
        assert_eq!(CappedMerges::new(cap, times_of(&all, &times), none_held(), never()).compute_merge_candidates(&listed).len(), 1);
    }

    #[test]
    fn open_segments_with_deletes_wait_for_their_neighbours() {
        // Live writes replace spans all the time, so small new segments are often a third dead. They are not
        // written again one by one (that made a live load 14% slower, F29): the merge with their neighbours
        // drops the dead documents.
        let (_i, m) = metas(&[10_000; 3]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(4_000, 1)).collect();
        let cap = Cap::Docs(1_000_000);
        assert!(CappedMerges::new(cap, times_of(&m, &[1, 2, 3]), none_held(), never()).compute_merge_candidates(&m).is_empty());
        // Alone between finished segments, no neighbour will come: then it is written again.
        assert_eq!(CappedMerges::new(cap, times_of(&m[..1], &[1]), none_held(), never()).compute_merge_candidates(&m[..1]).len(), 1);
    }

    #[test]
    fn a_segment_with_many_deletes_is_merged_alone() {
        let (_i, m) = metas(&[100_000]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let got = CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m);
        assert_eq!(got.len(), 1);
        // Without deletes nothing happens: one segment alone is never written again.
        let (_i, m) = metas(&[100_000]);
        assert!(CappedMerges::new(Cap::Docs(100_000), no_time(), none_held(), never()).compute_merge_candidates(&m).is_empty());
    }

    #[test]
    fn a_segment_that_crosses_the_retention_cutoff_keeps_its_dead_documents() {
        // Three finished segments, 40% dead each, with documents from time 10 to 19, 20 to 29 and 30 to 39.
        let (_i, m) = metas(&[100_000; 3]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let from: HashMap<SegmentId, i64> = m.iter().map(|s| s.id()).zip([10, 20, 30]).collect();
        let times: TimesOf = Arc::new(move |s| from.get(&s.id()).map(|t| (*t, *t + 9)));
        let rewritten = |cutoff: i64| {
            let got = CappedMerges::new(Cap::Docs(100_000), times.clone(), none_held(), Arc::new(AtomicI64::new(cutoff))).compute_merge_candidates(&m);
            let mut t: Vec<i64> = got.iter().map(|c| { assert_eq!(c.0.len(), 1); m.iter().position(|s| s.id() == c.0[0]).unwrap() as i64 }).collect();
            t.sort();
            t
        };
        assert_eq!(rewritten(i64::MIN), [0, 1, 2], "no retention: all three are written again");
        // The cutoff is at 25: the second segment crosses it (its dead documents are the old ones) and waits to go
        // as a file. The third has no old document: its dead documents come from deletes, so it is written again.
        // (The first is wholly old: the store's commit removes it before the rule is asked.)
        assert_eq!(rewritten(25), [2]);
        assert_eq!(rewritten(30), [2], "a segment that starts at the cutoff has no old document");
        // A segment that crosses the cutoff but stays for more than 7 days is written again: its dead documents
        // would stay in the file that long.
        let (_i, m) = metas(&[100_000]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let upto = |newest: i64| -> TimesOf { Arc::new(move |_| Some((0, newest))) };
        let rule = |t: TimesOf| CappedMerges::new(Cap::Docs(100_000), t, none_held(), Arc::new(AtomicI64::new(1000)));
        assert!(rule(upto(1000 + RETIRE_WITHIN_MS)).compute_merge_candidates(&m).is_empty());
        assert_eq!(rule(upto(1001 + RETIRE_WITHIN_MS)).compute_merge_candidates(&m).len(), 1);
    }
}
