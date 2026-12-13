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
//! The heap of a cursor is kept APART (the re-plant of 2026-12-04: R6 and Q3 to Q6 were not caught). A cursor is
//! reserved 4,096 bytes (`CURSOR_BYTES`), and on a local store its open allocates about 32 bytes (Tantivy's
//! `OwnedBytes::empty()` for a list with no skip data): one cursor's room hid every other buffer under 4 KiB. So
//! what a list's open allocates (`testing::IN_CURSOR`) is counted against the cursors' reservations (`RoomCursor`),
//! everything else against the other reservations (`Room`), and every open needs a reservation of its own.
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

/// The bytes the direct path's threads allocated and did not give back, apart from the heap of cursors, and their
/// peak; the same for the heap of cursors (`C_LIVE`, `C_PEAK`); the largest one allocation.
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);
static C_LIVE: AtomicI64 = AtomicI64::new(0);
static C_PEAK: AtomicI64 = AtomicI64::new(0);
static LARGEST: AtomicUsize = AtomicUsize::new(0);
/// The addresses of the cursors' heap that is not given back yet (0: a free place), so that its free is counted
/// in its own pool.
static CURSOR_HEAP: [AtomicUsize; 4096] = [const { AtomicUsize::new(0) }; 4096];

fn in_direct() -> bool {
    testing::IN_DIRECT.try_with(|c| c.get()).unwrap_or(false)
}

fn in_cursor() -> bool {
    testing::IN_CURSOR.try_with(|c| c.get()).unwrap_or(false)
}

fn grew(p: *mut u8, n: usize) {
    if !in_direct() {
        return;
    }
    LARGEST.fetch_max(n, Relaxed);
    if in_cursor() {
        let slot = CURSOR_HEAP.iter().find(|s| s.compare_exchange(0, p as usize, Relaxed, Relaxed).is_ok());
        assert!(slot.is_some(), "more than 4,096 blocks of cursor heap at once");
        let now = C_LIVE.fetch_add(n as i64, Relaxed) + n as i64;
        C_PEAK.fetch_max(now, Relaxed);
    } else {
        let now = LIVE.fetch_add(n as i64, Relaxed) + n as i64;
        PEAK.fetch_max(now, Relaxed);
    }
}

fn shrank(p: *mut u8, n: usize) {
    if !in_direct() {
        return;
    }
    if CURSOR_HEAP.iter().any(|s| s.compare_exchange(p as usize, 0, Relaxed, Relaxed).is_ok()) {
        C_LIVE.fetch_sub(n as i64, Relaxed);
    } else {
        LIVE.fetch_sub(n as i64, Relaxed);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(p, layout.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grew(p, layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        shrank(ptr, layout.size());
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Counted as a free of the old block, then a new block (in the pool of the moment).
        shrank(ptr, layout.size());
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            grew(p, new_size);
        } else {
            grew(ptr, layout.size());
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-direct-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// One count of `f` on `st`.
struct Measure {
    got: Result<u64>,
    /// The peak bytes the direct path held apart from the heap of cursors, and the bytes it was granted (`Room`).
    peak: i64,
    granted: u64,
    /// The peak heap of its cursors, and their reservations (`RoomCursor`).
    c_peak: i64,
    c_granted: u64,
    /// The lists it opened (a cursor or a WALK) and the reservations of cursors noted (one for each open).
    opens: u64,
    c_notes: u64,
    largest: usize,
    /// The counts of the fast search.
    n: [u64; testing::FAST_COUNT],
}

impl Measure {
    /// What is over its reservation, if anything.
    fn over(&self) -> Option<String> {
        let mut why = Vec::new();
        if self.peak > self.granted as i64 {
            why.push(format!("held {} bytes, granted {}", self.peak, self.granted));
        }
        if self.c_peak > self.c_granted as i64 {
            why.push(format!("the cursors' heap {} bytes, their reservations {}", self.c_peak, self.c_granted));
        }
        if self.opens > self.c_notes {
            why.push(format!("{} lists opened, {} cursors reserved", self.opens, self.c_notes));
        }
        (!why.is_empty()).then(|| format!("{} (the largest allocation {}; counts {:?})", why.join("; "), self.largest, self.n))
    }
}

fn measured(st: &Store, f: &Filter) -> Measure {
    testing::log_fuel(st, true);
    let before = testing::fast_counts(st);
    for s in &CURSOR_HEAP {
        s.store(0, Relaxed);
    }
    for x in [&LIVE, &PEAK, &C_LIVE, &C_PEAK] {
        x.store(0, Relaxed);
    }
    LARGEST.store(0, Relaxed);
    let got = st.count(f);
    let (peak, c_peak, largest) = (PEAK.load(Relaxed), C_PEAK.load(Relaxed), LARGEST.load(Relaxed));
    let log = testing::fuel_log_all(st);
    let sum = |what: &str| log.iter().filter(|x| x.0 == what).map(|x| x.1).sum::<u64>();
    let count = |what: &str| log.iter().filter(|x| x.0 == what).count() as u64;
    let opens = testing::fuel_reads(st)[0] + count("Walk");
    testing::log_fuel(st, false);
    let now = testing::fast_counts(st);
    Measure { got, peak, granted: sum("Room"), c_peak, c_granted: sum("RoomCursor"), opens, c_notes: count("RoomCursor"), largest, n: std::array::from_fn(|i| now[i] - before[i]) }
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
    // A chat in a trace with a long id (2,000 bytes; ids have no limit of their own): a buffer of the size of a
    // trace id that is not reserved is then larger than what the work's map reservations leave spare (Q6 of the
    // re-plant: the key of `holds`, 4 bytes for `chat`, was not caught).
    let long_id = "t".repeat(2_000);
    let long_history: String = (0..600).map(|i| format!("longword{i} ")).collect();
    let d = Span { input: long_history.clone(), ..Span::new(&long_id, "d0", "gen", 1_003) };
    let e = Span { input: format!("{long_history}new words"), ..Span::new(&long_id, "d1", "gen", 1_004) };
    for st in &stores {
        st.write(vec![a.clone(), b.clone(), c.clone(), d.clone(), e.clone()])?;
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
    assert!(testing::pieces_of(on)?.iter().any(|p| p.span_id == "d1" && p.texts[0].has_recipe), "the chat of the long trace id points");
    let absent = |n: usize| Filter { trace_id: Some("plain".into()), text: Some(Text::phrase(&(0..n).map(|i| format!("missingword{i} ")).collect::<String>())), ..Default::default() };
    let keyed = [
        Filter { trace_id: Some("plain".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() },
        Filter { trace_id: Some("chat".into()), text: Some(Text::phrase("chatword10 chatword11 chatword12")), ..Default::default() },
        Filter { user_id: Some("u".into()), text: Some(Text::phrase("chatword10 chatword11 chatword12")), ..Default::default() },
        Filter { trace_id: Some(long_id.clone()), text: Some(Text::phrase("longword10 longword11 longword12")), ..Default::default() },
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
            let m = measured(on, &f);
            testing::direct_budget(on, 0);
            testing::narrow(on, Narrow::Adaptive);
            if let Some(why) = m.over() {
                bad.push(format!("{words} absent words, budget {budget}, {policy:?}: {why}"));
            }
            if policy == Narrow::Adaptive {
                assert_eq!(m.got?, off.count(&f)?, "{words} words: the answer");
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
            let m = measured(on, f);
            if let Some(why) = m.over() {
                bad.push(format!("{f:?}, budget {budget}: {why}"));
            }
            assert_eq!(m.got?, want, "budget {budget}: the answer");
            stops += m.n[18];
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
