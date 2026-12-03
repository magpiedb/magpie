//! T22 (gate 4b, D196; docs/DESIGN-PIECES.md "Gate 4b, the next step", version 2): the preflight of a numeric
//! column allocates almost nothing (it reads bytes of the file, it never opens the column), and what the open of the
//! column allocates is at most the estimate of the preflight, for each cardinality and codec. The allocator counts
//! every byte of the process, so this file has one test only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

struct Counting;
static TOTAL: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            TOTAL.fetch_add(layout.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() && new_size > layout.size() {
            TOTAL.fetch_add(new_size - layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Every byte allocated while `f` runs (a conservative bound of the peak).
fn allocated_by<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let start = TOTAL.load(Relaxed);
    let out = f();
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
    let d = std::env::temp_dir().join(format!("magpie-alloc-cols-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() })?;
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
            let (res, used) = allocated_by(|| probe.open());
            res?;
            if std::env::var("T22_PRINT").is_ok() {
                eprintln!("segment {seg} {name}: preflight {pre}, open {used}, estimate {bytes}");
            }
            assert!(used <= bytes, "segment {seg} {name}: the open allocated {used} bytes, over its estimate {bytes}");
            checked += 1;
        }
    }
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
    Ok(())
}
