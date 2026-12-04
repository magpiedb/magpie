//! The contract of the range cache of disk step T (`src/disk_ranges.rs`, its rules 1 to 9; decisions D-T-1 to D-T-12
//! in `docs/disk/t-decisions.md`), with an allocator that counts, and a run of the real `.term`/`.fast` reads of a
//! store through the cache (ignored: it needs a store built from `small`, see `real_store_reads`).
//!
//! The module is not in `lib.rs` yet (it is wired in after disk stage 2 merges: `docs/disk/t-integration.md`), so
//! this file takes it by its path. Every test takes `SERIAL`: the allocator counts the whole process.

#[path = "../src/disk_ranges.rs"]
#[allow(dead_code)]
mod disk_ranges;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io;
use std::ops::Range;
use std::ptr;
use std::sync::atomic::{AtomicIsize, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use disk_ranges::{Budget, FileId, RangeCache, Sink, ENTRY_COST, FILE_COST};
use tantivy::directory::OwnedBytes;

// ---------------------------------------------------------------------------------------------------------------
// The counting allocator

struct Counting;

static CUR: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
/// The charged counter of the budget being watched, the allocated bytes when the watch started, and the most bytes
/// allocated since then above the charged ones (sampled at every allocation).
static WATCH: AtomicPtr<AtomicUsize> = AtomicPtr::new(ptr::null_mut());
static BASE: AtomicIsize = AtomicIsize::new(0);
static EXCESS: AtomicIsize = AtomicIsize::new(isize::MIN);

thread_local! {
    /// Bytes this thread asked of the allocator (allocations and growth only), for the per-read check of the real
    /// store.
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

fn grew(n: isize) {
    let c = CUR.fetch_add(n, Ordering::Relaxed) + n;
    if n > 0 {
        PEAK.fetch_max(c, Ordering::Relaxed);
        let _ = ASKED.try_with(|a| a.set(a.get() + n as u64));
        let w = WATCH.load(Ordering::Acquire);
        if !w.is_null() {
            // SAFETY: a watched budget is never freed (`watch` leaks one reference to it).
            let charged = unsafe { (*w).load(Ordering::Acquire) } as isize;
            EXCESS.fetch_max(c - BASE.load(Ordering::Relaxed) - charged, Ordering::Relaxed);
        }
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            grew(l.size() as isize);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            grew(l.size() as isize);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        grew(-(l.size() as isize));
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            grew(n as isize - l.size() as isize);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts to watch `budget`: from now on, every allocation checks the bytes allocated since now against its charge.
fn watch(budget: &Arc<Budget>) {
    std::mem::forget(budget.clone()); // the allocator reads its counter until the process ends
    BASE.store(CUR.load(Ordering::Relaxed), Ordering::Relaxed);
    EXCESS.store(isize::MIN, Ordering::Relaxed);
    PEAK.store(CUR.load(Ordering::Relaxed), Ordering::Relaxed);
    WATCH.store(budget.charged_cell() as *const AtomicUsize as *mut AtomicUsize, Ordering::Release);
}

/// Stops the watch: (the most allocated bytes above the charge, the peak of allocated bytes above the base).
fn unwatch() -> (isize, isize) {
    WATCH.store(ptr::null_mut(), Ordering::Release);
    (EXCESS.load(Ordering::Relaxed), PEAK.load(Ordering::Relaxed) - BASE.load(Ordering::Relaxed))
}

// ---------------------------------------------------------------------------------------------------------------
// Files with known bytes

/// The byte at `i` of the made-up file `seed`. No file is kept: every check computes it again.
fn byte(seed: u64, i: usize) -> u8 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (i as u64 >> 3).wrapping_mul(0xD1B5_4A32_D192_ED03);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x >> ((i & 7) * 8)) as u8
}

/// A filler of the made-up file `seed` that counts its runs: it writes through a 4 KiB buffer on the stack, as a
/// decoder that unpacks block after block.
fn plain(seed: u64, runs: &AtomicU64) -> impl FnOnce(&mut Sink<'_>) -> io::Result<()> + '_ {
    move |s| {
        runs.fetch_add(1, Ordering::Relaxed);
        let mut buf = [0u8; 4096];
        let (mut at, end) = (s.start(), s.start() + s.len());
        while at < end {
            let n = (end - at).min(buf.len());
            for (k, b) in buf[..n].iter_mut().enumerate() {
                *b = byte(seed, at + k);
            }
            s.put(&buf[..n])?;
            at += n;
        }
        Ok(())
    }
}

#[track_caller]
fn same(b: &OwnedBytes, seed: u64, r: Range<usize>) {
    assert_eq!(b.len(), r.len(), "length of {r:?}");
    if let Some(k) = (0..b.len()).find(|&k| b[k] != byte(seed, r.start + k)) {
        panic!("{r:?}: byte {} is {} where the file has {}", r.start + k, b[k], byte(seed, r.start + k));
    }
}

fn at(b: &OwnedBytes) -> usize {
    b.as_slice().as_ptr() as usize
}

const MB: usize = 1 << 20;

// ---------------------------------------------------------------------------------------------------------------
// Rule 1: the key

/// Two opened files with the same name and the same ranges (two stores, or a file made again) never see each
/// other's bytes: the key is the `FileId`.
#[test]
fn files_are_told_apart_by_their_id() {
    let _g = serial();
    let budget = Budget::new(4 * MB);
    let cache = RangeCache::new(&budget, 4 * MB);
    let runs = AtomicU64::new(0);
    let (a, b) = (FileId::new(), FileId::new());
    assert_ne!(a, b);
    for _ in 0..2 {
        same(&cache.read(a, 100..9000, plain(1, &runs)).unwrap(), 1, 100..9000);
        same(&cache.read(b, 100..9000, plain(2, &runs)).unwrap(), 2, 100..9000);
        same(&cache.read(b, 200..300, plain(2, &runs)).unwrap(), 2, 200..300);
        same(&cache.read(a, 200..300, plain(1, &runs)).unwrap(), 1, 200..300);
    }
    assert_eq!(runs.load(Ordering::Relaxed), 2, "one fill per file");
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 2: containment

/// An exact repeat and a read inside a kept range get a slice of the same allocation: no fill, no copy.
#[test]
fn a_repeat_and_a_read_inside_share_one_allocation() {
    let _g = serial();
    let budget = Budget::new(4 * MB);
    let cache = RangeCache::new(&budget, 4 * MB);
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    let whole = cache.read(f, 1000..300_000, plain(7, &runs)).unwrap();
    same(&whole, 7, 1000..300_000);
    let again = cache.read(f, 1000..300_000, plain(7, &runs)).unwrap();
    assert_eq!(at(&again), at(&whole), "an exact repeat is the same memory");
    for r in [1000..1001, 1000..2000, 299_999..300_000, 150_000..150_001, 5000..299_000, 1001..299_999] {
        let b = cache.read(f, r.clone(), plain(7, &runs)).unwrap();
        same(&b, 7, r.clone());
        assert_eq!(at(&b), at(&whole) + (r.start - 1000), "{r:?}: a slice of the kept range");
    }
    assert_eq!(runs.load(Ordering::Relaxed), 1);
    let c = cache.counts();
    assert_eq!((c.fills, c.hits_exact, c.hits_inside), (1, 1, 6), "{c:?}");
    // One byte out on either side is not inside: a new range.
    for r in [999..1000, 999..2000, 299_000..300_001] {
        let b = cache.read(f, r.clone(), plain(7, &runs)).unwrap();
        same(&b, 7, r);
    }
    assert_eq!(runs.load(Ordering::Relaxed), 4);
    // An empty read touches nothing; a backwards one is an error.
    assert!(cache.read(f, 5..5, plain(7, &runs)).unwrap().is_empty());
    #[allow(clippy::reversed_empty_ranges)]
    let backwards = 6..5;
    assert_eq!(cache.read(f, backwards, plain(7, &runs)).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert_eq!(runs.load(Ordering::Relaxed), 4);
}

/// A read that only overlaps kept ranges is a range of its own, charged on its own; the cache never joins ranges.
/// Every later read is served by a range that holds it, with the right bytes.
#[test]
fn overlapping_ranges_are_charged_alone_and_served_right() {
    let _g = serial();
    let budget = Budget::new(8 * MB);
    let cache = RangeCache::new(&budget, 8 * MB);
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    let a = cache.read(f, 0..100_000, plain(3, &runs)).unwrap();
    let charged_a = budget.charged();
    assert_eq!(charged_a, 100_000 + ENTRY_COST + FILE_COST);
    let b = cache.read(f, 60_000..160_000, plain(3, &runs)).unwrap();
    same(&b, 3, 60_000..160_000);
    assert_eq!(budget.charged(), charged_a + 100_000 + ENTRY_COST, "the overlap is charged on its own");
    let c = cache.read(f, 120_000..220_000, plain(3, &runs)).unwrap();
    assert_eq!(runs.load(Ordering::Relaxed), 3);
    assert_eq!(cache.counts().entries, 3);
    // Reads inside each, and reads in the overlaps: each from a range that holds it (its address says which).
    let inside = |r: Range<usize>, owners: &[(&OwnedBytes, usize)]| {
        let x = cache.read(f, r.clone(), plain(3, &runs)).unwrap();
        same(&x, 3, r.clone());
        assert!(owners.iter().any(|(o, s)| at(&x) == at(o) + r.start - s), "{r:?}: not a slice of a range that holds it");
    };
    inside(10..20, &[(&a, 0)]);
    inside(59_990..60_010, &[(&a, 0)]);
    inside(99_000..100_000, &[(&a, 0), (&b, 60_000)]);
    inside(100_000..100_001, &[(&b, 60_000)]);
    inside(110_000..150_000, &[(&b, 60_000)]);
    inside(159_000..160_001, &[(&c, 120_000)]);
    inside(219_999..220_000, &[(&c, 120_000)]);
    inside(125_000..155_000, &[(&b, 60_000), (&c, 120_000)]);
    assert_eq!(runs.load(Ordering::Relaxed), 3, "every read inside one range is a hit");
    // Across two ranges and inside neither: a new range again.
    let x = cache.read(f, 90_000..170_000, plain(3, &runs)).unwrap();
    same(&x, 3, 90_000..170_000);
    assert_eq!(runs.load(Ordering::Relaxed), 4);
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 3: one copy (an antichain of kept ranges)

/// A new range that holds kept ranges takes them out of the index: only one copy stays, and the small reads are
/// served by the large range. A small range that a reader still holds stays charged until it lets go.
#[test]
fn a_larger_range_displaces_the_ranges_inside_it() {
    let _g = serial();
    let budget = Budget::new(8 * MB);
    let cache = RangeCache::new(&budget, 8 * MB);
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    drop(cache.read(f, 10..20, plain(5, &runs)).unwrap());
    let held = cache.read(f, 30_000..40_000, plain(5, &runs)).unwrap();
    drop(cache.read(f, 0..5, plain(5, &runs)).unwrap()); // starts at the same byte as the large one
    assert_eq!(cache.counts().entries, 3);
    let big = cache.read(f, 0..100_000, plain(5, &runs)).unwrap();
    let c = cache.counts();
    assert_eq!((c.entries, c.displaced), (1, 3), "{c:?}");
    let (retired, retired_bytes) = budget.retired();
    assert_eq!((retired, retired_bytes), (1, 10_000 + ENTRY_COST), "the held small range stays charged");
    assert_eq!(budget.charged(), FILE_COST + 100_000 + ENTRY_COST + 10_000 + ENTRY_COST);
    // The small reads now come from the large range.
    for r in [10..20, 30_000..40_000, 0..5] {
        let x = cache.read(f, r.clone(), plain(5, &runs)).unwrap();
        same(&x, 5, r.clone());
        assert_eq!(at(&x), at(&big) + r.start);
    }
    assert_eq!(runs.load(Ordering::Relaxed), 4);
    same(&held, 5, 30_000..40_000);
    assert_eq!(budget.sweep(), 0, "still held");
    drop(held);
    assert_eq!(budget.sweep(), 10_000 + ENTRY_COST);
    assert_eq!(budget.charged(), FILE_COST + 100_000 + ENTRY_COST);
}

/// Two builders at once: the small range finishes after a range that holds it was kept. The small one is not kept
/// (one copy in the index), its reader gets its bytes, and its charge stays until it lets go.
#[test]
fn a_range_built_inside_a_newer_kept_range_is_not_kept() {
    let _g = serial();
    let budget = Budget::new(8 * MB);
    let cache = Arc::new(RangeCache::new(&budget, 8 * MB));
    let f = FileId::new();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let small = {
        let cache = cache.clone();
        thread::spawn(move || {
            let runs = AtomicU64::new(0);
            let fill = plain(9, &runs);
            cache
                .read(f, 1000..2000, move |s| {
                    started_tx.send(()).unwrap();
                    go_rx.recv().unwrap(); // wait until the large range is kept
                    fill(s)
                })
                .unwrap()
        })
    };
    started_rx.recv().unwrap();
    let runs = AtomicU64::new(0);
    // Not inside the pending small range: built at once, by this thread.
    let big = cache.read(f, 0..50_000, plain(9, &runs)).unwrap();
    go_tx.send(()).unwrap();
    let s = small.join().unwrap();
    same(&s, 9, 1000..2000);
    assert_ne!(at(&s), at(&big) + 1000, "its own allocation");
    let c = cache.counts();
    assert_eq!((c.entries, c.not_kept, c.fills), (1, 1, 2), "{c:?}");
    assert_eq!(budget.retired().1, 1000 + ENTRY_COST);
    let x = cache.read(f, 1000..2000, plain(9, &runs)).unwrap();
    assert_eq!(at(&x), at(&big) + 1000, "later reads come from the kept large range");
    drop(s);
    budget.sweep();
    assert_eq!(budget.charged(), FILE_COST + 50_000 + ENTRY_COST);
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 4: the charge comes first, and nothing grows after it

/// At every allocation of a mixed load (misses, hits, displacement, eviction, held ranges, scratch), the bytes
/// allocated since the start are at most the bytes charged, plus the small handles the test holds.
#[test]
fn every_allocation_is_charged_before_it_is_made() {
    let _g = serial();
    let budget = Budget::new(2 * MB);
    let cache = RangeCache::new(&budget, MB);
    let files: Vec<FileId> = (0..3).map(|_| FileId::new()).collect();
    let mut holds: Vec<OwnedBytes> = Vec::with_capacity(64);
    let runs = AtomicU64::new(0);
    let mut x = 0x1234_5678_9abc_def0u64;
    let mut rnd = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    watch(&budget);
    for i in 0..3000 {
        let f = rnd(3);
        let start = rnd(4 * MB);
        let len = 1 + rnd(if i % 10 == 0 { 300_000 } else { 20_000 });
        let r = start..start + len;
        let scratch = i % 7 == 0;
        let got = cache.read(files[f], r.clone(), |s| {
            // A filler that also charges an input window and a decoder context, as a packed file will.
            let _ctx = if scratch { Some(s.reserve(128 << 10)?) } else { None };
            let mut window = if scratch { Some(s.scratch(16 << 10)?) } else { None };
            if let Some(w) = window.as_mut() {
                w.buf.extend_from_slice(&[0u8; 16 << 10]);
            }
            plain(f as u64, &runs)(s)
        });
        match got {
            Ok(b) => {
                if rnd(8) == 0 && holds.len() < holds.capacity() {
                    holds.push(b);
                }
            }
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::OutOfMemory, "{e}"),
        }
        if rnd(16) == 0 && !holds.is_empty() {
            let k = rnd(holds.len());
            holds.swap_remove(k);
        }
        if i % 500 == 499 {
            cache.forget(files[rnd(3)]);
        }
    }
    let (excess, peak) = unwatch();
    // The handles the test holds (one small Arc each) are not charged: 64 of them at most.
    let slack = 64 * 64 + 4096;
    let c = cache.counts();
    eprintln!("every_allocation_is_charged_before_it_is_made: most bytes above the charge {excess}, peak {peak} of a budget of {}, {c:?}", budget.cap());
    assert!(excess <= slack as isize, "{excess} bytes allocated above the charge (slack {slack})");
    assert!(peak <= (budget.cap() + slack) as isize, "peak {peak} above the budget {}", budget.cap());
    assert!(c.evicted > 0 && c.displaced > 0 && c.hits_inside > 0, "the load must evict, displace and hit: {c:?}");
}

/// A filler's scratch is charged while it lives and given back after; scratch that does not fit is refused.
#[test]
fn a_fillers_scratch_is_charged_while_it_lives() {
    let _g = serial();
    let budget = Budget::new(MB);
    let cache = RangeCache::new(&budget, MB);
    let f = FileId::new();
    let seen = AtomicUsize::new(0);
    let b = cache
        .read(f, 0..1000, |s| {
            let before = budget.charged();
            let w = s.scratch(100_000)?;
            seen.store(budget.charged() - before, Ordering::Relaxed);
            assert!(w.buf.capacity() >= 100_000);
            drop(w);
            assert_eq!(budget.charged(), before);
            let e = s.reserve(MB).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::OutOfMemory);
            plain(4, &AtomicU64::new(0))(s)
        })
        .unwrap();
    same(&b, 4, 0..1000);
    assert_eq!(seen.load(Ordering::Relaxed), 100_000);
    assert_eq!(budget.charged(), FILE_COST + 1000 + ENTRY_COST);
}

/// The entry and file costs cover the bookkeeping: thousands of tiny ranges, held and retired.
#[test]
fn the_cost_of_an_entry_covers_its_bookkeeping() {
    let _g = serial();
    let budget = Budget::new(64 * MB);
    let cache = RangeCache::new(&budget, 64 * MB);
    let runs = AtomicU64::new(0);
    let mut holds: Vec<OwnedBytes> = Vec::with_capacity(4000);
    let files: Vec<FileId> = (0..20).map(|_| FileId::new()).collect();
    watch(&budget);
    let base = CUR.load(Ordering::Relaxed);
    for (k, &f) in files.iter().enumerate() {
        for i in 0..400 {
            let b = cache.read(f, i * 10..i * 10 + 3, plain(k as u64, &runs)).unwrap();
            if i % 2 == 0 {
                holds.push(b);
            }
        }
    }
    let entries = 20 * 400;
    let used = CUR.load(Ordering::Relaxed) - base;
    let handles = holds.len() * 64;
    for &f in &files {
        cache.forget(f); // 4000 held ranges move to the retired list
    }
    let used_retired = CUR.load(Ordering::Relaxed) - base;
    let (excess, _) = unwatch();
    let charged = budget.charged();
    eprintln!(
        "the_cost_of_an_entry_covers_its_bookkeeping: {entries} entries, {} bytes allocated ({:.0} per entry beyond its 3 bytes); after forget: {used_retired}; charged {charged}",
        used,
        (used as f64 - handles as f64 - (20 * FILE_COST) as f64) / entries as f64 - 3.0
    );
    assert!(used as usize <= entries * (3 + ENTRY_COST) + 20 * FILE_COST + handles, "{used} bytes for {entries} entries");
    assert!(excess <= handles as isize + 4096, "{excess} above the charge");
    drop(holds);
    assert_eq!(budget.sweep(), 4000 * (3 + ENTRY_COST));
    assert_eq!(budget.charged(), 0);
}

// ---------------------------------------------------------------------------------------------------------------
// Rules 5 and 6: leases and eviction

/// Pressure evicts only ranges no reader holds, oldest first; a held range keeps its memory, its place in the
/// index and its charge, and a later read of it is a hit on the same memory.
#[test]
fn pressure_evicts_only_ranges_that_no_reader_holds() {
    let _g = serial();
    let len = 100_000;
    let budget = Budget::new(10 * (len + ENTRY_COST) + FILE_COST);
    let cache = RangeCache::new(&budget, 10 * (len + ENTRY_COST));
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    let held = cache.read(f, 0..len, plain(6, &runs)).unwrap();
    for i in 1..50 {
        let r = i * len..(i + 1) * len;
        same(&cache.read(f, r.clone(), plain(6, &runs)).unwrap(), 6, r);
        assert!(budget.charged() <= budget.cap());
    }
    let c = cache.counts();
    assert_eq!(c.evicted, 40, "{c:?}");
    assert_eq!((c.held_entries, c.held_bytes), (1, (len + ENTRY_COST) as u64), "{c:?}");
    let again = cache.read(f, 0..len, plain(6, &runs)).unwrap();
    assert_eq!(at(&again), at(&held), "the held range was never evicted");
    assert_eq!(runs.load(Ordering::Relaxed), 50);
    // Least recently used first: touch range 45, then push 1 more in: range 41 goes, 45 stays.
    drop(cache.read(f, 45 * len..45 * len + 1, plain(6, &runs)).unwrap());
    drop(cache.read(f, 50 * len..51 * len, plain(6, &runs)).unwrap());
    let before = runs.load(Ordering::Relaxed);
    drop(cache.read(f, 45 * len..46 * len, plain(6, &runs)).unwrap());
    assert_eq!(runs.load(Ordering::Relaxed), before, "range 45 was used last: kept");
    drop(cache.read(f, 41 * len..42 * len, plain(6, &runs)).unwrap());
    assert_eq!(runs.load(Ordering::Relaxed), before + 1, "range 41 was the oldest: evicted");
    same(&held, 6, 0..len);
}

/// One large read among many small unheld ranges evicts as many as it needs, the oldest first, in batches; the
/// newer ones stay findable.
#[test]
fn a_large_read_evicts_many_small_ranges_oldest_first() {
    let _g = serial();
    let small = 1000;
    let budget = Budget::new(1000 * (small + ENTRY_COST) + FILE_COST);
    let cache = RangeCache::new(&budget, budget.cap());
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    for i in 0..1000 {
        drop(cache.read(f, i * 2 * small..i * 2 * small + small, plain(14, &runs)).unwrap());
    }
    assert_eq!(cache.counts().entries, 1000);
    let big = 300 * (small + ENTRY_COST);
    let b = cache.read(f, 10_000_000..10_000_000 + big, plain(14, &runs)).unwrap();
    same(&b, 14, 10_000_000..10_000_000 + big);
    let c = cache.counts();
    assert_eq!(c.evicted, 301, "{c:?}"); // 300 for the bytes, one more for the entry cost of the big range
    let before = runs.load(Ordering::Relaxed);
    for i in 301..1000 {
        drop(cache.read(f, i * 2 * small..i * 2 * small + small, plain(14, &runs)).unwrap());
    }
    assert_eq!(runs.load(Ordering::Relaxed), before, "the newer ranges stay");
    drop(cache.read(f, 300 * 2 * small..300 * 2 * small + small, plain(14, &runs)).unwrap());
    assert_eq!(runs.load(Ordering::Relaxed), before + 1, "range 300 was among the oldest: evicted");
}

/// A lease outlives every way out of the index: the file closed, the index cleared, the cache dropped. Its charge
/// stays until the last slice goes, and a new read of the same range is a new copy, charged too.
#[test]
fn a_lease_outlives_eviction_forget_clear_and_the_cache() {
    let _g = serial();
    let budget = Budget::new(16 * MB);
    let runs = AtomicU64::new(0);
    let one = 200_000 + ENTRY_COST;
    {
        let cache = RangeCache::new(&budget, 16 * MB);
        let f = FileId::new();
        let whole = cache.read(f, 0..200_000, plain(8, &runs)).unwrap();
        let slice = whole.slice(5..10); // a slice keeps the whole range
        drop(whole);
        cache.forget(f);
        assert_eq!(budget.charged(), one, "a slice is held: charged after the file closed");
        assert_eq!(budget.retired().0, 1);
        // A new open of the file (a new id) reads it again: a second copy, charged too.
        let g = FileId::new();
        let copy = cache.read(g, 0..200_000, plain(8, &runs)).unwrap();
        assert_ne!(at(&copy), at(&slice) - 5);
        assert_eq!(budget.charged(), 2 * one + FILE_COST);
        cache.clear();
        assert_eq!(budget.charged(), 2 * one + FILE_COST, "clear takes out of the index, not the charge of held ranges");
        assert_eq!(cache.counts().entries, 0);
        let copy2 = cache.read(g, 0..200_000, plain(8, &runs)).unwrap();
        assert_ne!(at(&copy2), at(&copy));
        assert_eq!(budget.charged(), 3 * one + FILE_COST);
        drop(copy);
        assert_eq!(budget.sweep(), one);
        // The cache goes while readers hold a slice and a range: both stay charged to the budget.
        drop(cache);
        assert_eq!(budget.charged(), 2 * one);
        same(&slice, 8, 5..10);
        same(&copy2, 8, 0..200_000);
        drop(copy2);
        assert_eq!(budget.sweep(), one);
        drop(slice);
    }
    assert_eq!(budget.sweep(), one);
    assert_eq!(budget.charged(), 0);
    assert_eq!(budget.retired(), (0, 0));
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 7: refusal

/// When held ranges fill the budget, a read is refused with an error (never empty bytes, never other bytes); a read
/// larger than the budget is refused at once and evicts nothing; when the readers let go, reads work again.
#[test]
fn a_read_that_does_not_fit_is_refused() {
    let _g = serial();
    let len = 100_000;
    let budget = Budget::new(5 * (len + ENTRY_COST) + FILE_COST);
    let cache = RangeCache::new(&budget, budget.cap());
    let (f, runs) = (FileId::new(), AtomicU64::new(0));
    let mut holds: Vec<OwnedBytes> = (0..5).map(|i| cache.read(f, i * len..(i + 1) * len, plain(2, &runs)).unwrap()).collect();
    assert_eq!(budget.charged(), budget.cap());
    let e = cache.read(f, 9 * len..10 * len, plain(2, &runs)).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::OutOfMemory);
    assert!(e.to_string().contains("by ranges that readers hold"), "{e}");
    assert_eq!(runs.load(Ordering::Relaxed), 5, "a refused read never runs its filler");
    // Still served: reads inside held ranges.
    same(&cache.read(f, 10..20, plain(2, &runs)).unwrap(), 2, 10..20);
    // One reader lets go: its range is evicted for the next read.
    holds.pop();
    same(&cache.read(f, 9 * len..10 * len, plain(2, &runs)).unwrap(), 2, 9 * len..10 * len);
    assert_eq!(cache.counts().evicted, 1);
    // Larger than the whole budget: refused before anything is evicted.
    drop(holds);
    let before = cache.counts();
    let e = cache.read(f, 0..budget.cap(), plain(2, &runs)).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::OutOfMemory);
    let after = cache.counts();
    assert_eq!((after.entries, after.evicted), (before.entries, before.evicted), "a hopeless read evicted ranges");
    assert_eq!(budget.refusals(), 2);
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 8: one builder, no lock while it fills

/// Many readers of one range at once: one fill, the others wait and get the same memory. A read inside a range
/// being built waits for it too.
#[test]
fn concurrent_misses_of_one_range_build_it_once() {
    let _g = serial();
    let budget = Budget::new(16 * MB);
    let cache = Arc::new(RangeCache::new(&budget, 16 * MB));
    let f = FileId::new();
    let runs = Arc::new(AtomicU64::new(0));
    let n = 8;
    // The builder starts first and fills only when the 7 others wait for it (counted by the cache).
    let (started_tx, started_rx) = mpsc::channel();
    let builder = {
        let (cache, runs) = (cache.clone(), runs.clone());
        thread::spawn(move || {
            let c2 = cache.clone();
            let b = cache
                .read(f, 0..1_000_000, move |s| {
                    started_tx.send(()).unwrap();
                    let t0 = std::time::Instant::now();
                    while c2.counts().waits < 7 && t0.elapsed() < Duration::from_secs(30) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    plain(11, &runs)(s)
                })
                .unwrap();
            (0..1_000_000, b)
        })
    };
    started_rx.recv().unwrap();
    let barrier = Arc::new(Barrier::new(n - 1));
    let mut threads: Vec<_> = (1..n)
        .map(|i| {
            let (cache, runs, barrier) = (cache.clone(), runs.clone(), barrier.clone());
            thread::spawn(move || {
                barrier.wait();
                let r = if i % 2 == 0 { 0..1_000_000 } else { 400_000..400_100 };
                (r.clone(), cache.read(f, r, plain(11, &runs)).unwrap())
            })
        })
        .collect();
    threads.push(builder);
    let got: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let base = got.iter().find(|(r, _)| r.start == 0).map(|(_, b)| at(b)).unwrap();
    for (r, b) in &got {
        same(b, 11, r.clone());
        assert_eq!(at(b), base + r.start, "{r:?}: the one built range");
    }
    assert_eq!(runs.load(Ordering::Relaxed), 1, "one fill");
    let c = cache.counts();
    assert_eq!(c.waits, n as u64 - 1, "{c:?}");
}

/// No lock of the cache is held while a filler runs: a filler that waits for another reader's read of the same
/// cache (another file, and a hit) does not stop it.
#[test]
fn no_lock_is_held_while_a_filler_runs() {
    let _g = serial();
    let budget = Budget::new(16 * MB);
    let cache = Arc::new(RangeCache::new(&budget, 16 * MB));
    let (a, b) = (FileId::new(), FileId::new());
    let runs = AtomicU64::new(0);
    drop(cache.read(a, 0..10_000, plain(1, &runs)).unwrap());
    let (tx, rx) = mpsc::channel();
    let other = {
        let cache = cache.clone();
        thread::spawn(move || {
            let runs = AtomicU64::new(0);
            let x = cache.read(b, 0..50_000, plain(2, &runs)).unwrap();
            let y = cache.read(a, 100..200, plain(1, &runs)).unwrap();
            same(&x, 2, 0..50_000);
            same(&y, 1, 100..200);
            tx.send(()).unwrap();
        })
    };
    let got = cache
        .read(a, 20_000..30_000, |s| {
            rx.recv_timeout(Duration::from_secs(20)).map_err(|_| io::Error::other("the other reader was stopped: a lock is held during the fill"))?;
            plain(1, &AtomicU64::new(0))(s)
        })
        .unwrap();
    same(&got, 1, 20_000..30_000);
    other.join().unwrap();
}

/// A filler that fails or panics leaves nothing behind: its charges go back, the next read runs a filler again
/// (no entry says "done"), and a reader that waited for it builds the range itself.
#[test]
fn a_failed_or_panicking_filler_leaves_nothing() {
    let _g = serial();
    let budget = Budget::new(16 * MB);
    let cache = Arc::new(RangeCache::new(&budget, 16 * MB));
    let f = FileId::new();
    let runs = AtomicU64::new(0);
    drop(cache.read(f, 0..10, plain(3, &runs)).unwrap());
    let base = budget.charged();
    let e = cache
        .read(f, 100..100_000, |s| {
            s.put(&[0u8; 50])?;
            let _held = s.reserve(4096)?;
            Err(io::Error::new(io::ErrorKind::InvalidData, "block 3 (zstd): its checksum is wrong"))
        })
        .unwrap_err();
    assert!(e.to_string().contains("checksum"), "the filler's error comes back: {e}");
    assert_eq!(budget.charged(), base, "the failed range's charges went back");
    same(&cache.read(f, 100..100_000, plain(3, &runs)).unwrap(), 3, 100..100_000);
    // A panic, with a reader waiting for the same range.
    let (started_tx, started_rx) = mpsc::channel();
    let panicker = {
        let cache = cache.clone();
        thread::spawn(move || {
            let _ = cache.read(f, 200_000..300_000, |_s| {
                started_tx.send(()).unwrap();
                thread::sleep(Duration::from_millis(200));
                panic!("a planted panic of a filler");
            });
        })
    };
    started_rx.recv().unwrap();
    let runs2 = AtomicU64::new(0);
    let waited = cache.read(f, 250_000..250_010, plain(3, &runs2)).unwrap();
    same(&waited, 3, 250_000..250_010);
    assert_eq!(runs2.load(Ordering::Relaxed), 1, "the waiting reader built its range itself after the panic");
    assert!(panicker.join().is_err());
    let c = cache.counts();
    assert_eq!(c.fill_errors, 2, "{c:?}");
    drop(waited);
    assert_eq!(budget.charged(), base + (100_000 - 100) + ENTRY_COST + 10 + ENTRY_COST);
}

/// Readers on many threads at once, nested and overlapping ranges of three files, some held: every byte right,
/// the budget kept, and at the end every charge back.
#[test]
fn concurrent_readers_of_nested_and_overlapping_ranges() {
    let _g = serial();
    let budget = Budget::new(3 * MB);
    let cache = Arc::new(RangeCache::new(&budget, 2 * MB));
    let files: Arc<Vec<FileId>> = Arc::new((0..3).map(|_| FileId::new()).collect());
    let runs = Arc::new(AtomicU64::new(0));
    let refused = Arc::new(AtomicU64::new(0));
    watch(&budget);
    let threads: Vec<_> = (0..8u64)
        .map(|t| {
            let (cache, files, runs, refused, budget) = (cache.clone(), files.clone(), runs.clone(), refused.clone(), budget.clone());
            thread::spawn(move || {
                let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (t + 1);
                let mut rnd = |n: usize| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x % n as u64) as usize
                };
                let mut holds: Vec<(OwnedBytes, u64, Range<usize>)> = Vec::with_capacity(8);
                for _ in 0..2000 {
                    let f = rnd(3);
                    // A few big "columns" and many reads inside or across them.
                    let col = rnd(8) * 200_000;
                    let r = match rnd(4) {
                        0 => col..col + 200_000,
                        1 => {
                            let s = col + rnd(199_000);
                            s..s + 1 + rnd(1000)
                        }
                        2 => {
                            let s = col + 150_000 + rnd(40_000);
                            s..s + 30_000 + rnd(50_000)
                        }
                        _ => {
                            let s = rnd(1_600_000);
                            s..s + 1 + rnd(5000)
                        }
                    };
                    match cache.read(files[f], r.clone(), plain(f as u64 + 100, &runs)) {
                        Ok(b) => {
                            same(&b, f as u64 + 100, r.clone());
                            if rnd(10) == 0 && holds.len() < holds.capacity() {
                                holds.push((b, f as u64 + 100, r));
                            }
                        }
                        Err(e) => {
                            assert_eq!(e.kind(), io::ErrorKind::OutOfMemory, "{e}");
                            refused.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    assert!(budget.charged() <= budget.cap());
                    if rnd(20) == 0 && !holds.is_empty() {
                        let k = rnd(holds.len());
                        let (b, seed, r) = holds.swap_remove(k);
                        same(&b, seed, r);
                    }
                }
                for (b, seed, r) in holds {
                    same(&b, seed, r);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let (excess, peak) = unwatch();
    let c = cache.counts();
    eprintln!(
        "concurrent_readers: {c:?}, refused {}, most bytes above the charge {excess}, peak {peak} of {}",
        refused.load(Ordering::Relaxed),
        budget.cap()
    );
    // Thread stacks are not heap; each thread's handles (8 at most) and its own few allocations are not charged.
    assert!(excess <= 8 * (8 * 64 + (16 << 10)), "{excess} above the charge");
    assert!(c.hits_inside > 0 && c.waits > 0 && c.fills > 0, "{c:?}");
    assert_eq!(budget.charged(), c.kept as usize + budget.retired().1 + 3 * FILE_COST, "every charge is a kept range, a retired range or a file");
    for &f in files.iter() {
        cache.forget(f);
    }
    budget.sweep();
    assert_eq!(budget.charged(), 0, "every charge back");
}

// ---------------------------------------------------------------------------------------------------------------
// Rule 9: whole or nothing

/// A filler that writes too little or too much is an error; its bytes are never shown and nothing is charged after.
#[test]
fn a_short_or_long_fill_is_an_error() {
    let _g = serial();
    let budget = Budget::new(MB);
    let cache = RangeCache::new(&budget, MB);
    let f = FileId::new();
    let e = cache.read(f, 0..100, |s| s.put(&[1; 99])).unwrap_err();
    assert!(e.to_string().contains("99 of the 100"), "{e}");
    let e = cache.read(f, 0..100, |s| s.put(&[1; 101])).unwrap_err();
    assert!(e.to_string().contains("past the end"), "{e}");
    let e = cache.read(f, 0..100, |s| s.put_with(101, |_| Ok(()))).unwrap_err();
    assert!(e.to_string().contains("asked for 101"), "{e}");
    // `put_with` writes in place; a failed one does not count.
    let e = cache.read(f, 0..100, |s| s.put_with(100, |_| Err::<(), _>(io::Error::other("unpack failed")))).unwrap_err();
    assert!(e.to_string().contains("unpack failed"), "{e}");
    assert_eq!(budget.charged(), FILE_COST, "only the file's own entry is charged");
    let b = cache
        .read(f, 0..100, |s| {
            s.put(&[7; 40])?;
            s.put_with(60, |out| {
                out.fill(9);
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(&b[..40], &[7; 40]);
    assert_eq!(&b[40..], &[9; 60]);
}

// ---------------------------------------------------------------------------------------------------------------
// The real reads of a store

mod real {
    use super::*;
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::Weak;
    use std::time::Instant;

    use magpiedb::{Filter, GroupBy, GroupKey, Metric, Sort, StrField, Store, Text, TraceFilter, TraceQuery};
    use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
    use tantivy::directory::{DirectoryLock, FileHandle, Lock, MmapDirectory, WatchCallback, WatchHandle, WritePtr};
    use tantivy::{Directory, HasLen};

    /// The logical block of a packed file (stage 2): the filler reads the plain file block by block, as a decoder
    /// unpacks block after block, and charges a block window and a decoder context first.
    const BLOCK: usize = 16 << 10;
    const DECODER: usize = 160 << 10;

    #[derive(Default)]
    pub struct Stats {
        pub reads: AtomicU64,
        pub bytes: AtomicU64,
        pub mismatches: AtomicU64,
        /// Reads compared in full with the file (the first read of a (file, range, address)), their bytes, and the
        /// repeats compared at three places of 64 bytes (the cache's memory is immutable: a repeat of the same
        /// range at the same address holds the bytes already compared).
        pub full_checks: AtomicU64,
        pub full_check_bytes: AtomicU64,
        pub sampled_checks: AtomicU64,
        pub verified: Mutex<std::collections::HashSet<(String, usize, usize, usize)>>,
        pub refusals: AtomicU64,
        /// Reads that asked the allocator for more than they charged (+ their handle).
        pub over: AtomicU64,
        pub asked: AtomicU64,
        pub allowed: AtomicU64,
        pub most_over: AtomicU64,
    }

    /// A Tantivy folder whose `.term` and `.fast` files are read through the range cache (the plain file stands for
    /// the unpacked bytes); every other file and call goes to the folder it wraps.
    #[derive(Clone)]
    pub struct CachedDir {
        inner: MmapDirectory,
        cache: Arc<RangeCache>,
        open: Arc<Mutex<HashMap<PathBuf, Weak<CachedFile>>>>,
        log: Option<Arc<Log>>,
        stats: Arc<Stats>,
    }

    impl std::fmt::Debug for CachedDir {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "CachedDir({:?})", self.inner)
        }
    }

    pub struct CachedFile {
        name: String,
        raw: Arc<dyn FileHandle>,
        id: FileId,
        cache: Arc<RangeCache>,
        log: Option<Arc<Log>>,
        stats: Arc<Stats>,
    }

    impl std::fmt::Debug for CachedFile {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "CachedFile({})", self.name)
        }
    }

    impl Drop for CachedFile {
        fn drop(&mut self) {
            self.cache.forget(self.id);
        }
    }

    impl HasLen for CachedFile {
        fn len(&self) -> usize {
            self.raw.len()
        }
    }

    impl FileHandle for CachedFile {
        fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
            if r.start > r.end || r.end > self.raw.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: read of {r:?}", self.name)));
            }
            let charged = AtomicUsize::new(0);
            let before = ASKED.with(|a| a.get());
            let got = self.cache.read(self.id, r.clone(), |s| {
                let _ctx = s.reserve(DECODER)?;
                let first = s.start() / BLOCK;
                let end = s.start() + s.len();
                charged.store(s.len() + ENTRY_COST + FILE_COST + DECODER, Ordering::Relaxed);
                for i in first..end.div_ceil(BLOCK) {
                    let (a, b) = ((i * BLOCK).max(s.start()), ((i + 1) * BLOCK).min(end));
                    let block = self.raw.read_bytes(a..b)?;
                    s.put(&block)?;
                }
                Ok(())
            });
            let asked = ASKED.with(|a| a.get()) - before;
            let got = match got {
                Ok(b) => b,
                Err(e) => {
                    if e.kind() == io::ErrorKind::OutOfMemory {
                        self.stats.refusals.fetch_add(1, Ordering::Relaxed);
                    }
                    return Err(e);
                }
            };
            // The allocations of this read: its range and bookkeeping when it filled (charged first), and the
            // handle it returns (an Arc of 32 bytes; 64 allowed).
            let allowed = charged.load(Ordering::Relaxed) as u64 + 64;
            self.stats.asked.fetch_add(asked, Ordering::Relaxed);
            self.stats.allowed.fetch_add(allowed, Ordering::Relaxed);
            if asked > allowed {
                self.stats.over.fetch_add(1, Ordering::Relaxed);
                self.stats.most_over.fetch_max(asked - allowed, Ordering::Relaxed);
            }
            let want = self.raw.read_bytes(r.clone())?;
            let key = (self.name.clone(), r.start, r.end, at(&got));
            let first = !self.stats.verified.lock().unwrap().contains(&key);
            let same = if first || got.len() != want.len() {
                self.stats.full_checks.fetch_add(1, Ordering::Relaxed);
                self.stats.full_check_bytes.fetch_add(r.len() as u64, Ordering::Relaxed);
                got.as_slice() == want.as_slice()
            } else {
                self.stats.sampled_checks.fetch_add(1, Ordering::Relaxed);
                let n = got.len();
                let mid = n / 2;
                [0..n.min(64), n.saturating_sub(64)..n, mid.saturating_sub(32)..(mid + 32).min(n)].into_iter().all(|x| got[x.clone()] == want[x])
            };
            if !same {
                self.stats.mismatches.fetch_add(1, Ordering::Relaxed);
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{}: {r:?}: the cache gave other bytes than the file", self.name)));
            }
            if first {
                self.stats.verified.lock().unwrap().insert(key);
            }
            self.stats.reads.fetch_add(1, Ordering::Relaxed);
            self.stats.bytes.fetch_add(r.len() as u64, Ordering::Relaxed);
            if let Some(log) = &self.log {
                log.put(&self.name, r.start, r.end);
            }
            Ok(got)
        }
    }

    /// The ordered reads of a run: a u32 per read (little endian) in `<log>`, the id of its (file, start, end),
    /// and the list of the ranges by id in `<log>.ranges`.
    pub struct Log {
        inner: Mutex<(std::io::BufWriter<std::fs::File>, HashMap<(String, usize, usize), u32>, Vec<(String, usize, usize)>)>,
    }

    impl Log {
        pub fn create(p: &Path) -> Log {
            Log { inner: Mutex::new((std::io::BufWriter::new(std::fs::File::create(p).unwrap()), HashMap::new(), Vec::new())) }
        }

        fn put(&self, name: &str, a: usize, b: usize) {
            let mut l = self.inner.lock().unwrap();
            let (w, ids, list) = &mut *l;
            let key = (name.to_string(), a, b);
            let id = match ids.get(&key) {
                Some(&id) => id,
                None => {
                    let id = list.len() as u32;
                    ids.insert(key.clone(), id);
                    list.push(key);
                    id
                }
            };
            let _ = w.write_all(&id.to_le_bytes());
        }

        /// Flushes the log, writes the list of ranges, and gives (reads, the list).
        fn finish(&self, p: &Path) -> (u64, Vec<(String, usize, usize)>) {
            let mut l = self.inner.lock().unwrap();
            l.0.flush().unwrap();
            let mut text = String::new();
            for (id, (n, a, b)) in l.2.iter().enumerate() {
                let _ = writeln!(text, "{id} {n} {a} {b}");
            }
            std::fs::write(p.with_extension("ranges"), text).unwrap();
            (std::fs::metadata(p).unwrap().len() / 4, l.2.clone())
        }
    }

    fn cached_ext(p: &Path) -> bool {
        matches!(p.extension().and_then(|e| e.to_str()), Some("term" | "fast"))
    }

    impl CachedDir {
        pub fn new(path: &Path, cache: &Arc<RangeCache>, log: Option<Arc<Log>>, stats: &Arc<Stats>) -> CachedDir {
            CachedDir { inner: MmapDirectory::open(path).unwrap(), cache: cache.clone(), open: Arc::default(), log, stats: stats.clone() }
        }
    }

    impl Directory for CachedDir {
        fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
            if !cached_ext(path) {
                return self.inner.get_file_handle(path);
            }
            let mut open = self.open.lock().unwrap();
            if let Some(f) = open.get(path).and_then(Weak::upgrade) {
                return Ok(f);
            }
            let f = Arc::new(CachedFile {
                name: path.display().to_string(),
                raw: self.inner.get_file_handle(path)?,
                id: FileId::new(),
                cache: self.cache.clone(),
                log: self.log.clone(),
                stats: self.stats.clone(),
            });
            open.insert(path.to_path_buf(), Arc::downgrade(&f));
            Ok(f)
        }
        fn delete(&self, path: &Path) -> Result<(), DeleteError> {
            self.inner.delete(path)
        }
        fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
            self.inner.exists(path)
        }
        fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
            self.inner.open_write(path)
        }
        fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
            self.inner.atomic_read(path)
        }
        fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
            self.inner.atomic_write(path, data)
        }
        fn sync_directory(&self) -> io::Result<()> {
            self.inner.sync_directory()
        }
        fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
            self.inner.acquire_lock(lock)
        }
        fn watch(&self, cb: WatchCallback) -> tantivy::Result<WatchHandle> {
            self.inner.watch(cb)
        }
    }

    fn sha(s: &str) -> String {
        ring::digest::digest(&ring::digest::SHA256, s.as_bytes()).as_ref().iter().fold(String::new(), |mut o, b| {
            let _ = write!(o, "{b:02x}");
            o
        })
    }

    /// Q1 to Q8 of the bench (bench/magpie/src/main.rs `query`, the same calls): for each, a hash of its answer (or
    /// of its error). The truth checks of the counts and lists run on the plain open.
    pub fn queries(store: &Store, truth: &serde_json::Value, tick: &mut dyn FnMut(&str)) -> Vec<(String, String)> {
        let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
        let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
        let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
        let q5_user = truth["params"]["Q5_USER"].as_str().unwrap().to_string();
        let q7_model = truth["params"]["Q7_MODEL"].as_str().unwrap().to_string();
        let text = |t: Text| Filter { text: Some(t), ..Default::default() };
        let mut out = vec![];
        let mut put = |id: &str, a: Result<String, magpiedb::Error>| {
            out.push((id.to_string(), match a {
                Ok(s) => sha(&s),
                Err(e) => format!("error: {}", if e.to_string().contains("range cache") { "range cache refused" } else { "other" }),
            }));
            tick(id);
        };
        put("Q1", store.count(&text(Text::words(&rare))).map(|n| n.to_string()));
        put("Q2", store.search(&text(Text::words(&common)), Sort::Newest, 50).map(|h| format!("{:?}", h.into_iter().map(|h| h.span_id).collect::<Vec<_>>())));
        put("Q3", store.count(&text(Text::phrase(&phrase))).map(|n| n.to_string()));
        put("Q4", (|| {
            let mut s = String::new();
            for tr in truth["q4_traces"].as_array().unwrap() {
                for sp in store.get_trace(tr["traceId"].as_str().unwrap())? {
                    let _ = write!(s, "{}|{}|{}|{};", sp.span_id, sha(&format!("{:?}", sp.input)), sha(&format!("{:?}", sp.output)), sp.name);
                }
            }
            Ok(s)
        })());
        put("Q5", {
            let tq = TraceQuery { filter: TraceFilter { user_id: Some(q5_user.clone()), ..Default::default() }, limit: 50, ..Default::default() };
            store.find_traces(&tq).map(|l| format!("{:?}", l.traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>()))
        });
        put("Q6", {
            let f = Filter { kind: Some("model_generation".into()), from: Some(agg_from), ..Default::default() };
            store.aggregate(&f, GroupBy::Field(StrField::Model), &[Metric::TotalTokens]).map(|rows| {
                let m: std::collections::BTreeMap<String, u64> = rows.into_iter().map(|r| (match r.key { GroupKey::Str(s) => s, k => format!("{k:?}") }, r.sums[0])).collect();
                format!("{m:?}")
            })
        });
        put("Q7", {
            let tq = TraceQuery {
                any_span: vec![
                    Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() },
                    Filter { kind: Some("model_generation".into()), model: Some(q7_model.clone()), ..Default::default() },
                ],
                limit: 50,
                ..Default::default()
            };
            store.find_traces(&tq).map(|l| format!("{} {:?}", l.count, l.traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>()))
        });
        put("Q8", store.count(&Filter { text: Some(Text::words(&common)), kind: Some("tool_call".into()), from: Some(agg_from), ..Default::default() }).map(|n| n.to_string()));
        out
    }

    /// The truth of the bench for Q1, Q3, Q8 (counts), Q2, Q5 (lists) on the plain open, so the store itself is
    /// checked before it is the reference.
    pub fn check_truth(store: &Store, truth: &serde_json::Value) {
        let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
        let text = |t: Text| Filter { text: Some(t), ..Default::default() };
        assert_eq!(store.count(&text(Text::words(&needle("RARE")))).unwrap(), truth["q1_rare_spans"].as_u64().unwrap(), "Q1");
        assert_eq!(store.count(&text(Text::phrase(&needle("PHRASE")))).unwrap(), truth["q3_phrase_spans"].as_u64().unwrap(), "Q3");
        let ids: Vec<String> = store.search(&text(Text::words(&needle("COMMON"))), Sort::Newest, 50).unwrap().into_iter().map(|h| h.span_id).collect();
        let want: Vec<String> = truth["q2_newest50"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert_eq!(ids, want, "Q2");
    }

    pub fn run(store_dir: &Path, data: &Path, out: Option<&Path>, log: Option<&Path>) {
        let truth: serde_json::Value = serde_json::from_slice(&std::fs::read(data.join("truth.json")).unwrap()).unwrap();
        let plain = Store::open_on(MmapDirectory::open(store_dir).unwrap(), MmapDirectory::open(store_dir.join("traces")).unwrap()).unwrap();
        check_truth(&plain, &truth);
        let want = queries(&plain, &truth, &mut |_| {});
        drop(plain);
        let mut report = serde_json::Map::new();
        report.insert("answers_plain_sha256".into(), sha(&format!("{want:?}")).into());
        let log_file = log.map(|p| Arc::new(Log::create(p)));
        // (budget, keep, threads, reps): the planned pool (128 MiB, 64 MiB of findable ranges), the same on 4
        // threads at once, then 32 and 16 MiB to see eviction and refusal on the real reads.
        for (name, cap, keep, threads, reps, logged) in [
            ("b128-k64-seq", 128 * MB, 64 * MB, 1, 3, true),
            ("b128-k64-4threads", 128 * MB, 64 * MB, 4, 2, false),
            ("b32-k16-seq", 32 * MB, 16 * MB, 1, 2, false),
            ("b16-k8-seq", 16 * MB, 8 * MB, 1, 2, false),
        ] {
            let budget = Budget::new(cap);
            let cache = Arc::new(RangeCache::new(&budget, keep));
            let stats = Arc::new(Stats::default());
            let l = if logged { log_file.clone() } else { None };
            let t0 = Instant::now();
            let base = CUR.load(Ordering::Relaxed);
            PEAK.store(base, Ordering::Relaxed);
            let store = Store::open_on(CachedDir::new(store_dir, &cache, l.clone(), &stats), CachedDir::new(&store_dir.join("traces"), &cache, l, &stats)).unwrap();
            let mut answers: Vec<Vec<(String, String)>> = vec![];
            // Per query and repetition (one thread only): the reads of `.term`/`.fast`, the fills and the hits.
            let per_query: Mutex<Vec<serde_json::Value>> = Mutex::default();
            let at_open = {
                let c = cache.counts();
                (stats.reads.load(Ordering::Relaxed), c.fills, c.fill_bytes, c.hits_exact + c.hits_inside)
            };
            let last = Mutex::new(at_open);
            thread::scope(|s| {
                let hs: Vec<_> = (0..threads)
                    .map(|_| {
                        s.spawn(|| {
                            (0..reps)
                                .map(|rep| {
                                    queries(&store, &truth, &mut |id| {
                                        if threads > 1 {
                                            return;
                                        }
                                        let c = cache.counts();
                                        let now = (stats.reads.load(Ordering::Relaxed), c.fills, c.fill_bytes, c.hits_exact + c.hits_inside);
                                        let mut l = last.lock().unwrap();
                                        per_query.lock().unwrap().push(serde_json::json!({
                                            "q": id, "rep": rep, "reads": now.0 - l.0, "fills": now.1 - l.1, "fill_bytes": now.2 - l.2, "hits": now.3 - l.3,
                                        }));
                                        *l = now;
                                    })
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                for h in hs {
                    answers.extend(h.join().unwrap());
                }
            });
            let per_query = per_query.into_inner().unwrap();
            let peak_alloc = PEAK.load(Ordering::Relaxed) - base;
            let c = cache.counts();
            drop(store);
            budget.sweep();
            let after_close = budget.charged();
            let mut same_answers = 0;
            let mut refused_answers = 0;
            for a in &answers {
                for (got, want) in a.iter().zip(&want) {
                    assert_eq!(got.0, want.0);
                    if got.1 == want.1 {
                        same_answers += 1;
                    } else if got.1 == "error: range cache refused" {
                        refused_answers += 1;
                    } else {
                        panic!("{name}: {} gave another answer than the plain open ({})", got.0, got.1);
                    }
                }
            }
            assert_eq!(stats.mismatches.load(Ordering::Relaxed), 0, "{name}: bytes differ from the plain file");
            assert!(budget.peak() <= cap);
            let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
            let row = serde_json::json!({
                "budget": cap, "keep": keep, "threads": threads, "reps": reps,
                "queries": answers.len() * 8, "same_answers": same_answers, "refused_answers": refused_answers,
                "reads": l(&stats.reads), "read_bytes": l(&stats.bytes), "byte_mismatches": l(&stats.mismatches), "refused_reads": l(&stats.refusals),
                "reads_compared_in_full": l(&stats.full_checks), "bytes_compared_in_full": l(&stats.full_check_bytes), "repeats_compared_at_3_places": l(&stats.sampled_checks),
                "fills": c.fills, "fill_bytes": c.fill_bytes, "hits_exact": c.hits_exact, "hits_inside": c.hits_inside,
                "waits": c.waits, "evicted": c.evicted, "displaced": c.displaced, "not_kept": c.not_kept,
                "entries_at_end": c.entries, "kept_bytes_at_end": c.kept, "held_bytes_at_end": c.held_bytes,
                "charged_peak": budget.peak(), "charged_after_close_and_sweep": after_close,
                "reads_that_asked_more_than_charged": l(&stats.over), "most_bytes_over_on_one_read": l(&stats.most_over),
                "bytes_asked_in_reads": l(&stats.asked), "bytes_allowed_in_reads": l(&stats.allowed),
                "process_alloc_peak_above_start": peak_alloc,
                "seconds_not_a_timing": t0.elapsed().as_secs_f64(),
                "reads_fills_fillbytes_hits_at_open": [at_open.0, at_open.1, at_open.2, at_open.3],
                "per_query": per_query,
            });
            eprintln!("{name}: {row}");
            report.insert(name.into(), row);
            assert_eq!(after_close, 0, "{name}: every charge back after the store closed");
        }
        if let (Some(p), Some(lf)) = (log, log_file) {
            let (reads, list) = lf.finish(p);
            let ids = std::fs::read(p).unwrap();
            let mut count = vec![0u64; list.len()];
            for c in ids.chunks_exact(4) {
                count[u32::from_le_bytes(c.try_into().unwrap()) as usize] += 1;
            }
            let mut by_ext: std::collections::BTreeMap<String, (u64, u64, u64)> = Default::default();
            let mut by_size: std::collections::BTreeMap<&str, (u64, u64)> = Default::default();
            for ((n, a, b), k) in list.iter().zip(&count) {
                let e = by_ext.entry(n.rsplit('.').next().unwrap().to_string()).or_default();
                e.0 += k;
                e.1 += k * (b - a) as u64;
                e.2 += 1;
                let len = b - a;
                let bucket = if len < 64 { "a: <64 B" } else if len < 4096 { "b: 64 B-4 KiB" } else if len < 65536 { "c: 4-64 KiB" } else if len < 1 << 20 { "d: 64 KiB-1 MiB" } else { "e: >=1 MiB" };
                let z = by_size.entry(bucket).or_default();
                z.0 += k;
                z.1 += 1;
            }
            let mut top: Vec<(u64, usize)> = count.iter().zip(&list).map(|(&k, (_, a, b))| (k, b - a)).collect();
            top.sort_by(|x, y| y.cmp(x));
            report.insert("pattern".into(), serde_json::json!({
                "reads": reads, "distinct_ranges": list.len(),
                "sha256_of_log": ring::digest::digest(&ring::digest::SHA256, &ids).as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>(),
                "by_extension_reads_logicalbytes_distinct": by_ext,
                "by_range_length_reads_distinct": by_size,
                "most_read_ranges_count_length": top.into_iter().take(10).collect::<Vec<_>>(),
                "what": "the ordered (file, start, end) reads of the run b128-k64-seq (3 repetitions of Q1..Q8): ids in the log, the ranges in <log>.ranges; in /tmp, not committed (file names are segment ids, no text)",
            }));
        }
        if let Some(out) = out {
            std::fs::write(out, serde_json::to_string_pretty(&serde_json::Value::Object(report)).unwrap()).unwrap();
        }
    }
}

/// The real `.term`/`.fast` reads of a store built from `small`, through the cache: every read checked against the
/// plain file (in full the first time a range comes from a given address, at three places of 64 bytes on a repeat:
/// one 2.9 MB column range is read about 100,000 times per run), every answer of Q1..Q8 against the plain open (and the plain open against the
/// truth), at the planned budget, on 4 threads, and at budgets that evict and refuse. Needs:
/// `MAGPIE_T_STORE=<store folder> MAGPIE_T_DATA=<data/small>`; optional `MAGPIE_T_OUT=<result json>`,
/// `MAGPIE_T_LOG=<log of the reads>`. The store: `MAGPIE_BENCH_PIECES=1 magpie-bench ingest data/small <store>
/// zstd9-b1048576` (`docs/disk/t-decisions.md`, "Proof").
#[test]
#[ignore]
fn real_store_reads() {
    let _g = serial();
    let var = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
    let (Some(store), Some(data)) = (var("MAGPIE_T_STORE"), var("MAGPIE_T_DATA")) else {
        panic!("set MAGPIE_T_STORE and MAGPIE_T_DATA");
    };
    real::run(&store, &data, var("MAGPIE_T_OUT").as_deref(), var("MAGPIE_T_LOG").as_deref());
}
