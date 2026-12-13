//! T22 (gate 4b, D196; docs/DESIGN-PIECES.md "Gate 4b, the next step", version 2): the preflight of a numeric
//! column allocates almost nothing (it reads bytes of the file, it never opens the column), and what the open of the
//! column allocates is at most the estimate of the preflight, for each cardinality and codec. The allocator counts
//! every byte of the process, so this file has one test only.
//!
//! Gate 4c, D302: the same for the column `trace_id` (a dictionary of sstable version 3 and a column of ordinals),
//! in segments of 1 to 100,000 trace ids: what its open (and the walk of its dictionary's blocks) allocates is at most
//! the estimate, and the part of it that is not the column of ordinals does not grow with the ids.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

struct Counting;
static TOTAL: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// On while `allocated_by` measures on this thread: only this thread's allocations count. The store's other
    /// threads (its writer, merges, the reader's reload) allocate at any moment, and a count of the whole process
    /// varied by up to 4 KB between three opens of one column after the merge with gate 4 (2026-12-04).
    static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn counted() -> bool {
    ON.try_with(|c| c.get()).unwrap_or(false)
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() && counted() {
            TOTAL.fetch_add(layout.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() && new_size > layout.size() && counted() {
            TOTAL.fetch_add(new_size - layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Every byte that THIS thread allocates while `f` runs (a conservative bound of the peak; the preflight and the open
/// run on the calling thread).
fn allocated_by<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let start = TOTAL.load(Relaxed);
    ON.with(|c| c.set(true));
    let out = f();
    ON.with(|c| c.set(false));
    (out, TOTAL.load(Relaxed) - start)
}

fn sp(trace: &str, id: &str, at: i64, input: &str, end: bool) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    s.input = input.to_string();
    s.ended_at = end.then_some(at + 1);
    s
}

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

#[test]
fn the_preflight_and_the_open_of_a_kept_column() -> Result<()> {
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-cols-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    // `load_memory_bytes`: no groups of a load, so each commit below is one segment.
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, load_memory_bytes: Some(0), ..Default::default() })?;
    // Segments of every shape: 511, 512 and 513 plain spans (rows at a block border; `ended_at` on half: optional);
    // a chat whose calls send their history (multi-valued runs, recipes, piece ends: more values than documents);
    // plain spans with the chat's spans at the END of the segment (sparse values at high document numbers); a
    // segment with no pieces at all (empty columns).
    for n in [511, 512, 513] {
        st.write((0..n).map(|i| sp(&format!("plain{n}"), &format!("s{i}"), i as i64, &words("p", 5), i % 2 == 0)).collect::<Vec<_>>())?;
        st.commit()?;
    }
    let mut history = String::new();
    let mut chat = Vec::new();
    for i in 0..12 {
        history.push_str(&words(&format!("q{i}"), 300));
        chat.push(sp("chat", &format!("c{i}"), 10_000 + i, &history, true));
    }
    st.write(chat.clone())?;
    st.commit()?;
    let mut late: Vec<Span> = (0..3_000).map(|i| sp("plainlate", &format!("l{i}"), 20_000 + i, "few words", false)).collect();
    late.extend(chat.iter().map(|s| Span { trace_id: "chatlate".into(), started_at: s.started_at + 20_000, ended_at: s.ended_at.map(|e| e + 20_000), ..s.clone() }));
    st.write(late)?;
    st.commit()?;
    st.write(vec![sp("tiny", "t0", 30_000, "short", true)])?;
    st.commit()?;
    // A segment with a LARGE blockwise-linear column: 50,000 spans whose start times jitter (a line in each block of
    // 512 values beats bit-packing): about 100 blocks, so an open in the preflight, or an estimate too small, shows
    // over the constants.
    st.write((0..50_000i64).map(|i| sp(&format!("j{}", i / 100), &format!("s{i}"), 50_000 + i * 1_000 + (i * 7_919) % 997, "few", i % 3 == 0)).collect::<Vec<_>>())?;
    st.commit()?;
    // D302: segments of 1,000 and of 100,000 trace ids (one span each), long and with no shared prefix: both
    // dictionaries have an index (more than one block).
    for n in [1_000u64, 100_000] {
        st.write((0..n).map(|i| {
            let h = (i + 1 + n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            sp(&format!("{h:016x}{:016x}", h.rotate_left(29) ^ 0x5A5A), "s", 60_000_000 + (n + i) as i64, "few", false)
        }).collect::<Vec<_>>())?;
        st.commit()?;
    }
    let looks = testing::preflight(&st)?;
    if std::env::var("T22_PRINT").is_ok() {
        for l in &looks {
            eprintln!("LOOK {:?}", l);
        }
    }
    let (mut codecs, mut cards, mut checked) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new(), 0);
    let segments = looks.iter().map(|l| l.0).max().unwrap_or(0) + 1;
    for seg in 0..segments {
        // The 7 kept columns, and other numeric columns of the schema (optional ones among them).
        for name in ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "started_at", "ended_at", "duration_ms", "input_tokens"] {
            let mut probe = testing::probe(&st, seg, name);
            let (res, pre) = allocated_by(|| probe.look());
            let Ok(bytes) = res else { panic!("segment {seg} {name}: the preflight declined a column of this build") };
            assert!(pre <= testing::LOOK_BYTES, "segment {seg} {name}: the preflight allocated {pre} bytes, over its reservation {} (it must not open the column)", testing::LOOK_BYTES);
            // Three opens of one handle, each counted on this thread only: each must fit its estimate.
            let mut opens = Vec::new();
            for _ in 0..3 {
                let (res, used) = allocated_by(|| probe.open());
                res?;
                opens.push(used);
            }
            let used = *opens.iter().max().expect("three opens");
            if std::env::var("T22_PRINT").is_ok() {
                eprintln!("segment {seg} {name}: preflight {pre}, open {used} (three opens: {opens:?}), estimate {bytes}");
            }
            assert!(used <= bytes, "segment {seg} {name}: the open allocated {used} bytes, over its estimate {bytes}");
            checked += 1;
        }
    }
    // D302: the column of trace ids of each segment: (its terms, what its open allocated, its estimate).
    let mut ids = Vec::new();
    for seg in 0..segments {
        let mut probe = testing::probe_ids(&st, seg);
        let terms = probe.terms()?;
        let (res, pre) = allocated_by(|| probe.look());
        let Ok(bytes) = res else { panic!("segment {seg}: the preflight declined the column of trace ids") };
        assert!(pre <= testing::LOOK_BYTES, "segment {seg} trace_id: the preflight allocated {pre} bytes, over its reservation {}", testing::LOOK_BYTES);
        // Three opens of one handle, each counted on this thread only (a count of the whole process once saw 5,808
        // bytes for an open of 368: a merge thread): each must fit the estimate.
        let mut opens = Vec::new();
        for _ in 0..3 {
            let (res, used) = allocated_by(|| probe.open());
            opens.push((used, res?.1));
        }
        let (used, blocks) = *opens.iter().max().expect("three opens");
        // The walk is charged by the blocks that the index counts and stopped there (D302, the review of `cef2d4c`,
        // M2): the index counts every block the walk finds.
        assert_eq!(probe.index_blocks(), blocks, "segment {seg} trace_id ({terms} ids): the index counts {} blocks, the walk finds {blocks}", probe.index_blocks());
        if std::env::var("T22_PRINT").is_ok() {
            eprintln!("segment {seg} trace_id: {terms} ids, {blocks} blocks ({} by the index): preflight {pre}, open {used} (three opens: {:?}), estimate {bytes}", probe.index_blocks(), opens.iter().map(|x| x.0).collect::<Vec<_>>());
        }
        assert!(used <= bytes, "segment {seg} trace_id ({terms} ids): the open allocated {used} bytes, over its estimate {bytes}");
        ids.push((terms, used, bytes, blocks));
    }
    assert!(ids.iter().any(|x| x.0 == 1) && ids.iter().any(|x| x.0 >= 100_000), "1 to 100,000 trace ids were checked: {ids:?}");
    // The dictionary's share of the open does not grow with its ids (only the estimate of the column of ordinals
    // may): from 1,000 to 100,000 ids, both with an index. (A dictionary of one block has no index, a few bytes less.)
    let indexed: Vec<_> = ids.iter().filter(|x| x.3 > 1).collect();
    let fewest = **indexed.iter().min_by_key(|x| x.0).expect("an indexed dictionary");
    let most = **indexed.iter().max_by_key(|x| x.0).expect("an indexed dictionary");
    assert!(fewest.0 <= 1_000 && most.0 >= 100_000, "{ids:?}");
    assert!(most.1 <= fewest.1 + (most.2 - fewest.2), "the open grows with the ids: {fewest:?} {most:?}");
    for (_, _, look) in &looks {
        let (_, _, codec, card) = look.expect("no kept column of this build is declined");
        codecs.insert(codec);
        cards.insert(card);
    }
    assert!(checked >= 60, "columns checked: {checked}");
    let big = looks.iter().filter_map(|l| l.2).filter(|l| l.2 == 2).map(|l| l.0).max().unwrap_or(0);
    assert!(big >= 10_000, "a blockwise-linear column with many blocks was checked: its estimate {big} bytes");
    assert!(codecs.contains(&0) && codecs.contains(&2), "both codecs of a numeric column (bit-packed and blockwise-linear) were seen: {codecs:?}");
    // Tantivy writes a column for every fast field, also with no value (an optional or multi-valued column then).
    assert!(cards.contains(&0) && cards.contains(&1) && cards.contains(&2), "full, optional and multi-valued kept columns were seen: {cards:?}");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    // The gate 6 integration (finding 1 of the re-check of gate 4): trace ids in TIME ORDER (a counter here; UUIDv7
    // and X-Ray ids are such), 200,000 spans in one segment, the spans of 8 traces mixed. The ordinals rise with the
    // documents, so Tantivy takes the blockwise-linear codec for them, and the open makes a record for each block of
    // 512 ordinals: more than the fixed 9,216 bytes that the direct path reserved for this open before D302
    // (`OLD_FIXED`). The estimate of the preflight, which the kept column (D302) and the whole answer reserve, must
    // cover it. A store of its own: one more commit in the store above makes its small segments merge.
    const OLD_FIXED: usize = 9_216;
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-cols-ordered-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, load_memory_bytes: Some(0), ..Default::default() })?;
    st.write((0..200_000u64).map(|i| sp(&format!("r{:010}", i / 64 * 8 + i % 8), &format!("s{i}"), 70_000_000 + i as i64, "few", false)).collect::<Vec<_>>())?;
    st.commit()?;
    assert_eq!(testing::preflight(&st)?.iter().map(|l| l.0).max(), Some(0), "one segment");
    let mut probe = testing::probe_ids(&st, 0);
    assert_eq!(probe.terms()?, 25_000);
    let (res, pre) = allocated_by(|| probe.look());
    let Ok(bytes) = res else { panic!("the preflight declined the column of trace ids in time order") };
    let mut used = 0;
    for _ in 0..3 {
        let (res, n) = allocated_by(|| probe.open());
        res?;
        used = used.max(n);
    }
    eprintln!("200,000 spans, 25,000 trace ids in time order: the preflight allocated {pre} bytes, the open {used} (the old fixed reservation: {OLD_FIXED}), its estimate {bytes}");
    assert!(pre <= testing::LOOK_BYTES, "the preflight allocated {pre} bytes, over its reservation {}", testing::LOOK_BYTES);
    assert!(used > OLD_FIXED && used <= bytes, "ids in time order: the open of their column allocated {used} bytes (the old fixed reservation: {OLD_FIXED}), its estimate is {bytes}");
    drop(probe);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
