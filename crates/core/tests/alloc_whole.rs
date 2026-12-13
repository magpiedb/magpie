//! Gate 4's whole answer (the fast search of a segment with pointers: its matcher and D) reserves its per-word
//! buffers in the search budget of the call BEFORE it makes them. Found when the probe of the gate 4c review
//! (2026-12-04) ran on the fixed direct path: after the direct path stopped for room, the whole answer made ONE
//! allocation of 5,592,000 bytes for a phrase of 3,000 absent words (`matches_in`: a list for each word, 1,864
//! bytes each, before the first look-up), with no reservation.
//!
//! The test: the policy Whole (no direct path), a search budget of 256 KiB; a phrase of 3,000 absent words, and a
//! phrase of the 600 words of a chat history (present: the matcher, and D for the span that points). No single
//! allocation of the fast search (`testing::IN_FAST`) may pass the budget, and the answers are those of pieces off.
//! The scan that answers a segment when the fast search has no room runs today's queries (Tantivy's phrase scorer
//! makes a list for each word: 1,916,928 bytes here, as with pieces off): not counted. One test in this file.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use magpiedb::testing::Narrow;
use magpiedb::*;

struct Counting;

static ON: AtomicBool = AtomicBool::new(false);
static LARGEST: AtomicUsize = AtomicUsize::new(0);

fn on() -> bool {
    ON.load(Relaxed) && testing::IN_FAST.try_with(|c| c.get()).unwrap_or(false)
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if on() {
            LARGEST.fetch_max(layout.size(), Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if on() {
            LARGEST.fetch_max(layout.size(), Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if on() {
            LARGEST.fetch_max(new_size, Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-whole-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn the_whole_answer_reserves_its_lists_before_it_makes_them() -> Result<()> {
    const BUDGET: usize = 256 << 10;
    let dirs = [dir("on"), dir("off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let mut stores = Vec::new();
    let history: String = (0..600).map(|i| format!("chatword{i} ")).collect();
    for (d, pieces) in dirs.iter().zip([true, false]) {
        let st = Store::open(d, Options { pieces, ..opts.clone() })?;
        let mut a = Span::new("chat", "c0", "gen", 1_000);
        a.input = history.clone();
        let mut b = Span::new("chat", "c1", "gen", 1_001);
        b.input = format!("{history}new words");
        st.write(vec![a, b])?;
        st.commit()?;
        stores.push(st);
    }
    let (on, off) = (&stores[0], &stores[1]);
    assert!(testing::pieces_of(on)?.iter().any(|p| p.span_id == "c1" && p.texts[0].has_recipe), "the chat points");
    let absent: String = (0..3_000).map(|i| format!("missingword{i} ")).collect();
    let queries = [Filter { text: Some(Text::phrase(&absent)), ..Default::default() }, Filter { text: Some(Text::phrase(&history)), ..Default::default() }];
    testing::narrow(on, Narrow::Whole);
    testing::search_budget(on, BUDGET);
    let mut bad = Vec::new();
    for (i, f) in queries.iter().enumerate() {
        let want = off.count(f)?;
        LARGEST.store(0, Relaxed);
        ON.store(true, Relaxed);
        let got = on.count(f);
        ON.store(false, Relaxed);
        let largest = LARGEST.load(Relaxed);
        match got {
            Ok(n) if n == want => {}
            other => bad.push(format!("query {i}: the answer {other:?}, pieces off {want}")),
        }
        if largest > BUDGET {
            bad.push(format!("query {i}: one allocation of {largest} bytes, over the search budget of {BUDGET}"));
        }
    }
    testing::search_budget(on, 0);
    testing::narrow(on, Narrow::Adaptive);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
