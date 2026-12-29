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

// ---- Point C: findings 4 to 7 of the review of gate 7 ----

const LONG: &str = "one two three four five six seven eight nine ten";

/// `packs` packs of `runs` runs of `rows` spans. Every input has the phrase `LONG`, which the lists cannot answer:
/// a search of it opens frames. The frames are small, and the times rise with the packs, the runs and the rows.
fn long_packs(st: &Store, packs: i64, runs: i64, rows: i64, filler: usize) {
    for k in 0..packs {
        let mut traces = vec![];
        for r in 0..runs {
            let t = format!("p{k:02}r{r:03}");
            st.write((0..rows).map(|i| { let mut s = Span::new(&t, format!("s{i:03}"), "tool_call", ((k * runs + r) * rows + i) * 10); s.input = format!("{LONG} {} end{k}x{r}x{i}", "padding ".repeat(filler)); s }).collect::<Vec<_>>()).unwrap();
            traces.push(t);
        }
        st.commit().unwrap();
        testing::publish_packs(st, &traces, Some(small_shape())).unwrap();
    }
}

/// Finding 4: the work limit is of one CALL. The conditions of a trace filter share it in the order in which they
/// began: with room for two of three the call is refused, and it read no more than the limit. The words are the
/// same in every setting of threads and order, and name the bytes of the conditions up to the one that was over.
#[test]
fn the_conditions_of_one_call_share_the_work_limit() {
    let _one = alone();
    let dir = Dir::new("fix78-limit");
    let make = |name: &str, scan: u64| {
        let st = Store::open(dir.0.join(name), Options { pack_scan_bytes: scan, ..quiet() }).unwrap();
        long_packs(&st, 6, 1, 4, 80);
        st
    };
    let (need, c) = {
        let free = make("free", u64::MAX);
        let (n, c) = counted(|| free.count(&phrase(LONG)).unwrap());
        assert_eq!(n, 24);
        (c[PLAIN], c)
    };
    assert!(need > 0 && c[FRAMES] > 0);
    let conds = |n: i64| -> TraceQuery { serde_json::from_value(json!({"anySpan": (0..n).map(|i| json!({"text": {"phrase": LONG}, "from": -i})).collect::<Vec<_>>()})).unwrap() };
    let mut words = BTreeSet::new();
    for (name, scan, n, fine) in [("three", 3 * need, 3, true), ("two-of-three", 3 * need - 1, 3, false), ("one-of-five", need, 5, false), ("one", need, 1, true)] {
        let st = make(name, scan);
        for (threads, order) in [(1, 0), (4, 0), (3, 11), (8, 12)] {
            let was = testing::pack_search_order(threads, order);
            let (got, c) = counted(|| st.find_traces(&conds(n)));
            testing::pack_search_order(was.0, was.1);
            assert!(c[PLAIN] <= scan, "{name}: one call read {} plain bytes with a limit of {scan}", c[PLAIN]);
            match (fine, got) {
                (true, Ok(list)) => assert_eq!((list.count, c[PLAIN]), (6, n as u64 * need), "{name}"),
                (false, Err(e)) => {
                    assert!(matches!(e, Error::InvalidQuery(_)), "{name}: {e}");
                    // The conditions that had room read their frames, the others none.
                    assert_eq!(c[PLAIN], scan / need * need, "{name}");
                    words.insert((name, e.to_string()));
                }
                (_, got) => panic!("{name}, {threads} threads, order {order}: {:?}", got.map(|l| l.count).map_err(|e| e.to_string())),
            }
        }
    }
    println!("fixes 78: one condition needs {need} plain bytes; the refusals: {words:?}");
    assert_eq!(words.len(), 2, "the words of a refusal changed with the threads or the order");
    for (name, e) in &words {
        let sum = if *name == "one-of-five" { 2 * need } else { 3 * need };
        assert!(e.contains(&format!("must read {sum} bytes of packed text")), "{name}: {e}");
    }
}

/// Runs `f` on a thread of its own and waits for it at most a minute: a call that never ends fails the test.
fn in_a_minute<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || drop(tx.send(f())));
    rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_else(|_| panic!("{what}: no answer in a minute"))
}

/// Planted bug 6 of the review of gate 7: a panic of the search of the packs is an error of the call. Nobody waits
/// for ever, no byte of the account stays held, and the next call has its answer.
#[test]
fn a_panic_of_the_search_of_the_packs_is_an_error_of_the_call() {
    let _one = alone();
    let dir = Dir::new("fix78-panic");
    let st = std::sync::Arc::new(Store::open(dir.0.join("s"), quiet()).unwrap());
    long_packs(&st, 3, 1, 4, 20);
    assert_eq!(st.count(&phrase(LONG)).unwrap(), 12);
    let held = testing::pack_memory().held;
    // The switch goes back also when this test fails: the other tests of the file must not meet it.
    struct Unplant;
    impl Drop for Unplant {
        fn drop(&mut self) {
            testing::pack_ask_plant(0);
        }
    }
    let unplant = Unplant;
    testing::pack_ask_plant(1);
    let tq: TraceQuery = serde_json::from_value(json!({"anySpan": [{"text": {"phrase": LONG}}, {"text": {"words": "padding"}}]})).unwrap();
    let got = [
        in_a_minute("a count", { let st = st.clone(); move || st.count(&phrase(LONG)).map(drop).map_err(|e| e.to_string()) }),
        in_a_minute("a list of spans", { let st = st.clone(); move || st.search_query(&SearchQuery { filter: phrase(LONG), limit: 5, ..Default::default() }).map(drop).map_err(|e| e.to_string()) }),
        in_a_minute("a list of traces", { let st = st.clone(); move || st.find_traces(&tq).map(drop).map_err(|e| e.to_string()) }),
    ];
    drop(unplant);
    println!("fixes 78: a panic in the search of the packs: {got:?}");
    for g in &got {
        assert!(g.as_ref().is_err_and(|e| e.contains("the search of the packs stopped (a panic)")), "{g:?}");
    }
    assert_eq!(testing::pack_memory().held, held, "bytes are held after the calls that failed");
    assert_eq!(st.count(&phrase(LONG)).unwrap(), 12);
}

/// Planted bug 3 of the review of gate 7: of several packs that fail, the error of the call is the one of the FIRST
/// pack in the order of the commit, in every order in which the packs are asked.
#[test]
fn the_error_of_a_call_is_the_one_of_the_first_damaged_pack() {
    let _one = alone();
    let dir = Dir::new("fix78-first-error");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    long_packs(&st, 6, 1, 4, 60);
    assert_eq!(st.count(&phrase(LONG)).unwrap(), 24);
    let named = testing::packs(&st);
    st.close().unwrap();
    // One bad byte in a frame of the third and of the fifth pack.
    let folder = testing::live(&dir.0.join("s")).join("packs");
    for n in [&named[2], &named[4]] {
        let mut b = std::fs::read(folder.join(&n.2)).unwrap();
        b[200] ^= 0x55;
        std::fs::write(folder.join(&n.2), b).unwrap();
    }
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    let mut seen = 0;
    for (threads, order) in [(1, 0), (4, 0), (1, 5), (4, 6), (8, 7), (2, 8), (3, 9)] {
        let was = testing::pack_search_order(threads, order);
        let errors = [
            st.count(&phrase(LONG)).unwrap_err().to_string(),
            st.search_query(&SearchQuery { filter: phrase(LONG), limit: 24, sort: Sort::Newest, ..Default::default() }).unwrap_err().to_string(),
            st.search_query(&SearchQuery { filter: phrase(LONG), limit: 24, sort: Sort::Oldest, ..Default::default() }).unwrap_err().to_string(),
        ];
        testing::pack_search_order(was.0, was.1);
        for e in errors {
            assert!(e.contains(&named[2].2) && !e.contains(&named[4].2), "{threads} threads, order {order}: {e}; the first damaged pack is {}", named[2].2);
            seen += 1;
        }
    }
    println!("fixes 78: {seen} failed calls named the first damaged pack, {}", named[2].2);
}

/// Planted bug 10 of the review of gate 7: a page of more than 8,192 rows (`PACK_TOP_MOST`) of a list that has
/// more rows than that, in more packs than one group. Every row of the page comes from a frame, in the order of
/// time, and the next page goes on.
#[test]
fn a_page_of_more_than_8192_rows_has_every_row() {
    let _one = alone();
    let dir = Dir::new("fix78-large-page");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    // Six packs of 2,100 rows in the order of time. The first group of a list is four packs: 8,400 rows, more than
    // 8,192. A list that kept only the best 8,192 would not ask the fifth pack, and a page of 9,000 needs it.
    long_packs(&st, 6, 21, 100, 2);
    let all: Vec<String> = (0..6).flat_map(|k| (0..21).flat_map(move |r| (0..100).map(move |i| format!("p{k:02}r{r:03}/s{i:03}")))).collect();
    assert!(4 * 2100 > testing::PACK_TOP_MOST && testing::PACK_FIRST_GROUP == 4 && all.len() > 9000 + 2100);
    for (sort, limit) in [(Sort::Newest, 9000), (Sort::Oldest, 9000), (Sort::Newest, testing::PACK_TOP_MOST + 1), (Sort::Newest, testing::PACK_TOP_MOST)] {
        let (mut got, mut cursor, mut pages) = (Vec::new(), None, 0);
        loop {
            let (page, c) = counted(|| st.search_query(&SearchQuery { filter: phrase(LONG), sort, limit, cursor: cursor.take(), ..Default::default() }).unwrap());
            assert!(c[FRAMES] > 0, "the rows of this list must come from frames");
            got.extend(page.spans.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)));
            pages += 1;
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        let want: Vec<String> = if sort == Sort::Newest { all.iter().rev().cloned().collect() } else { all.clone() };
        assert_eq!((got.len(), pages), (all.len(), 2), "{sort:?}, pages of {limit}");
        assert!(got == want, "{sort:?}, pages of {limit}: the rows or their order are wrong; the first difference is at row {:?}", got.iter().zip(&want).position(|(a, b)| a != b));
    }
}

/// Planted bug 12 of the review of gate 7: the working sets of a question are reserved before a pack is asked.
/// One pack, one thread: a question with 40 words under an `or` holds 42 sets of rows more than one word does.
#[test]
fn the_working_sets_of_a_question_are_reserved() {
    let _one = alone();
    let dir = Dir::new("fix78-working-sets");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    let mut traces = vec![];
    for r in 0..200i64 {
        let t = format!("r{r:03}");
        st.write((0..100).map(|i| { let mut s = Span::new(&t, format!("s{i:02}"), "tool_call", r * 1000 + i); s.input = format!("common w{}", i % 40); s }).collect::<Vec<_>>()).unwrap();
        traces.push(t);
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &traces, None).unwrap();
    assert_eq!(testing::packs(&st).len(), 1);
    let rows = 20_000usize;
    let set = rows.div_ceil(64) * 8 + 32;
    let many: Filter = serde_json::from_value(json!({"or": (0..40).map(|i| json!({"text": {"words": format!("w{i}")}})).collect::<Vec<_>>()})).unwrap();
    let was_order = testing::pack_search_order(1, 0);
    let high = |fl: &Filter, want: u64| {
        let was = testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
        assert_eq!(st.count(fl).unwrap(), want);
        let high = testing::pack_memory().high;
        testing::set_pack_memory(was.0, was.1);
        high
    };
    let (one, forty) = (high(&word("w3"), 600), high(&many, 20_000));
    testing::pack_search_order(was_order.0, was_order.1);
    println!("fixes 78: a pack of {rows} rows, a set of {set} bytes: the account held at most {one} bytes for one word and {forty} for 40 words under an `or`");
    // 24 + 3 for each `and`, `or` and `not` + one for each leaf + 2 (`Question::working_sets`): 27 and 69.
    assert!(forty >= one + 42 * set, "the 42 working sets more ({} bytes) were not reserved: {one} and {forty}", 42 * set);
}

/// Finding 5: the live part refuses a call (a `contains` with too many words) while the thread that asks the packs
/// is at work. The thread stops, and the call waits for it: at the return nothing of the call runs (no count and no
/// byte of the account changes later), and it opened fewer frames than the whole search does.
#[test]
fn a_refused_call_stops_the_search_of_the_packs() {
    let _one = alone();
    const TAIL: &str = "zzb one two three four five six seven eight nine ten";
    let dir = Dir::new("fix78-stop");
    let st = Store::open(dir.0.join("s"), quiet()).unwrap();
    // The live segment has the most documents, so it is asked first.
    st.write((0..6000).map(|i| Span::new("many", format!("m{i}"), "tool_call", i)).collect::<Vec<_>>()).unwrap();
    // Live rows with more different words than the word limit: the live part refuses.
    for k in 0..5i64 {
        let mut s = Span::new("live", format!("l{k}"), "tool_call", k);
        s.input = (0..4000).map(|i| format!("y{}za {TAIL} ", k * 4000 + i)).collect();
        st.write(vec![s]).unwrap();
    }
    st.commit().unwrap();
    let mut traces = vec![];
    for t in 0..400i64 {
        st.write((0..4).map(|i| { let mut s = Span::new(format!("t{t}"), format!("s{i}"), "tool_call", t * 1000 + i); s.input = format!("{} p{}za {TAIL}", format!("filler{t}x{i} ").repeat(2000), t * 4 + i); s }).collect::<Vec<_>>()).unwrap();
        traces.push(format!("t{t}"));
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &traces, Some(small_shape())).unwrap();
    let fl = Filter { text: Some(Text::Contains(format!("za {TAIL}"))), ..Default::default() };
    let was = testing::pack_search_order(1, 0);
    let stopped = testing::pack_later_counts()[1];
    let (got, refused) = counted(|| st.count(&fl));
    let at_return = (testing::pack_search_counts(), testing::pack_memory());
    let stopped = testing::pack_later_counts()[1] - stopped;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let later = (testing::pack_search_counts(), testing::pack_memory());
    // The whole search, for the count of its frames: with the long live rows gone from the segments nothing refuses.
    st.delete_trace("live").unwrap();
    st.purge_deleted().unwrap();
    let (n, whole) = counted(|| st.count(&fl).unwrap());
    testing::pack_search_order(was.0, was.1);
    println!("fixes 78: the refused call opened {} frames and stopped {stopped} search; the whole search opens {} for {n} rows", refused[FRAMES], whole[FRAMES]);
    assert!(got.is_err_and(|e| e.to_string().contains("different words in one segment")));
    assert_eq!(at_return, later, "the search of the packs went on after the call");
    assert_eq!((stopped, n), (1, 1600));
    assert!(refused[FRAMES] < whole[FRAMES] / 2, "the search was told to stop and opened {} of {} frames", refused[FRAMES], whole[FRAMES]);
}
