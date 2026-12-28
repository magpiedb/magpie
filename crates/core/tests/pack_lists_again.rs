//! The joint of gate 7 (lists, the work limit, the memory of packs) and gate 8 (packs made again) of the tight pack
//! (ANU-157; review/pack-int3.md; docs/agent-pack-lists.md, docs/agent-pack-purge.md). Neither gate had the code of
//! the other. Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_lists_again -- --nocapture`
//!
//! THE RULE, as in `pack_lists.rs`: a control store gets the same writes and never a pack. A pack that is made again
//! changes no answer, so every page before, during and after is the page of the control.
//!
//! Made-up text only.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

include!("pack_lists_support/base.rs");
include!("pack_lists_support/lists.rs");

use magpiedb::testing::PackWhich;

/// Every pack with a dead row is made again. The packs that were, and those that left.
fn again(p: &Pair) -> (usize, usize) {
    let done = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap();
    assert!(done.skipped.is_empty(), "{done:?}");
    (done.again.len(), done.let_go.len())
}

/// The questions of this file: a word (the lists answer), a phrase whose rows need their text, a part of words, a
/// `not`, a word with a time range that cuts packs and frames.
fn questions() -> Vec<Value> {
    vec![
        json!({"text": {"words": "common"}}),
        json!({"text": {"phrase": LONG}}),
        json!({"text": {"contains": "eedle of pa"}}),
        json!({"text": {"words": "common"}, "not": {"text": {"phrase": format!("{LONG} 1")}}}),
        json!({"text": {"phrase": LONG}, "from": 40_100, "to": 170_150}),
    ]
}

/// Everything that a question can be asked for: its count, and the lists of `pack_lists.rs`, page by page.
fn answers(st: &Store, f: &Value) -> Vec<(String, String)> {
    let mut out = vec![("the count".to_string(), said(st.count(&filter(f))))];
    out.extend(lists(st, f));
    out
}

/// In both stores: one run of some packs goes, and one span of others is replaced. `round` says which.
fn make_dead(p: &mut Pair, packs: usize, round: usize) {
    for k in (0..packs).filter(|k| k % 3 == round % 3) {
        for st in p.both() {
            st.delete_trace(&format!("t{k:03}-{round}")).unwrap();
        }
        let trace = format!("t{k:03}-3");
        let mut s = p.control().get_span(&trace, &format!("{trace}-s{}", round % 3)).unwrap().unwrap();
        s.input = format!("common words of a replaced span, round {round}");
        p.write(vec![s], true);
    }
    p.commit();
}

/// PACKS ARE MADE AGAIN WHILE LISTS AND COUNTS RUN. Three readers (one on a read-only store that follows) walk every
/// page of every question while the packs with a dead row get a new generation, by a round and by a purge. Each page
/// is the page of the control. Once with the start values of the account, and once with room in the lane only: there
/// a reader of the old file and one of the new file cannot be in memory together.
#[test]
fn packs_made_again_next_to_lists_and_counts() {
    let _one = alone();
    let packs = 9;
    let mut p = timeline("again-lists", packs, 4, None);
    let follows = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
    let (mut asked, mut across, mut made) = (0, 0, 0);
    for round in 0..3 {
        let was = (round == 1).then(|| testing::set_pack_memory((3 << 20) + (64 << 10), 3 << 20));
        make_dead(&mut p, packs, round);
        follows.refresh().unwrap();
        let want: Vec<(Value, Vec<(String, String)>)> = questions().into_iter().map(|f| (f.clone(), answers(p.control(), &f))).collect();
        assert!(want.iter().all(|w| w.1[0].1 != "0"), "a question with no row: {:?}", want.iter().map(|w| &w.1[0]).collect::<Vec<_>>());
        let (stop, n, over) = (std::sync::atomic::AtomicBool::new(false), AtomicU64::new(0), AtomicU64::new(0));
        let generations = |st: &Store| testing::packs(st).into_iter().map(|x| x.1).sum::<u32>();
        std::thread::scope(|s| {
            // The readers stop also when this thread or one of them fails.
            struct Stop<'a>(&'a std::sync::atomic::AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Relaxed);
                }
            }
            let _stop = Stop(&stop);
            for r in 0..3usize {
                let (st, stop, n, over, want) = (if r == 2 { &follows } else { p.packed() }, &stop, &n, &over, &want);
                s.spawn(move || {
                    let _stop = Stop(stop);
                    let mut k = r;
                    while !stop.load(Relaxed) {
                        if r == 2 {
                            st.refresh().unwrap();
                        }
                        let (f, want) = &want[k % want.len()];
                        let before = generations(st);
                        same_lists(&format!("round {round}, reader {r}"), f, &answers(st, f), want);
                        over.fetch_add(u64::from(generations(st) != before), Relaxed);
                        n.fetch_add(1, Relaxed);
                        k += 1;
                    }
                });
            }
            // Some answers before the packs are made again, and some after it.
            let wait = |more: u64| {
                let (from, began) = (n.load(Relaxed), std::time::Instant::now());
                while n.load(Relaxed) < from + more && !stop.load(Relaxed) && began.elapsed() < std::time::Duration::from_secs(120) {
                    std::thread::yield_now();
                }
            };
            wait(3);
            made += match round {
                2 => p.packed().purge_deleted().unwrap().packs_made_again as usize,
                _ => again(&p).0,
            };
            wait(6);
        });
        if let Some(was) = was {
            let state = testing::pack_memory();
            testing::set_pack_memory(was.0, was.1);
            assert!(state.high <= state.limit && state.counts[5] == 0, "{state:?}");
            assert!(state.counts[3] > 0, "the lane was never taken: {state:?}");
        }
        asked += n.load(Relaxed);
        across += over.load(Relaxed);
        assert_eq!(testing::pack_status(p.packed()).unwrap().rows_dead, 0);
    }
    println!("pack_lists_again: {asked} times every page of a question next to {made} packs made again; {across} of them began on the packs of before and ended on the new ones");
    assert!(asked >= 27 && made == 9, "{asked} questions, {made} packs made again");
    assert!(across > 0, "no question ran over a commit of packs made again");
}

/// THE READER OF AN OLD FILE LEAVES THE ACCOUNT WITH THE LAST SNAPSHOT THAT NAMES THE FILE. An export holds the
/// snapshot of before. The pack is made again: its old reader is still paid for. The export ends: its bytes are
/// given back, though nobody asked for room. The new file has a reader of its own from the first question on.
#[test]
fn the_account_has_no_reader_of_an_old_file() {
    let _one = alone();
    // What a reader holds next to `Pack::memory` (`READER_MORE` of packs.rs).
    const MORE: usize = 4 << 10;
    let p = timeline("again-account", 1, 4, None);
    for st in p.both() {
        st.delete_trace("t000-1").unwrap();
    }
    p.commit();
    let was = testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
    assert_eq!(testing::pack_memory().held, 0);
    let whole = lines(p.control().export(&ExportQuery::default()));
    let old = p.packed().export(&ExportQuery::default()).unwrap();
    let (f, all) = (word("common"), p.control().count(&word("common")).unwrap());
    assert_eq!(p.packed().count(&f).unwrap(), all);
    let (open, reader, _) = testing::pack_loaded(p.packed()).unwrap();
    assert_eq!(open, 1);
    let with_old = testing::pack_memory().held;
    assert!(with_old >= reader + MORE);

    assert_eq!(again(&p), (1, 0));
    assert_eq!(testing::pack_loaded(p.packed()).unwrap().0, 0, "the new file has a reader before anybody asked for it");
    assert_eq!(testing::pack_memory().held, with_old, "the old snapshot lives: its reader is paid for");
    assert_eq!(lines(Ok(old)), whole, "the export of the old snapshot");
    // (What is left is the list of the packs of a segment, kept for the next call: no document changed.)
    assert_eq!(testing::pack_memory().held, with_old - reader - MORE, "the reader of the old file is still paid for");

    assert_eq!(p.packed().count(&f).unwrap(), all);
    let (open, new_reader, _) = testing::pack_loaded(p.packed()).unwrap();
    assert_eq!((open, testing::pack_memory().held), (1, with_old - reader + new_reader));
    testing::set_pack_memory(was.0, was.1);
    assert_eq!(testing::pack_memory().held, 0);
}

/// THE WORK LIMIT AND THE ACCOUNT WITH EMPTIED ROWS. Packs that were made again hold empty rows in their frames. A
/// question never looks at one. The bytes that a count needs are those of the new frames: the count runs with a
/// limit of exactly so many, and is refused with one byte less, the same with 1 to 8 threads, in every order, and
/// with room for one pack. The account is never over its limit.
#[test]
fn the_work_limit_and_the_account_with_emptied_rows() {
    let _one = alone();
    let packs = 8;
    let mut p = timeline("again-limit", packs, 5, None);
    let fl = phrase(LONG);
    // The plain bytes that a count opens, and the rows whose text it looks at.
    let cost = |p: &Pair| {
        let before = testing::pack_search_counts();
        assert_eq!(p.packed().count(&fl).unwrap(), p.control().count(&fl).unwrap());
        let after = testing::pack_search_counts();
        (after[5] - before[5], after[7] - before[7])
    };
    let first = cost(&p);
    // Two whole runs of every pack go, and one span in the middle of two other runs is replaced: some frames keep no
    // live row, and some keep an empty row between two live ones.
    for k in 0..packs {
        for r in [1, 3] {
            for st in p.both() {
                st.delete_trace(&format!("t{k:03}-{r}")).unwrap();
            }
        }
        for r in [0, 2] {
            let trace = format!("t{k:03}-{r}");
            let mut s = p.control().get_span(&trace, &format!("{trace}-s1")).unwrap().unwrap();
            (s.input, s.output) = ("common words of a replaced span".into(), String::new());
            p.write(vec![s], true);
        }
    }
    p.commit();
    let dead = cost(&p);
    assert_eq!(again(&p), (packs, 0));
    let status = testing::pack_status(p.packed()).unwrap();
    assert_eq!((status.rows_dead, status.rows_emptied), (0, 8 * packs as u64));
    let need = cost(&p);
    println!("pack_lists_again: (plain bytes, rows looked at) of a count: {first:?}; with dead rows {dead:?}; with emptied rows {need:?}");
    assert_eq!((need.1, dead.1), (7 * packs as u64, 7 * packs as u64), "a dead or an empty row was looked at");
    assert!(need.0 < dead.0 && need.0 > 0, "the new frames are not smaller");

    for (scan, runs) in [(need.0, true), (need.0 - 1, false)] {
        p.opts.pack_scan_bytes = scan;
        p.reopen();
        let mut seen: Vec<String> = Vec::new();
        for (threads, order, narrow) in [(1, 0, false), (4, 99, false), (8, 12345, false), (3, 5, true), (1, 0, true)] {
            testing::pack_search_order(threads, order);
            let was = narrow.then(|| testing::set_pack_memory(5 << 20, 4 << 20));
            let count = said(p.packed().count(&fl));
            if runs {
                assert_eq!(count, said(p.control().count(&fl)));
            } else {
                assert!(count.contains(&format!("must read {} bytes", need.0)) && count.contains(&format!("the limit of {scan} bytes")), "{count}");
            }
            // A question that needs no frame, and small pages: never refused, and those of the control.
            for sort in [Sort::Newest, Sort::Oldest] {
                assert_eq!(span_pages(p.packed(), &fl, sort, 2, None).0, span_pages(p.control(), &fl, sort, 2, None).0);
                assert_eq!(span_pages(p.packed(), &word("common"), sort, 7, None).0, span_pages(p.control(), &word("common"), sort, 7, None).0);
            }
            if let Some(was) = was {
                let state = testing::pack_memory();
                testing::set_pack_memory(was.0, was.1);
                assert!(state.high <= state.limit && state.counts[5] == 0 && state.counts[3] > 0, "{state:?}");
            }
            seen.push(count);
        }
        assert!(seen.iter().all(|s| *s == seen[0]), "an answer that depends on the threads, the order or the memory: {seen:?}");
    }
    testing::pack_search_order(0, 0);
}

/// D-pack-int3-1: the work that makes a pack again never holds the lane. It writes and checks a whole pack, and every
/// search with no room waits for the lane. Here the account has room in the lane only.
#[test]
fn a_pack_made_again_and_a_status_do_not_take_the_lane() {
    let _one = alone();
    let p = timeline("again-lane", 3, 3, None);
    for st in p.both() {
        st.delete_trace("t001-1").unwrap();
    }
    p.commit();
    let was = testing::set_pack_memory((1 << 20) + 1, 1 << 20);
    // The status reads the footers: it opens no pack.
    let status = testing::pack_status(p.packed()).unwrap();
    assert_eq!((status.packs, status.rows, status.rows_dead), (3, 27, 3));
    assert_eq!(testing::pack_memory().counts, [0; 8], "a status took memory of the searches");
    assert_eq!(again(&p), (1, 0));
    let state = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    assert_eq!((state.counts[3], state.counts[4], state.counts[5]), (0, 0, 0), "a pack was made again in the lane: {state:?}");
    assert_eq!(p.packed().count(&word("common")).unwrap(), p.control().count(&word("common")).unwrap());
}
