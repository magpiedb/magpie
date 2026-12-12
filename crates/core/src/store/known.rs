//! Negative filter for Writer::number. One per writer, never saved. A merge can only
//! move or remove ids. The only place that adds one calls remember beside trace_doc.

use std::hash::{BuildHasher, RandomState};

use tantivy::{schema::Field, Searcher};

use crate::Result;

#[derive(Default)]
pub(super) enum Known {
    #[default]
    Cold,
    Ready(Bloom),
    Exact, // no space: ask the index for every id until close
}

impl Known {
    /// Build once on demand. Even a deleted term goes in: positives are always checked
    /// against live postings. Never publish a partial walk.
    pub(super) fn prepare(&mut self, s: &Searcher, field: Field) -> Result<()> {
        if matches!(self, Self::Cold) {
            let mut bloom = Bloom::default();
            for seg in s.segment_readers() {
                let inv = seg.inverted_index(field)?;
                let mut stream = inv.terms().stream()?;
                super::testing::TRACE_ID_SCANS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let mut seen = 0;
                while stream.advance() {
                    if !bloom.insert(bloom.hash.hash_one(stream.key()), MAX_BLOCKS) {
                        *self = Self::Exact;
                        return Ok(());
                    }
                    seen += 1;
                }
                super::testing::TRACE_ID_SCANS[1].fetch_add(seen as u64, std::sync::atomic::Ordering::Relaxed);
                if seen != inv.terms().num_terms() {
                    return Err(std::io::Error::other("incomplete trace id dictionary").into());
                }
            }
            *self = Self::Ready(bloom);
        }
        Ok(())
    }

    pub(super) fn possible(&self, id: &str) -> bool {
        match self {
            Self::Ready(b) => b.contains(b.hash.hash_one(id.as_bytes())),
            _ => true,
        }
    }

    pub(super) fn remember(&mut self, id: &str) {
        if let Self::Ready(b) = self {
            let hash = b.hash.hash_one(id.as_bytes());
            // Even a false positive stays positive until the next full build.
            if !b.contains(hash) && !b.insert(hash, MAX_BLOCKS) {
                *self = Self::Exact;
            }
        }
    }

    /// Reclaim space after churn. Count physical documents (including tombstones):
    /// a rebuild can see that many terms. Never rebuild just because segments moved.
    pub(super) fn committed(&mut self, s: &Searcher) {
        if let Self::Ready(b) = self {
            let docs: u64 = s.segment_readers().iter().map(|seg| u64::from(seg.max_doc())).sum();
            if b.used as u64 > 2 * docs {
                *self = Self::Cold;
            }
        }
    }
}

// Split blocks. One hash: the high 24 bits choose a block, eight groups of five
// low bits choose one bit in each word. One block per 16 ids. Grow by appending
// a layer, never copy or rehash the old ones. Limit each new allocation to 32 MiB.
type Block = [u32; 8];
const MAX_BLOCKS: usize = 1 << 24; // 512 MiB
const PER_BLOCK: usize = 16;

#[derive(Default)]
pub(super) struct Bloom {
    hash: RandomState,
    layers: Vec<Vec<Block>>,
    used: usize,
    free: usize,
}

fn block(hash: u64, len: usize) -> usize {
    (((hash >> 40) * len as u64) >> 24) as usize
}

fn mask(hash: u64, word: usize) -> u32 {
    1 << ((hash >> (5 * word)) & 31)
}

impl Bloom {
    fn contains(&self, hash: u64) -> bool {
        self.layers.iter().any(|layer| {
            layer[block(hash, layer.len())].iter().enumerate().all(|(i, word)| word & mask(hash, i) != 0)
        })
    }

    fn insert(&mut self, hash: u64, max_blocks: usize) -> bool {
        if self.free == 0 {
            let want = self.layers.last().map_or(256, |last| (4 * last.len()).min(1 << 20));
            let n = want.min(max_blocks - self.used / PER_BLOCK);
            let mut layer = Vec::new();
            if n == 0 || layer.try_reserve_exact(n).is_err() {
                return false;
            }
            layer.resize(n, [0; 8]);
            self.layers.push(layer);
            self.free = n * PER_BLOCK;
        }
        let layer = self.layers.last_mut().unwrap();
        let at = block(hash, layer.len());
        for (i, word) in layer[at].iter_mut().enumerate() {
            *word |= mask(hash, i);
        }
        self.used += 1;
        self.free -= 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_filter_falls_back_for_old_and_new_ids() {
        let mut known = Known::Cold;
        assert!(known.possible("unseen"));
        // At the ceiling, simulate all prior layers already charged. No big allocation.
        known = Known::Ready(Bloom { used: MAX_BLOCKS * PER_BLOCK, ..Bloom::default() });
        known.remember("last");
        assert!(matches!(known, Known::Exact));
        assert!(known.possible("last") && known.possible("other"));
    }

    #[test]
    fn growth_keeps_every_bit_and_stops_at_the_budget() {
        let mut b = Bloom::default();
        // Fill two layers, then a partial one. Hash both ends of the range.
        let limit = 256 + 1024 + 3;
        let hash = |i: usize| (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for i in 0..limit * PER_BLOCK {
            assert!(b.insert(hash(i), limit));
        }
        assert_eq!(b.layers.iter().map(Vec::len).collect::<Vec<_>>(), [256, 1024, 3]);
        assert!(!b.insert(u64::MAX, limit));
        assert_eq!(block(u64::MAX, MAX_BLOCKS), MAX_BLOCKS - 1);
        for i in 0..limit * PER_BLOCK {
            assert!(b.contains(hash(i)), "lost {i}");
        }
    }

    #[test]
    fn repeated_summaries_do_not_grow_the_filter() {
        let mut known = Known::Ready(Bloom::default());
        for _ in 0..5000 {
            known.remember("same");
        }
        let Known::Ready(b) = known else { panic!("unexpected fallback") };
        assert_eq!((b.used, b.layers.len()), (1, 1));
    }

    /// Only the writer's filter. No store, no timing. The number of ids is from F-NEW-1.
    #[test]
    #[ignore = "allocates the filter for the full trace count"]
    fn filter_at_the_trace_count_of_f_new_1() {
        let mut known = Known::Ready(Bloom::default());
        const N: u64 = 86_524_311;
        let mut positives = 0;
        for i in 0..N {
            let id = format!("{i:032x}");
            positives += u64::from(known.possible(&id));
            known.remember(&id);
        }
        let Known::Ready(b) = &known else { panic!("unexpected fallback") };
        let allocated: usize = b.layers.iter().map(|l| l.capacity() * size_of::<Block>()).sum();
        let headers = size_of::<Known>() + b.layers.capacity() * size_of::<Vec<Block>>();
        let lost = (0..N).filter(|i| !known.possible(&format!("{i:032x}"))).count();
        let cold = (N..N + 1_000_000).filter(|i| known.possible(&format!("{i:032x}"))).count();
        println!("distinct={N} positive_before_insert={positives} lost={lost} independent_misses=1000000 false_positives={cold}");
        println!("layers={} inserted={} block_bytes={allocated} headers={headers}", b.layers.len(), b.used);
        assert_eq!(lost, 0);
        assert!(positives * 10 <= N && cold <= 100_000);
        assert!(allocated <= MAX_BLOCKS * size_of::<Block>());
    }
}
