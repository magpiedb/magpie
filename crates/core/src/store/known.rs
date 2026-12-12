//! Negative filter for Writer::number. One per writer, never saved. A merge can only
//! move or remove ids. The only place that adds one calls remember beside trace_doc.
//!
//! The build reads every trace id of the store once. So the writer asks the dictionaries first, and builds the filter
//! when it has made one probe per `IDS_PER_PROBE` ids of the store: a writer that gets a few new traces never reads
//! all the ids. The ids of a big store are read by a thread of their own: the writer goes on with exact probes until
//! the filter is there, and no write waits for it (D534).

use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use tantivy::{schema::Field, Searcher};

use crate::Result;

/// One probe of a dictionary is taken to cost as much as reading this many ids (an estimate, not a measurement: a
/// wrong number only moves the start of the build).
const IDS_PER_PROBE: u64 = 8;
/// A store with at most this many ids is read by the writer itself.
pub(super) const INLINE_IDS: u64 = 1 << 18;

pub(super) enum Known {
    /// No filter yet: ask the index for every id. The number of probes that this cost so far.
    Cold(u64),
    Building(Build),
    Ready(Bloom),
    Exact, // no space: ask the index for every id until close
}

impl Default for Known {
    fn default() -> Self {
        Self::Cold(0)
    }
}

/// A filter that another thread builds from the snapshot of the moment it started.
pub(super) struct Build {
    done: mpsc::Receiver<Option<Bloom>>,
    /// The ids of the summaries written since that moment, with the hash of the build.
    since: Bloom,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Waits for the thread (at most 4,096 ids): it holds the files of its snapshot, and a closed store holds none.
impl Drop for Build {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join(); // a panic of it: no filter, as any other error
        }
    }
}

/// Every id of the snapshot. Even a deleted term goes in: positives are always checked against live postings.
/// `None`: no space, or stopped. Never a part of the ids.
fn build(s: &Searcher, field: Field, mut bloom: Bloom, max_blocks: usize, stop: &AtomicBool) -> Result<Option<Bloom>> {
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(field)?;
        let mut stream = inv.terms().stream()?;
        super::testing::TRACE_ID_SCANS[0].fetch_add(1, Relaxed);
        let mut seen = 0;
        while stream.advance() {
            if !bloom.insert(bloom.hash.hash_one(stream.key()), max_blocks) || (seen % 4096 == 0 && stop.load(Relaxed)) {
                return Ok(None);
            }
            seen += 1;
        }
        super::testing::TRACE_ID_SCANS[1].fetch_add(seen as u64, Relaxed);
        if seen != inv.terms().num_terms() {
            return Err(std::io::Error::other("incomplete trace id dictionary").into());
        }
    }
    Ok(Some(bloom))
}

impl Known {
    /// Before a lookup of `ids` ids in this snapshot, the last one of the writer.
    pub(super) fn prepare(&mut self, s: &Searcher, field: Field, ids: usize, inline_ids: u64) -> Result<()> {
        match self {
            Self::Cold(probes) => {
                let mut terms = 0;
                for seg in s.segment_readers() {
                    terms += seg.inverted_index(field)?.terms().num_terms() as u64;
                }
                *probes += (ids * s.segment_readers().len()) as u64;
                if *probes * IDS_PER_PROBE < terms {
                    return Ok(());
                }
                let bloom = Bloom::default();
                if terms <= inline_ids {
                    *self = build(s, field, bloom, MAX_BLOCKS, &AtomicBool::new(false))?.map_or(Self::Exact, Self::Ready);
                    return Ok(());
                }
                let (tx, done) = mpsc::channel();
                let since = Bloom { hash: bloom.hash.clone(), ..Bloom::default() };
                let mut b = Build { done, since, stop: Arc::default(), thread: None };
                let (s, stop) = (s.clone(), b.stop.clone());
                // No thread (the limit of the process): as before, and asked again when the probes cost as much again.
                // An error of a file: exact probes, which read the same files and say it.
                let run = move || drop(tx.send(build(&s, field, bloom, MAX_BLOCKS, &stop).unwrap_or(None)));
                *self = match std::thread::Builder::new().name("magpie-trace-ids".into()).spawn(run) {
                    Ok(t) => {
                        super::testing::TRACE_ID_SCANS[2].fetch_add(1, Relaxed);
                        b.thread = Some(t);
                        Self::Building(b)
                    }
                    Err(_) => Self::Cold(0),
                };
            }
            Self::Building(b) => match b.done.try_recv() {
                Ok(Some(mut bloom)) => {
                    bloom.join(std::mem::take(&mut b.since));
                    *self = Self::Ready(bloom);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => *self = Self::Exact,
            },
            Self::Ready(_) | Self::Exact => {}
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
        let b = match self {
            Self::Ready(b) => b,
            Self::Building(b) => &mut b.since,
            Self::Cold(_) | Self::Exact => return,
        };
        let hash = b.hash.hash_one(id.as_bytes());
        // Even a false positive stays positive until the next full build.
        if !b.contains(hash) && !b.insert(hash, MAX_BLOCKS) {
            *self = Self::Exact;
        }
    }

    /// Before a purge takes the old files: no thread of this store reads them any more.
    pub(super) fn let_go(&mut self) {
        if let Self::Building(_) = self {
            *self = Self::Cold(0);
        }
    }

    /// Reclaim space after churn. Count physical documents (including tombstones):
    /// a rebuild can see that many terms. Never rebuild just because segments moved.
    pub(super) fn committed(&mut self, s: &Searcher) {
        if let Self::Ready(b) = self {
            let docs: u64 = s.segment_readers().iter().map(|seg| u64::from(seg.max_doc())).sum();
            if b.used as u64 > 2 * docs {
                *self = Self::Cold(0);
            }
        }
    }
}

// Split blocks. One hash: the high 24 bits choose a block, eight groups of five
// low bits choose one bit in each word. One block per 16 ids. Grow by appending
// a layer, never copy or rehash the old ones. Limit each new allocation to 32 MiB.
type Block = [u32; 8];
const MAX_BLOCKS: usize = 1 << 24; // 512 MiB for one filter; while a thread builds there are two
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

    /// Every id of both. The same hash.
    fn join(&mut self, other: Bloom) {
        if !other.layers.is_empty() {
            self.layers.extend(other.layers);
            self.free = other.free; // an insert goes to the last layer
        }
        self.used += other.used;
    }

    fn insert(&mut self, hash: u64, max_blocks: usize) -> bool {
        if self.free == 0 {
            let want = self.layers.iter().map(Vec::len).max().map_or(256, |most| (4 * most).min(1 << 20));
            let n = want.min(max_blocks.saturating_sub(self.used / PER_BLOCK));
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
        let mut known = Known::default();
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

    /// A filter with a part of the ids would say "new" of an id that is there: the trace would get a second number.
    #[test]
    fn a_build_with_no_space_or_stopped_gives_no_filter() -> crate::Result<()> {
        let mut schema = tantivy::schema::Schema::builder();
        let id = schema.add_text_field("id", tantivy::schema::STRING);
        let index = tantivy::Index::create_in_ram(schema.build());
        let mut w = index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 15_000_000)?;
        for i in 0..6000 {
            w.add_document(tantivy::doc!(id => format!("t{i}")))?;
            if i == 2999 {
                w.commit()?; // two segments
            }
        }
        w.commit()?;
        let s = index.reader()?.searcher();
        let go = AtomicBool::new(false);
        let whole = build(&s, id, Bloom::default(), MAX_BLOCKS, &go)?.expect("there is space");
        assert_eq!((0..6000).filter(|i| !whole.contains(whole.hash.hash_one(format!("t{i}").as_bytes()))).count(), 0);
        assert!(build(&s, id, Bloom::default(), 300, &go)?.is_none(), "4,800 places for 6,000 ids");
        assert!(build(&s, id, Bloom::default(), MAX_BLOCKS, &AtomicBool::new(true))?.is_none(), "stopped");
        Ok(())
    }

    /// A build that ended with no filter (an error, a panic, no space): the ids written since it began are not all the
    /// ids. Taken for the filter, they would say "new" of every older id.
    #[test]
    fn a_build_that_failed_leaves_no_filter() -> crate::Result<()> {
        let mut schema = tantivy::schema::Schema::builder();
        let id = schema.add_text_field("id", tantivy::schema::STRING);
        let s = tantivy::Index::create_in_ram(schema.build()).reader()?.searcher();
        for said in [true, false] {
            let (tx, done) = mpsc::channel();
            let mut known = Known::Building(Build { done, since: Bloom::default(), stop: Arc::default(), thread: None });
            known.remember("since");
            known.prepare(&s, id, 1, 0)?;
            assert!(matches!(known, Known::Building(_)) && known.possible("old"), "not done yet");
            if said {
                tx.send(None).unwrap();
            }
            drop(tx); // with no word: the thread panicked
            known.prepare(&s, id, 1, 0)?;
            assert!(matches!(known, Known::Exact) && known.possible("old") && known.possible("since"), "{said}");
        }
        Ok(())
    }

    /// A drop of the store, a purge: the thread is gone, and with it its hold of the files.
    #[test]
    fn a_dropped_build_waits_for_its_thread() {
        let stop = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let (_tx, done) = mpsc::channel();
        let (s, g) = (stop.clone(), gone.clone());
        let thread = Some(std::thread::spawn(move || {
            while !s.load(Relaxed) {
                std::thread::yield_now();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            g.store(true, Relaxed);
        }));
        let mut known = Known::Building(Build { done, since: Bloom::default(), stop, thread });
        known.let_go();
        assert!(gone.load(Relaxed) && matches!(known, Known::Cold(0)));
    }

    /// The ids written during a build join the built filter: none of either side is lost, and an id added after that
    /// goes to a layer with room.
    #[test]
    fn a_joined_filter_has_the_ids_of_both_and_takes_more() {
        for (built, since) in [(0, 0), (0, 5), (5000, 0), (5000, 1), (5000, 4096), (5000, 9000)] {
            let mut a = Bloom::default();
            let mut b = Bloom { hash: a.hash.clone(), ..Bloom::default() };
            let h = a.hash.clone();
            let id = |i: usize| h.hash_one(format!("t{i}").as_bytes());
            (0..built).for_each(|i| assert!(a.insert(id(i), MAX_BLOCKS)));
            (built..built + since).for_each(|i| assert!(b.insert(id(i), MAX_BLOCKS)));
            a.join(b);
            let all = built + since + 20_000;
            (built + since..all).for_each(|i| assert!(a.insert(id(i), MAX_BLOCKS)));
            assert_eq!((0..all).filter(|&i| !a.contains(id(i))).count(), 0, "{built} built, {since} since");
            assert_eq!(a.used, all);
            assert!(a.used + a.free <= a.layers.iter().map(|l| l.len() * PER_BLOCK).sum(), "more places than blocks");
            // 1 in 74 at 86 M ids (filter_at_the_trace_count_of_f137).
            let wrong = (all..all + 100_000).filter(|&i| a.contains(id(i))).count();
            assert!(wrong < 3_000, "{built} built, {since} since: {wrong} of 100,000 unknown ids look known");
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

    /// Only the writer's filter. No store, no timing. The number of ids is from F137.
    #[test]
    #[ignore = "allocates the filter for the full trace count"]
    fn filter_at_the_trace_count_of_f137() {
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
