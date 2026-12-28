//! The repairs of the reviews of gates 7 and 8 of the tight pack (ANU-157; review/pack-fixes-78.md). The reviewers'
//! own tests are `pack_review_gate7.rs` and `pack_gate8_review.rs`. Here: what the repairs add to them, and the
//! tests for the planted bugs that no test caught. Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --test pack_fixes78 -- --nocapture`
//!
//! Made-up text only. Counts, no times.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

include!("pack_lists_support/base.rs");

use std::sync::Mutex;

/// The account and the counts are of the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());
fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}
fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}
fn phrase(w: &str) -> Filter {
    Filter { text: Some(Text::Phrase(w.into())), ..Default::default() }
}
fn quiet() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}
/// The counts of the searches of packs that one call added (`testing::PACK_SEARCH_NAMES`).
fn counted<T>(f: impl FnOnce() -> T) -> (T, [u64; 16]) {
    let before = testing::pack_search_counts();
    let got = f();
    let after = testing::pack_search_counts();
    (got, std::array::from_fn(|i| after[i] - before[i]))
}
const ASKED: usize = 1;
const NO_LIVE_ROW: usize = 2;
const FRAMES: usize = 4;
const PLAIN: usize = 5;

/// `packs` runs of `rows` spans, each run in a pack of its own, with the word "common" in every input.
fn packs_of(st: &Store, packs: i64, rows: i64) {
    for k in 0..packs {
        let t = format!("m{k:02}");
        st.write((0..rows).map(|i| { let mut s = Span::new(&t, format!("s{i}"), "tool_call", k * 1000 + i); s.input = format!("common words {k} {i}"); s }).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        testing::publish_packs(st, &[t], None).unwrap();
    }
}

/// Point A, finding 3 of the review of gate 7: the table of a store has ONE entry for a segment, a segment that a
/// merge took away leaves it, and all of it goes when the store closes.
#[test]
fn the_kept_segments_of_a_store_are_one_for_each_segment() {
    let _one = alone();
    let dir = Dir::new("fix78-kept");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    packs_of(&st, 30, 4);
    let was = testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
    assert_eq!(st.count(&word("common")).unwrap(), 120);
    let mut most = (0, 0);
    for r in 0..200i64 {
        // One packed span is replaced: a commit, and a new delete number of its segment.
        let mut s = Span::new(format!("m{:02}", r % 30), format!("s{}", r % 4), "tool_call", (r % 30) * 1000 + r % 4);
        s.input = format!("common words again {r}");
        st.upsert(vec![s]).unwrap();
        st.commit().unwrap();
        assert_eq!(st.count(&word("common")).unwrap(), 120);
        let (kept, segments) = testing::pack_kept_segments(&st);
        assert!(kept <= 2 * segments + 9, "commit {r}: {kept} segments are kept, and the commit has {segments}");
        most = most.max((kept, segments));
    }
    let held = testing::pack_memory().held;
    drop(st);
    let after = testing::pack_memory().held;
    testing::set_pack_memory(was.0, was.1);
    println!("fixes 78: 200 commits that replace a packed span: at most {} segments kept (the commit then had {}); {held} bytes held with the store open, {after} after its close", most.0, most.1);
    assert_eq!(after, 0, "bytes of the account are held with no store open");
}

/// Planted bug 1 of the review of gate 7 (the key of the kept packs has no delete number): after a delete the
/// packs of a segment are read again. A pack that lost its last live row is not asked, in the same segment.
#[test]
fn a_pack_that_lost_its_last_row_is_not_asked_after_the_delete() {
    let _one = alone();
    let dir = Dir::new("fix78-delete-number");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    packs_of(&st, 12, 8);
    // A dead document in each segment, so that a purge writes all of them again as one.
    for k in 0..12i64 {
        let mut s = Span::new(format!("m{k:02}"), "s3", "tool_call", k * 1000 + 3);
        s.input = "common words of a new text".into();
        st.upsert(vec![s]).unwrap();
    }
    st.commit().unwrap();
    st.purge_deleted().unwrap();
    let segments = |st: &Store| testing::pack_kept_segments(st).1;
    let (n, c) = counted(|| st.count(&word("common")).unwrap());
    assert_eq!((n, c[ASKED], c[NO_LIVE_ROW]), (96, 12, 0));
    let before = segments(&st);
    // Eight rows of one pack: far less than a third of the segment, so no merge takes the segment away.
    st.delete_trace("m04").unwrap();
    st.commit().unwrap();
    let (n, c) = counted(|| st.count(&word("common")).unwrap());
    println!("fixes 78: after the delete of one run of 12: {n} rows, {} packs asked, {} not asked (no live row); segments {before} then {}", c[ASKED], c[NO_LIVE_ROW], segments(&st));
    assert_eq!((n, c[ASKED], c[NO_LIVE_ROW]), (88, 11, 1), "the pack of the deleted run was asked");
}

/// Every line of an export, sorted.
fn sorted_lines(e: Export) -> Vec<String> {
    let mut out: Vec<String> = e.flat_map(|chunk| chunk.unwrap().lines().map(String::from).collect::<Vec<_>>()).collect();
    out.sort();
    out
}

/// Point B, finding 2 of the review of gate 7 (D-pack-fix78-1): the answer of a call that took the lane is turned
/// into the document sets of the index before the lane is free. So 1,500 exports that stay open force no
/// reservation, hold no byte of the floor between two calls, and each still gives every row.
#[test]
fn open_exports_hold_no_byte_of_the_floor() {
    let _one = alone();
    let dir = Dir::new("fix78-floor");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    // Packs with many rows: an answer has a size.
    for k in 0..6i64 {
        let mut traces = vec![];
        for r in 0..100i64 {
            let t = format!("p{k}r{r:03}");
            st.write((0..100).map(|i| { let mut s = Span::new(&t, format!("s{i:02}"), "tool_call", (k * 100 + r) * 1000 + i); s.input = if i % 3 == 0 { "common".into() } else { "other".into() }; s }).collect::<Vec<_>>()).unwrap();
            traces.push(t);
        }
        st.commit().unwrap();
        testing::publish_packs(&st, &traces, None).unwrap();
    }
    let was = testing::set_pack_memory(7 << 20, 6 << 20);
    let turned = testing::pack_later_counts()[0];
    let x: ExportQuery = serde_json::from_value(json!({"filter": {"text": {"words": "common"}}})).unwrap();
    let mut open = vec![];
    let mut floor_between = 0;
    for _ in 0..1500 {
        let mut e = st.export(&x).unwrap();
        if !open.is_empty() {
            e.next().unwrap().unwrap();
        }
        open.push(e);
        floor_between = floor_between.max(testing::pack_memory().floor_held);
    }
    let state = testing::pack_memory();
    let turned = testing::pack_later_counts()[0] - turned;
    // An answer of the wide part (the first export) and one that was made in the lane (the last): the same rows.
    let last = sorted_lines(st.export(&x).unwrap());
    let first = sorted_lines(open.swap_remove(0));
    let n = last.len();
    drop(open);
    drop(st);
    let after = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    println!("fixes 78: 1,500 exports open: {state:?}; {turned} answers were turned into document sets; the most bytes of the floor between two calls {floor_between}; an export has {n} lines; held after all are closed {}", after.held);
    assert_eq!(state.counts[5], 0, "forced reservations: {state:?}");
    assert!(state.high <= state.limit, "the account held {} of {}", state.high, state.limit);
    assert_eq!(floor_between, 0, "bytes of the floor are held with no call at work");
    assert!(turned > 1000, "the wide part had room for {} of 1,500 answers: the test must fill it", 1500 - turned);
    assert_eq!((n, first == last), (6 * 100 * 34, true));
    assert_eq!(after.held, 0);
}
