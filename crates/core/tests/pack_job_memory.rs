//! The tight pack, gate 5: the memory of the list of candidates of a pack job (ANU-157; finding F4 of
//! review/pack-gate5.md; docs/agent-pack-job.md). Only in a build with the test format. A file of its own: it has an
//! allocator that counts the bytes of the thread that runs the job (never the whole process: lessons.md).
#![cfg(feature = "test-next-format")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Duration;

use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

struct Counting;
thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}
fn count(n: i64) {
    let _ = ON.try_with(|on| {
        if on.get() {
            LIVE.with(|l| l.set(l.get() + n));
            PEAK.with(|p| p.set(p.get().max(LIVE.with(Cell::get))));
        }
    });
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        count(new as i64 - l.size() as i64);
        unsafe { System.realloc(p, l, new) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

/// The most bytes that a job holds until its candidates are found (step 11).
fn list_of(st: &Store, plan: &PackPlan) -> usize {
    let mut most = 0;
    let mut look = |step: u64| {
        if step == 11 {
            ON.set(false);
            most = PEAK.get();
        }
    };
    LIVE.set(0);
    PEAK.set(0);
    ON.set(true);
    let out = testing::pack_now(st, plan, Some(&mut look));
    ON.set(false);
    assert!(matches!(out.unwrap(), PackOutcome::Done(_)));
    most as usize
}

/// 120,000 old documents in 6,000 traces that are not packed, and a list of 50 traces and 1,000 documents: the memory
/// follows the list, not the store.
#[test]
fn the_list_of_candidates_does_not_grow_with_the_store() {
    let dir = std::env::temp_dir().join(format!("magpie-pack-job-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() }).unwrap();
    let load = |from: i64| {
        for part in 0..30 {
            // Long traces, dealt out over the segments, so that no segment has a whole one.
            let spans = (0..200).flat_map(|t| (0..10).map(move |i| Span::new(format!("t{:05}", from + t + part % 15 * 200), format!("s{part}-{i}"), "tool_call", (from + t) * 1000 + part * 10 + i)));
            st.write(spans.collect::<Vec<_>>()).unwrap();
        }
        st.commit().unwrap();
    };
    let plan = PackPlan { quiet: Duration::ZERO, min_new: 0, max_traces: 50, max_rows: 1_000, ..PackPlan::before(i64::MAX) };
    load(0);
    let small = list_of(&st, &plan);
    load(3_000);
    load(6_000);
    load(9_000);
    let large = list_of(&st, &plan);
    println!("LIST: {small} bytes with 60,000 documents, {large} bytes with 240,000 less what was packed");
    // 16 bytes for each document would be 3.8 MB, and a number and a time for each trace some hundred KB.
    assert!(large < 128 << 10, "the list of candidates took {large} bytes ({small} in the smaller store)");
    // A list with room for 3,000 traces (60,000 documents) and for 1,000 documents: the documents have a bound too.
    let rows = list_of(&st, &PackPlan { max_traces: 3_000, ..plan });
    println!("LIST: {rows} bytes with a list of 3,000 traces and 1,000 documents");
    assert!(rows < 700 << 10, "the list of candidates took {rows} bytes");
    st.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
