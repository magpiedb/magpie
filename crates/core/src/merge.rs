//! The merge rule of both indexes.
//!
//! Tantivy's `LogMergePolicy` merges all segments of one size level at once (8 or more), and the result has no
//! size limit. So segment sizes depend on chance: one merge can put most of an index into one segment. A query
//! works on one segment per thread, so it then runs on about one thread. Seen in FINDINGS F21: one `traces/`
//! segment held 86% of the summaries, and the list of all traces took twice as long.
//!
//! This rule keeps Tantivy's size levels, but splits each of its merges into parts whose result stays under a
//! cap. A segment over half the cap is not merged again, unless a third of it is deleted.

use std::collections::HashMap;

use tantivy::index::SegmentId;
use tantivy::merge_policy::{LogMergePolicy, MergeCandidate, MergePolicy};
use tantivy::SegmentMeta;

/// A segment with more deleted documents than this share is merged again, alone if it must.
const DEAD_RATIO: f32 = 0.3;
/// `Cap::Share` never goes below this: smaller indexes are searched on one thread anyway (`query.rs`, `run`).
const MIN_SHARE_DOCS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cap {
    /// No merge makes a segment with more documents than this.
    Docs(usize),
    /// The cap is all documents divided by this, so a query can use that many threads.
    Share(usize),
}

#[derive(Debug)]
pub(crate) struct CappedMerges {
    levels: LogMergePolicy,
    cap: Cap,
}

impl CappedMerges {
    pub fn new(cap: Cap) -> CappedMerges {
        let mut levels = LogMergePolicy::default();
        levels.set_max_docs_before_merge(usize::MAX); // the cap below does this job
        levels.set_del_docs_ratio_before_merge(DEAD_RATIO);
        CappedMerges { levels, cap }
    }

    fn cap(&self, segments: &[SegmentMeta]) -> usize {
        match self.cap {
            Cap::Docs(n) => n.max(2),
            Cap::Share(parts) => (segments.iter().map(|s| s.num_docs() as usize).sum::<usize>() / parts.max(1)).max(MIN_SHARE_DOCS),
        }
    }
}

fn dead(s: &SegmentMeta) -> bool {
    s.max_doc() > 0 && s.num_deleted_docs() as f32 / s.max_doc() as f32 > DEAD_RATIO
}

impl MergePolicy for CappedMerges {
    fn compute_merge_candidates(&self, segments: &[SegmentMeta]) -> Vec<MergeCandidate> {
        let cap = self.cap(segments);
        let open: Vec<SegmentMeta> = segments.iter().filter(|s| s.num_docs() as usize <= cap / 2 || dead(s)).cloned().collect();
        let by_id: HashMap<SegmentId, &SegmentMeta> = open.iter().map(|s| (s.id(), s)).collect();
        let mut out = vec![];
        for MergeCandidate(ids) in self.levels.compute_merge_candidates(&open) {
            let mut level: Vec<&SegmentMeta> = ids.iter().filter_map(|id| by_id.get(id).copied()).collect();
            level.sort_by_key(|s| std::cmp::Reverse(s.num_docs()));
            // First fit, biggest first: each segment goes into the first part that has room for it.
            // ponytail: parts by size, not by time; time-adjacent parts would let time filters skip more segments (ANU-35).
            let mut parts: Vec<(usize, Vec<&SegmentMeta>)> = vec![];
            for s in level {
                let n = s.num_docs() as usize;
                match parts.iter_mut().find(|(sum, _)| sum + n <= cap) {
                    Some((sum, p)) => {
                        *sum += n;
                        p.push(s);
                    }
                    None => parts.push((n, vec![s])),
                }
            }
            // A segment alone is written again only to drop its deleted documents.
            out.extend(parts.into_iter().filter(|(_, p)| p.len() >= 2 || dead(p[0])).map(|(_, p)| MergeCandidate(p.iter().map(|s| s.id()).collect())));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::schema::{Schema, INDEXED};
    use tantivy::Index;

    fn metas(sizes: &[u32]) -> (Index, Vec<SegmentMeta>) {
        let mut b = Schema::builder();
        b.add_u64_field("x", INDEXED);
        let index = Index::create_in_ram(b.build());
        let m = sizes.iter().map(|&n| index.new_segment_meta(SegmentId::generate_random(), n)).collect();
        (index, m)
    }

    fn docs_of(metas: &[SegmentMeta], c: &MergeCandidate) -> Vec<u32> {
        c.0.iter().map(|id| metas.iter().find(|m| m.id() == *id).unwrap().num_docs()).collect()
    }

    #[test]
    fn no_merge_goes_over_the_cap() {
        let (_i, m) = metas(&[30_000; 16]);
        let got = CappedMerges::new(Cap::Docs(100_000)).compute_merge_candidates(&m);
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
        let (_i, m) = metas(&[750_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000, 15_000]);
        let got = CappedMerges::new(Cap::Share(8)).compute_merge_candidates(&m);
        let cap = (750_000 + 8 * 15_000) / 8;
        assert!(!got.is_empty());
        for c in &got {
            let d = docs_of(&m, c);
            assert!(!d.contains(&750_000) && d.iter().sum::<u32>() as usize <= cap, "{d:?}");
        }
    }

    #[test]
    fn a_segment_with_many_deletes_is_merged_alone() {
        let (_i, m) = metas(&[100_000]);
        let m: Vec<SegmentMeta> = m.into_iter().map(|s| s.with_delete_meta(40_000, 1)).collect();
        let got = CappedMerges::new(Cap::Docs(100_000)).compute_merge_candidates(&m);
        assert_eq!(got.len(), 1);
        // Without deletes nothing happens: one segment alone is never written again.
        let (_i, m) = metas(&[100_000]);
        assert!(CappedMerges::new(Cap::Docs(100_000)).compute_merge_candidates(&m).is_empty());
    }
}
