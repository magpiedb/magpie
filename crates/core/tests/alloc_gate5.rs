//! Gate 5 (the review of 7c048d4, lead 3): what the work of gate 5 allocates on a segment and text field (the count
//! of a `contains` or `prefix` of several pieces, its own answer from the kept words, the fast prefix:
//! `testing::IN_GATE5`), by a counting allocator. Every buffer that grows with the data (the kept words, the lists of
//! a group, the places, the answer) is reserved in the search budget of the call BEFORE it is made; what is not
//! reserved is bounded by the query (a count for each pattern, a list of references for each group) or is Tantivy's
//! own (a list's cursor, estimated by `fast::CURSOR_BYTES`; a block of the word list). So with a small search budget
//! no single allocation of this work may pass the budget on the data of this test, and the answers are those of pieces
//! off. NOT whatever the data: on store 14 a long list read through the packed reader is held with no reservation
//! (731,252 bytes seen against a budget of 262,144; pieces off has the same limit; review of 9e81b91, M-1).
//! (what did not fit is answered by today's query or the scan, which are not counted here: they allocate as with
//! pieces off). The allocator counts every thread: one test in this file.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use magpiedb::*;

struct Counting;

static ON: AtomicBool = AtomicBool::new(false);
static LARGEST: AtomicUsize = AtomicUsize::new(0);
static SEEN: AtomicUsize = AtomicUsize::new(0);

fn on() -> bool {
    ON.load(Relaxed) && testing::IN_GATE5.try_with(|c| c.get()).unwrap_or(false)
}

fn note(n: usize) {
    if on() {
        LARGEST.fetch_max(n, Relaxed);
        SEEN.fetch_add(1, Relaxed);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-gate5-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn sp(trace: &str, id: &str, at: i64, input: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.ended_at) = (input.to_string(), Some(at + 1));
    s
}

/// A chat (pointers in the input of its later calls) and 6,000 short spans: each has `alpha` (in every span: a list
/// as a cursor) and 40 times one of 300 words that start with `pre` (each in 20 spans: read whole, 800 places a word).
/// The kept words and the matcher's lists fit a search budget of 256 KiB, but the (document, position) pairs of the
/// group `pre.*`
/// (240,000 of them, about 1.9 MB) do not: the matcher stops for room and today's query or the scan answers. No
/// allocation of gate 5's work passes the budget (an unreserved list of pairs would: planted bug M3).
#[test]
fn the_work_of_gate_5_reserves_what_grows_with_the_data() -> Result<()> {
    const BUDGET: usize = 256 << 10;
    let dirs = [dir("on"), dir("off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let mut stores = Vec::new();
    let words = |tag: &str, n: usize| -> String { (0..n).map(|i| format!("{tag}w{i} ")).collect() };
    for (d, pieces) in dirs.iter().zip([true, false]) {
        let st = Store::open(d, Options { pieces, ..opts.clone() })?;
        let mut history = String::new();
        let mut spans = Vec::new();
        for i in 0..6 {
            let input = format!("{history}{}", words(&format!("q{i}"), 60));
            history = format!("{input}{}", words(&format!("a{i}"), 60));
            spans.push(sp("chat", &format!("c{i}"), 1_000 + i as i64, &input));
        }
        spans.extend((0..6_000).map(|i| sp(&format!("p{}", i / 50), &format!("s{i}"), 2_000 + i as i64, &format!("alpha {}omega", format!("pre{}x ", i % 300).repeat(40)))));
        st.write(spans)?;
        st.commit()?;
        stores.push(st);
    }
    let (on_st, off_st) = (&stores[0], &stores[1]);
    assert!(testing::pieces_of(on_st)?.iter().any(|p| p.texts[0].has_recipe), "the chat points");
    let finds = [Text::prefix("alpha pre"), Text::contains("pha pre"), Text::prefix("q1w5 q1w6 q1"), Text::contains("1w5 q1w6 q1")];
    let mut bad = Vec::new();
    // With room (the default budget): the work runs and its biggest allocation is seen.
    testing::walks(on_st);
    for t in &finds {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        assert_eq!(on_st.count(&f)?, off_st.count(&f)?, "{t:?}");
    }
    let w = testing::walks(on_st);
    assert!(w[14] > 0 && w[9] > 0 && w[6] > 0 && w[7] > 0, "cells were made, the fast search answered, the matcher read lists: {w:?}");
    // A small budget: whatever the work makes, no allocation of it passes the budget.
    let was = testing::search_budget(on_st, BUDGET);
    LARGEST.store(0, Relaxed);
    SEEN.store(0, Relaxed);
    ON.store(true, Relaxed);
    for t in &finds {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        let (a, b) = (on_st.count(&f), off_st.count(&f));
        if a.as_ref().map_err(|e| e.to_string()) != b.as_ref().map_err(|e| e.to_string()) {
            bad.push(format!("{t:?}: {a:?} with pieces and a budget of {BUDGET} bytes, {b:?} without"));
        }
    }
    ON.store(false, Relaxed);
    testing::search_budget(on_st, was);
    let (largest, seen) = (LARGEST.load(Relaxed), SEEN.load(Relaxed));
    if seen == 0 {
        bad.push("gate 5's work allocated nothing: the flag is not set where it runs".into());
    }
    if largest > BUDGET {
        bad.push(format!("one allocation of gate 5's work is {largest} bytes, over the search budget of {BUDGET}"));
    }
    for s in stores {
        s.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    Ok(())
}
