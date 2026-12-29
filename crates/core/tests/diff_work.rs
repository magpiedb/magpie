//! The work and the memory of `Store::diff_traces`: the blocks of the doc store that it unpacks grow with the blocks
//! that the two runs are in, not with their steps, and it holds few of them at one time.
//!
//! Before, each step was read alone (`get_span`) and its block (1 MiB) unpacked for it.
//!
//! The store keeps the blocks that its reads unpacked, up to 32 MiB (D721). So the first diff of a store that was just
//! opened is counted, and then the same diff again.
//!
//! A block is counted by its allocation: an unpacked block is one allocation of bytes (alignment 1) of its size, and no
//! text of these spans is near it (the tables of the alignment are lists of numbers: another alignment). The allocator counts the thread that asks: the diff reads the spans on the thread of the caller.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use magpiedb::*;

/// The size of a block (`Options::docstore_block_bytes`, the default).
const BLOCK: usize = 1 << 20;
/// What the reads of a store keep, in blocks (`UNPACKED_BYTES` in store.rs), and one more: a block is a little larger
/// than its size.
const KEPT: usize = 33;

struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Allocations of a block; the bytes allocated now; the most at one time.
    static BLOCKS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn change(block: bool, by: isize) {
    if ON.try_with(Cell::get).unwrap_or(false) {
        BLOCKS.set(BLOCKS.get() + usize::from(block));
        LIVE.set(LIVE.get() + by);
        PEAK.set(PEAK.get().max(LIVE.get()));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        change(layout.align() == 1 && layout.size() >= BLOCK / 2, layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        change(false, -(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        change(false, new_size as isize - layout.size() as isize);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (blocks unpacked, the most bytes at one time) of `f`.
fn count<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    (BLOCKS.set(0), LIVE.set(0), PEAK.set(0));
    ON.set(true);
    let out = f();
    ON.set(false);
    (out, BLOCKS.get(), PEAK.get().max(0) as usize)
}

/// About `bytes` of words that no other text has.
fn text(bytes: usize, n: u64) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes + 16);
    let mut x = (n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    while s.len() < bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let _ = write!(s, "{:x} ", x >> 24);
    }
    s
}

const T0: i64 = 1_700_000_000_000;

fn span(trace: &str, i: u64, bytes: usize) -> Span {
    let mut s = Span::new(trace, format!("{trace}-{i:06}"), "tool_call", T0 + i as i64);
    (s.name, s.ended_at) = (format!("step {}", i % 7), Some(s.started_at + 5));
    s.parent_span_id = (i > 0).then(|| format!("{trace}-000000"));
    s.input = text(bytes, i);
    s
}

/// A new empty folder, made at once, deleted at the end.
struct Tmp(std::path::PathBuf);

impl Tmp {
    fn new() -> Tmp {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-diff-work-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir(&d).expect("a new folder");
        Tmp(d)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The store closes before its folder goes.
struct Fixture(Store, Tmp);

fn store(batches: impl IntoIterator<Item = Vec<Span>>) -> Fixture {
    store_with(false, batches)
}

fn store_with(pieces: bool, batches: impl IntoIterator<Item = Vec<Span>>) -> Fixture {
    let dir = Tmp::new();
    let options = || Options { durability: Durability::None, commit_interval: None, docstore_block_bytes: BLOCK, pieces, ..Default::default() };
    let st = Store::open(&dir.0, options()).unwrap();
    for b in batches {
        st.write(b).unwrap();
        st.commit().unwrap();
    }
    // The merges of the commits end here: `close` waits for them. A read-only store follows its writer on its own, and
    // a merge that ends between the two diffs of a test takes the kept blocks of the old segments with it (seen once
    // on a slow machine: the second diff unpacked 1 block).
    st.close().unwrap();
    Fixture(Store::open(&dir.0, options()).unwrap(), dir)
}

/// (blocks unpacked, the most bytes at one time) of the first diff of a store that was just opened, and of the same diff
/// again; and how many texts with a pointer the first one put together.
struct Work {
    diff: TraceDiff,
    first: (usize, usize),
    again: (usize, usize),
    pointed: u64,
}

fn diff(fx: &Fixture, steps: usize) -> Work {
    let q = DiffQuery { a: "a".into(), b: "b".into(), max_steps: Some(steps), ..Default::default() };
    let st = Store::open(&fx.1.0, Options { read_only: true, ..Default::default() }).unwrap();
    let (diff, blocks, peak) = count(|| st.diff_traces(&q).unwrap());
    let (first, pointed) = ((blocks, peak), testing::owner_counts(&st)[5]);
    let (same, blocks, peak) = count(|| st.diff_traces(&q).unwrap());
    assert_eq!(format!("{same:?}"), format!("{diff:?}"));
    println!("{steps} steps a run, (blocks unpacked, bytes at the most): {first:?}, again {:?}", (blocks, peak));
    Work { diff, first, again: (blocks, peak), pointed }
}

#[test]
fn the_blocks_unpacked_grow_with_the_blocks_of_the_runs_not_with_the_steps() {
    // Two runs of 10,000 spans, 200 bytes of text each, side by side: about 6 blocks.
    let fx = store([(0..10_000).flat_map(|i| [span("a", i, 200), span("b", i, 200)]).collect()]);
    for steps in [50, 500, 2_000] {
        let Work { diff: d, first: (blocks, peak), again, .. } = diff(&fx, steps);
        assert_eq!((d.counts.same, d.a.step_count, d.a.span_count), (steps, steps, 10_000));
        // One for each step before. (The first 50 steps of both runs are in one block.)
        assert!((1..=8).contains(&blocks), "{steps} steps: {blocks} blocks");
        assert!(peak < 24 * BLOCK, "{steps} steps: {peak} bytes at one time"); // with the table of the alignment
        assert_eq!(again.0, 0, "{steps} steps: the store has the blocks still");
    }
}

#[test]
fn a_run_written_twice_unpacks_each_block_of_both_copies_once() {
    // Every span two times, in two segments or in one: two places of the doc store that go forward side by side.
    let run = |t: &str| (0..1_500).map(|i| span(t, i, 2_000)).collect::<Vec<_>>();
    for one in [false, true] {
        let batches = match one {
            true => vec![[run("a"), run("a"), run("b"), run("b")].concat()],
            false => vec![run("a"), run("a"), run("b"), run("b")],
        };
        let fx = store(batches);
        let Work { diff: d, first: (blocks, _), again, .. } = diff(&fx, 1_500); // `maxSteps` counts the copies too: 750 steps
        assert_eq!((d.counts.same, d.a.span_count), (750, 3_000));
        assert!((6..=40).contains(&blocks), "one commit {one}: {blocks} blocks for about 6 MB of text");
        assert_eq!(again.0, 0, "one commit {one}");
    }
}

#[test]
fn a_run_between_thousands_of_others_unpacks_no_block_twice_and_holds_few() {
    // Each step has a block of its own: 60 other spans of 20 KB between two steps of a run.
    let steps = 60;
    let batch = |i: u64| {
        let mut v: Vec<Span> = (0..60).map(|k| span(&format!("o{i}-{k}"), 0, 20_000)).collect();
        v.extend([span("a", i, 100), span("b", i, 100)]);
        v
    };
    let fx = store((0..6).map(|c| (c * 10..(c + 1) * 10).flat_map(batch).collect()));
    let Work { diff: d, first, again, .. } = diff(&fx, steps);
    assert_eq!(d.counts.same, steps);
    // More blocks than the store keeps: the second diff unpacks them again, and takes the room of the old ones.
    for (blocks, peak, most) in [(first.0, first.1, KEPT + 6), (again.0, again.1, 6)] {
        assert!((KEPT..=2 * steps).contains(&blocks), "{blocks} blocks: more than one for each step");
        assert!(peak < most * BLOCK, "{peak} bytes at one time");
    }
}

#[test]
fn a_run_past_the_text_bound_reads_at_most_the_bound_twice() {
    // Written newest first: the order of the doc store is the other way round, the worst case for the bound.
    let mut spans: Vec<Span> = (0..400).flat_map(|i| [span("a", i, 20_000), span("b", i, 20_000)]).collect();
    spans.reverse();
    let fx = store([spans]);
    testing::DOC_READS.set(Some(Vec::new()));
    let d = internals::with_diff_text_bytes(1_000_000, || fx.0.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), ..Default::default() }).unwrap());
    let reads = testing::DOC_READS.take().unwrap().len();
    assert_eq!((d.a.step_count, d.a.truncated, d.a.steps[1].span_id.as_str()), (50, true, "a-000001"));
    assert_eq!(reads, 200, "50 spans of each run in the order of the store, then the first 50 by start");
}

#[test]
fn a_run_whose_texts_point_to_other_spans_keeps_its_bounds() {
    // `Options::pieces`: each span sends the 40 KB of the first span of its batch again. 8 commits.
    let run = |t: &str, c: u64| -> Vec<Span> {
        let again = text(40_000, c * 100);
        (c * 100..(c + 1) * 100).map(|i| { let mut s = span(t, i, 3_000); s.input = again.clone() + &s.input; s }).collect()
    };
    let fx = store_with(true, (0..8).map(|c| [run("a", c), run("b", c)].concat()));
    let Work { diff: d, first: (blocks, peak), again, pointed } = diff(&fx, 800);
    assert_eq!(d.counts.same, 800);
    assert!(pointed >= 1_000, "few texts with a pointer: the test asks nothing");
    assert!((5..=100).contains(&blocks), "{blocks} blocks for about 5 MB of stored text in 8 commits");
    assert!(peak < 24 * BLOCK, "{peak} bytes at one time");
    assert_eq!(again.0, 0, "the store has the blocks still");
}
