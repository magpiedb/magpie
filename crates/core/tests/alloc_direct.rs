//! B1 of the reviews of gates 4 and 4b (2026-12-03; the re-review of `66a4ba7`, MAJOR 1): every buffer of the direct
//! path is reserved BEFORE it is made. A counting allocator counts the bytes that this thread holds while it runs the
//! direct path of a segment (`testing::IN_DIRECT`), and their peak must stay within what the direct path was granted
//! in that call (the `Room` notes of the fuel log: granted reservations only).
//!
//! The re-review's case: a phrase of absent words next to a key. `Lists` made two arrays of cursor slots and the
//! `places` lists for each different word with no reservation: a phrase of 3,000 words (accepted by the limits of a
//! query) allocated 5.6 MB four times under the default allowance of 4 MiB. And a sweep of the direct budget over
//! ordinary keyed phrases (a trace key, a user key: the texts of trace ids), so that every buffer is seen at the
//! moment the budget runs out. The allocator counts the whole process, so this file has one test only.
//!
//! WARM, on purpose: Tantivy's readers of a field (its own cache), the kept columns and positions files (reserved in
//! the reader state's budget, T22) and the tables of the reader state's cache and of the call's pins are made on a
//! cold segment, outside the direct grant; they are named in F77, not covered here.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicI64, AtomicUsize};

use magpiedb::testing::Narrow;
use magpiedb::*;

struct Counting;

/// The bytes this thread allocated and did not give back while it ran the direct path, their peak, and the largest
/// one allocation.
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);
static LARGEST: AtomicUsize = AtomicUsize::new(0);

fn in_direct() -> bool {
    testing::IN_DIRECT.try_with(|c| c.get()).unwrap_or(false)
}

fn grew(n: usize) {
    if in_direct() {
        let now = LIVE.fetch_add(n as i64, Relaxed) + n as i64;
        PEAK.fetch_max(now, Relaxed);
        LARGEST.fetch_max(n, Relaxed);
    }
}

fn shrank(n: usize) {
    if in_direct() {
        LIVE.fetch_sub(n as i64, Relaxed);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        shrank(layout.size());
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            shrank(layout.size());
            grew(new_size);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-alloc-direct-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// One count of `f` on `st`: (its result, the peak bytes the direct path held, the bytes it was granted, the largest
/// one allocation, the counts of the fast search).
fn measured(st: &Store, f: &Filter) -> (Result<u64>, i64, u64, usize, [u64; testing::FAST_COUNT]) {
    testing::log_fuel(st, true);
    let before = testing::fast_counts(st);
    LIVE.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    LARGEST.store(0, Relaxed);
    let got = st.count(f);
    let (peak, largest) = (PEAK.load(Relaxed), LARGEST.load(Relaxed));
    let granted: u64 = testing::fuel_log_all(st).iter().filter(|x| x.0 == "Room").map(|x| x.1).sum();
    testing::log_fuel(st, false);
    let now = testing::fast_counts(st);
    (got, peak, granted, largest, std::array::from_fn(|i| now[i] - before[i]))
}

#[test]
fn every_buffer_of_the_direct_path_is_reserved_before_it_is_made() -> Result<()> {
    let dirs = [dir("on"), dir("off")];
    let opts = Options { pieces: false, commit_interval: None, durability: Durability::None, ..Default::default() };
    // The re-review's store: a seed of trace `plain` with pieces off; then, with pieces on, a chat whose second call
    // points to the first, and a short span of `plain` written whole: one segment with both.
    for d in &dirs {
        let st = Store::open(d, opts.clone())?;
        st.write(vec![Span::new("plain", "seed", "gen", 0)])?;
        st.commit()?;
        st.close()?;
    }
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], opts)?];
    let history: String = (0..600).map(|i| format!("chatword{i} ")).collect();
    let mut a = Span::new("chat", "c0", "gen", 1_000);
    (a.input, a.user_id) = (history.clone(), Some("u".into()));
    let mut b = Span::new("chat", "c1", "gen", 1_001);
    (b.input, b.user_id) = (format!("{history}new words"), Some("u".into()));
    let mut c = Span::new("plain", "long", "gen", 1_002);
    (c.input, c.user_id) = ("alpha beta chatword10 chatword11 chatword12".into(), Some("u".into()));
    for st in &stores {
        st.write(vec![a.clone(), b.clone(), c.clone()])?;
        st.commit()?;
    }
    // Closed and opened again read-only: no merge moves a segment while the test measures (a new segment would be
    // cold: Tantivy's readers of its fields and its kept columns are made again, in their own budgets).
    for st in stores {
        st.close()?;
    }
    let stores = [Store::open(&dirs[0], Options { read_only: true, ..Default::default() })?, Store::open(&dirs[1], Options { read_only: true, ..Default::default() })?];
    let [on, off] = &stores;
    assert!(testing::pieces_of(on)?.iter().any(|p| p.span_id == "c1" && p.texts[0].has_recipe), "the chat points");
    let absent = |n: usize| Filter { trace_id: Some("plain".into()), text: Some(Text::phrase(&(0..n).map(|i| format!("missingword{i} ")).collect::<String>())), ..Default::default() };
    let keyed = [
        Filter { trace_id: Some("plain".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() },
        Filter { trace_id: Some("chat".into()), text: Some(Text::phrase("chatword10 chatword11 chatword12")), ..Default::default() },
        Filter { user_id: Some("u".into()), text: Some(Text::phrase("chatword10 chatword11 chatword12")), ..Default::default() },
    ];
    // Warm: the kept columns and the readers of the fields are made outside the measures.
    for f in keyed.iter().chain([&absent(20), &absent(3_000)]) {
        assert_eq!(on.count(f)?, off.count(f)?, "warm: {f:?}");
    }
    let mut bad = Vec::new();
    // 1. The re-review's phrases of absent words: 20 words under a direct budget of 1 KiB, 3,000 words under the
    // default 4 MiB; Adaptive (the answer of pieces off) and Direct (no fallback: a stop is an error).
    for (words, budget) in [(20, 1_024), (3_000, 0)] {
        let f = absent(words);
        for policy in [Narrow::Adaptive, Narrow::Direct] {
            testing::narrow(on, policy);
            testing::direct_budget(on, budget);
            let (got, peak, granted, largest, n) = measured(on, &f);
            testing::direct_budget(on, 0);
            testing::narrow(on, Narrow::Adaptive);
            if policy == Narrow::Adaptive {
                assert_eq!(got?, off.count(&f)?, "{words} words: the answer");
            }
            if peak > granted as i64 {
                bad.push(format!("{words} absent words, budget {budget}, {policy:?}: the direct path held {peak} bytes, it was granted {granted} (the largest allocation {largest}; counts {n:?})"));
            }
        }
    }
    // 2. A sweep of the direct budget over ordinary keyed phrases: at every budget the direct path holds at most
    // what it was granted, whether it answers or stops.
    let mut stops = 0;
    for f in &keyed {
        let want = off.count(f)?;
        for budget in (1..60_000).step_by(211) {
            testing::direct_budget(on, budget);
            let (got, peak, granted, largest, n) = measured(on, f);
            assert_eq!(got?, want, "budget {budget}: the answer");
            stops += n[18];
            if peak > granted as i64 {
                bad.push(format!("{f:?}, budget {budget}: the direct path held {peak} bytes, it was granted {granted} (largest {largest})"));
            }
        }
        testing::direct_budget(on, 0);
    }
    assert!(stops > 50, "the sweep stopped the direct path for room at many budgets: {stops}");
    assert!(bad.is_empty(), "{} cases over their grant, the first:\n{}", bad.len(), bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
