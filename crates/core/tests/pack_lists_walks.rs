//! The review of gate 7 of the tight pack (ANU-157; review/pack-gate7.md). Run it:
//!
//! `cargo test --release -p magpiedb --test pack_lists_walks -- --nocapture`
//!
//! `walks_*` is the attack on the pages: random stores and random questions, every page against a control. The tests
//! named `finding_*` show one finding each: they say what must hold, and FAIL on the code that was reviewed.
//! More seeds: `REVIEW7_SEEDS=0..400`. Made-up text only.
#![allow(dead_code)]

mod gate6_support;
include!("pack_lists_support/base.rs");

use gate6_support::{mark, seen, Recorder};
#[global_allocator]
static A: Recorder = Recorder;
const PACKS: usize = magpiedb::piece_memory::Phase::Packs as usize;

use std::sync::Mutex;
use std::time::{Duration, Instant};

static ONE: Mutex<()> = Mutex::new(());
fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}
fn my_seeds() -> std::ops::Range<u64> {
    let v = std::env::var("REVIEW7_SEEDS").unwrap_or_else(|_| "0..12".into());
    let (a, b) = v.split_once("..").unwrap();
    a.parse().unwrap()..b.parse().unwrap()
}
fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}
fn phrase(w: &str) -> Filter {
    Filter { text: Some(Text::Phrase(w.into())), ..Default::default() }
}

/// Every page of a list of spans, with its rows one by one, and no row twice.
fn walk(st: &Store, fl: &Filter, sort: Sort, limit: usize, previews: Option<usize>, pages: &mut u64) -> Vec<String> {
    let (mut cursor, mut out) = (None, Vec::new());
    loop {
        *pages += 1;
        match st.search_query(&SearchQuery { filter: fl.clone(), sort, limit, cursor: cursor.take(), preview_chars: previews }) {
            Ok(l) => {
                out.push(l.spans.iter().map(|s| format!("{}/{}@{}~{:?}~{:?}", s.trace_id, s.span_id, s.started_at, s.input_preview, s.output_preview)).collect::<Vec<_>>().join(" "));
                match l.next_cursor {
                    Some(c) => cursor = Some(c),
                    None => return out,
                }
            }
            Err(e) => {
                out.push(format!("ERROR {e}"));
                return out;
            }
        }
        assert!(out.len() < 20_000, "a list that never ends");
    }
}

/// Spans with few different starts: `at` is one of `times`. Some spans have the ids of others, written twice.
fn tied(rng: &mut Rng, trace: &str, times: &[i64]) -> Vec<Span> {
    let mut spans = run(rng, trace, 0, 0);
    let one = rng.one_in(3).then(|| *rng.pick(times));
    for (i, s) in spans.iter_mut().enumerate() {
        s.started_at = one.unwrap_or_else(|| *rng.pick(times));
        s.ended_at = Some(s.started_at + 7);
        // The ids fall or rise with the trace, so the order by id is not the order of the writes.
        s.span_id = format!("s{:03}-{trace}", (rng.below(40) * 20 + i) % 800);
    }
    spans
}

/// Live, packed, dead, replaced, moved in time, copied and deleted rows, mixed at random.
fn mixed_world(seed: u64) -> (Pair, Rng) {
    let mut rng = Rng(0xA77A_0000 + seed);
    let mut p = Pair::new(&format!("rev7-{seed}"), seed % 2 == 0);
    let times: Vec<i64> = match rng.below(4) {
        0 => vec![5_000],
        1 => vec![-3, 0, 4],
        2 => (0..6).map(|i| i * HOUR / 2).collect(),
        _ => (0..40).map(|i| i * 700).collect(),
    };
    let mut n = 0;
    for step in 0..10 + rng.below(16) {
        match rng.below(10) {
            0..=3 => {
                for _ in 0..1 + rng.below(4) {
                    let spans = tied(&mut rng, &format!("t{:02}", (n * 37) % 90), &times);
                    n += 1;
                    let twice: Vec<Span> = spans.iter().filter(|_| rng.one_in(9)).cloned().collect();
                    p.write(spans, false);
                    if !twice.is_empty() {
                        p.write(twice, false); // copies of one span
                    }
                }
                if rng.one_in(2) {
                    p.commit()
                }
            }
            4..=6 => {
                p.commit();
                let all = p.live_traces();
                let some: Vec<String> = all.iter().filter(|_| rng.one_in(3)).cloned().collect();
                for part in some.chunks(1 + rng.below(3)) {
                    p.publish(part);
                }
            }
            7 => {
                p.commit();
                let all = p.live_traces();
                if all.is_empty() {
                    continue;
                }
                for _ in 0..1 + rng.below(3) {
                    let mut spans = p.control().get_trace(rng.pick(&all)).unwrap_or_default();
                    spans.truncate(1 + rng.below(3));
                    for s in &mut spans {
                        s.input = words(&mut rng, 5, 20);
                        if rng.one_in(2) {
                            s.started_at = *rng.pick(&times); // the row dies, its document moves in time
                            s.ended_at = Some(s.started_at + 9);
                        }
                    }
                    if !spans.is_empty() {
                        p.write(spans, true);
                    }
                }
                p.commit();
            }
            8 => {
                p.commit();
                let all = p.live_traces();
                if all.len() > 3 {
                    let gone = rng.pick(&all).clone();
                    for st in p.both() {
                        st.delete_trace(&gone).unwrap();
                    }
                    if rng.one_in(2) {
                        p.commit();
                        // Merges: several packs in one segment.
                        for st in p.both() {
                            st.purge_deleted().unwrap();
                        }
                    }
                }
            }
            _ if step > 4 && rng.one_in(2) => p.reopen(),
            _ => p.commit(),
        }
    }
    p.commit();
    let all = p.live_traces();
    if !all.is_empty() {
        p.publish(&all[..all.len().div_ceil(3)]);
    }
    (p, rng)
}

/// Random stores, random questions, every page of both orders, with the account and the threads chosen at random;
/// counts, trace lists, sums and exports next to them; at the end one delete by a filter in both stores.
#[test]
fn walks_every_page_against_the_control() {
    let _one = alone();
    let (mut pages, mut lists, mut others, mut errors, mut rows, mut deletes) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut texts = [0u64; 7];
    let mut most_groups = 0;
    for seed in my_seeds() {
        let (mut p, mut rng) = mixed_world(seed);
        if p.pool.is_empty() {
            continue;
        }
        for i in 0..14 {
            let f = match i % 4 {
                0 => json!({"text": {"words": format!("kw{}", rng.below(140))}}),
                _ => tree(&mut rng, &p.pool, 1, &mut texts),
            };
            let fl = filter(&f);
            let narrow = rng.one_in(3).then(|| testing::set_pack_memory(5 << 20, 4 << 20));
            testing::pack_search_order(1 + rng.below(8), rng.next() | 1);
            let when = format!("seed {seed}, filter {i}: {f}");
            for sort in [Sort::Newest, Sort::Oldest] {
                for limit in [1, 2 + rng.below(6), 30] {
                    let previews = rng.one_in(4).then_some(12);
                    let want = walk(p.control(), &fl, sort, limit, previews, &mut 0);
                    let got = walk(p.packed(), &fl, sort, limit, previews, &mut pages);
                    lists += 1;
                    errors += u64::from(want[0].starts_with("ERROR"));
                    rows += if limit == 1 { want.len() as u64 } else { 0 };
                    if got != want {
                        let k = got.iter().zip(&want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
                        panic!("{when}: {sort:?}, pages of {limit}: page {k} differs\nwith packs: {:?}\nthe control: {:?}", got.get(k), want.get(k));
                    }
                }
            }
            assert_eq!(said(p.packed().count(&fl)), said(p.control().count(&fl)), "{when}");
            for q in [json!({"anySpan": [f], "limit": 7}), json!({"anySpan": [f, {"text": {"words": "kw3"}}], "limit": 7}), json!({"not": {"anySpan": [f]}, "limit": 100})] {
                let Ok(tq) = serde_json::from_value::<TraceQuery>(q.clone()) else { continue };
                assert_eq!(said(p.packed().find_traces(&tq)), said(p.control().find_traces(&tq)), "{when} {q}");
                others += 1;
            }
            let x: ExportQuery = serde_json::from_value(json!({"filter": f})).unwrap();
            assert_eq!(lines(p.packed().export(&x)), lines(p.control().export(&x)), "{when}: the export");
            others += 2;
            if let Some(was) = narrow {
                let state = testing::pack_memory();
                testing::set_pack_memory(was.0, was.1);
                assert!(state.high <= state.limit && state.counts[5] == 0, "{when}: {state:?}");
            }
            most_groups = most_groups.max(testing::pack_rule(p.packed()).unwrap().packs);
        }
        testing::pack_search_order(0, 0);
        // A delete by a filter, and the whole list after it.
        let f = json!({"text": {"words": format!("kw{}", rng.below(140))}, "kind": "tool_call"});
        let what: DeleteTraces = DeleteTraces::Filter(serde_json::from_value(json!({"anySpan": [f]})).unwrap());
        let got: Vec<String> = p.both().iter().map(|st| st.delete_traces(&what).map(|r| r.traces_deleted.to_string()).unwrap_or_else(|e| e.to_string())).collect();
        assert_eq!(got[0], got[1], "seed {seed}: the delete");
        deletes += 1;
        p.reopen();
        assert_eq!(walk(p.packed(), &Filter { not: Some(Box::new(word("zzq1"))), ..Default::default() }, Sort::Newest, 9, None, &mut pages), walk(p.control(), &Filter { not: Some(Box::new(word("zzq1"))), ..Default::default() }, Sort::Newest, 9, None, &mut 0), "seed {seed}: after the delete");
    }
    println!("review 7: {pages} pages of {lists} lists equal to the control ({rows} rows in the lists of one row, {errors} lists refused by both), {others} trace lists, counts and exports, {deletes} deletes by a filter; texts {texts:?}; at most {most_groups} packs");
}

/// 8 callers at once with room for one pack, every kind of call, with a watch: a call that never ends fails.
#[test]
fn eight_callers_with_a_small_account_all_end() {
    let _one = alone();
    let (p, mut rng) = mixed_world(7);
    let mut texts = [0u64; 7];
    let filters: Vec<Value> = (0..24).map(|_| tree(&mut rng, &p.pool, 1, &mut texts)).collect();
    let ask = |st: &Store, f: &Value| -> Vec<String> {
        let fl = filter(f);
        let tq: TraceQuery = serde_json::from_value(json!({"anySpan": [f], "limit": 7})).unwrap();
        let x: ExportQuery = serde_json::from_value(json!({"filter": f})).unwrap();
        vec![walk(st, &fl, Sort::Newest, 5, Some(9), &mut 0).join("|"), walk(st, &fl, Sort::Oldest, 3, None, &mut 0).join("|"), said(st.count(&fl)), said(st.find_traces(&tq)), lines(st.export(&x))]
    };
    let want: Vec<Vec<String>> = filters.iter().map(|f| ask(p.control(), f)).collect();
    for (limit, floor) in [(5 << 20, 4 << 20), ((3 << 20) + 1000, 3 << 20), (9 << 20, 3 << 20)] {
        let was = testing::set_pack_memory(limit, floor);
        mark();
        let done = AtomicU64::new(0);
        let (over, end) = (std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false));
        std::thread::scope(|s| {
            let (p, filters, want, done, end, over) = (&p, &filters, &want, &done, &end, &over);
            let all: Vec<_> = (0..8)
                .map(|t| {
                    s.spawn(move || {
                        for k in 0..filters.len() * 2 {
                            let i = (k * 5 + t * 3) % filters.len();
                            assert_eq!(ask(p.packed(), &filters[i]), want[i], "{}", filters[i]);
                            done.fetch_add(1, Relaxed);
                        }
                    })
                })
                .collect();
            s.spawn(move || {
                let (mut last, mut at) = (0, Instant::now());
                while !end.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    let n = done.load(Relaxed);
                    if n != last {
                        (last, at) = (n, Instant::now());
                    } else if at.elapsed() > Duration::from_secs(120) {
                        eprintln!("review 7: no call ended for 120 s: {:?}", testing::pack_memory());
                        over.store(true, Relaxed);
                        std::process::abort();
                    }
                }
            });
            let r: Vec<_> = all.into_iter().map(|h| h.join()).collect();
            end.store(true, Relaxed);
            for x in r {
                x.unwrap();
            }
        });
        let (state, got) = (testing::pack_memory(), seen());
        testing::set_pack_memory(was.0, was.1);
        println!("review 7: limit {limit}, floor {floor}: {} rounds of 5 calls; {state:?}; real bytes at most {}, over the reserved at most {}", done.load(Relaxed), got.ph_peak[PACKS], got.over[PACKS]);
        assert!(got.ph_peak[PACKS] <= limit as isize && got.over[PACKS] <= 64 << 10, "the allocator saw {} bytes, {} over the reserved", got.ph_peak[PACKS], got.over[PACKS]);
        assert!(state.high <= limit && state.counts[5] == 0, "{state:?}");
    }
}

/// Twelve packs whose documents a purge merged into ONE segment, with times that overlap. (Each pack is still one
/// unbroken range of documents there: no test has a pack with two ranges, or one in two segments.)
#[test]
fn twelve_packs_in_one_segment() {
    let _one = alone();
    let mut p = Pair::new("rev7-mixed", true);
    // 12 runs of 8 spans over the whole time of the store: every pack is everywhere in the time order.
    for k in 0..12i64 {
        let spans = (0..8i64).map(|i| { let mut s = Span::new(format!("m{k:02}"), format!("s{i}"), "tool_call", if k == 5 { i * 1000 } else { (i * 97 + k * 31) % 700 + (k % 3) * 400 }); s.input = format!("common words {k} {i}"); s }).collect();
        p.write(spans, false);
        p.commit();
        p.publish(&[format!("m{k:02}")]);
    }
    for t in ["x", "y"] {
        p.write(vec![Span::new(t, "s", "tool_call", 1)], false);
    }
    p.commit();
    // A dead document in each segment, so that a purge writes them again together.
    for k in 0..12i64 {
        let mut s = Span::new(format!("m{k:02}"), "s3", "tool_call", 350);
        s.input = "common words of a new text".into();
        p.write(vec![s], true);
    }
    p.commit();
    for st in p.both() {
        let r = st.purge_deleted().unwrap();
        println!("review 7: the purge wrote {} segments again", r.segments_rewritten);
    }
    for sort in [Sort::Newest, Sort::Oldest] {
        for limit in [1, 2, 3, 7, 50] {
            assert_eq!(walk(p.packed(), &word("common"), sort, limit, None, &mut 0), walk(p.control(), &word("common"), sort, limit, None, &mut 0), "{sort:?}, pages of {limit}");
        }
    }
}

/// Errors in every round and every size of the account give all bytes and the lane back.
#[test]
fn a_damaged_frame_gives_every_lease_back() {
    let _one = alone();
    let dir = Dir::new("rev7-damage");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    for t in 0..9i64 {
        st.write((0..4).map(|i| { let mut s = Span::new(format!("t{t}"), format!("s{i}"), "tool_call", t * 1000 + i); s.input = format!("one two three four five six seven eight nine ten {t} {i} {}", (0..300).map(|x| format!("w{} ", x * 7 + t * 31 + i)).collect::<String>()); s }).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        testing::publish_packs(&st, &[format!("t{t}")], Some(small_shape())).unwrap();
    }
    let fl = phrase("one two three four five six seven eight nine ten");
    let q = |sort| SearchQuery { filter: fl.clone(), sort, limit: 36, ..Default::default() };
    assert_eq!(st.count(&fl).unwrap(), 36);
    st.close().unwrap();
    // One bad byte near the start of every second pack: in a frame.
    let packs = testing::live(&dir.0.join("s")).join("packs");
    let mut files: Vec<_> = std::fs::read_dir(&packs).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "pack")).collect();
    files.sort();
    assert_eq!(files.len(), 9);
    for f in files.iter().step_by(2) {
        let mut b = std::fs::read(f).unwrap();
        b[200] ^= 0x55;
        std::fs::write(f, b).unwrap();
    }
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let mut words = BTreeSet::new();
    for (limit, floor) in [(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR), (5 << 20, 4 << 20), ((3 << 20) + 1000, 3 << 20)] {
        let was = testing::set_pack_memory(limit, floor);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| for _ in 0..10 { assert!(st.count(&fl).is_err() && st.search_query(&q(Sort::Newest)).is_err() && st.search_query(&q(Sort::Oldest)).is_err()) });
            }
        });
        words.insert(st.count(&fl).unwrap_err().to_string());
        // The helper threads of a call give their bytes back a moment after the call returned: on a busy machine the
        // look was too early (856 bytes held, gone within 3 ms).
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let (held, state) = loop {
            let state = testing::pack_memory();
            testing::set_pack_memory(limit, floor); // the readers that nobody uses go
            let held = testing::pack_memory().held;
            if (held, state.counts[5]) == (0, 0) || std::time::Instant::now() >= end {
                break (held, state);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        testing::set_pack_memory(was.0, was.1);
        assert_eq!((held, state.counts[5]), (0, 0), "bytes are held after calls that failed: {state:?}");
    }
    println!("review 7: 720 failed calls, nothing held; the words {words:?}");
    assert_eq!(words.len(), 1);
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(|e| e.unwrap()) {
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &to.join(e.file_name())),
            false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

fn two_runs(dir: &std::path::Path) -> Store {
    let st = Store::open(dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    for t in ["a", "b"] {
        st.write((0..3).map(|i| { let mut s = Span::new(t, format!("{t}{i}"), "tool_call", 1000 + i); s.input = format!("common words of run {t}"); s }).collect::<Vec<_>>()).unwrap();
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &["a".into(), "b".into()], None).unwrap();
    st
}

/// The packs of a segment are kept for the PROCESS by (segment id, delete number). A store and a copy of its folder
/// (a backup by the file system; `Store::backup` does not carry packs before gate 9) have the same segments, and each counts its own deletes: the same pair can name two different sets of live documents.
#[test]
fn finding_a_store_and_its_copy_in_one_process() {
    let _one = alone();
    let dir = Dir::new("rev7-backup");
    let st = two_runs(&dir.0.join("first"));
    st.close().unwrap();
    copy_dir(&dir.0.join("first"), &dir.0.join("copy"));
    let st = Store::open(dir.0.join("first"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let copy = Store::open(dir.0.join("copy"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    st.delete_trace("a").unwrap();
    copy.delete_trace("b").unwrap();
    st.commit().unwrap();
    copy.commit().unwrap();
    let ids = |st: &Store| st.search_query(&SearchQuery { filter: word("common"), limit: 10, ..Default::default() }).unwrap().spans.into_iter().map(|s| s.span_id).collect::<Vec<_>>();
    let fine = ["a2", "a1", "a0"];
    let first = (st.count(&word("common")).unwrap(), ids(&st));
    let second = (copy.count(&word("common")).unwrap(), ids(&copy));
    println!("review 7: the store {first:?}; its copy {second:?}; the copy has {:?}", copy.get_trace("a").unwrap().len());
    // And a delete by a filter in the copy: every run with the word must go.
    let what = DeleteTraces::Filter(TraceFilter { any_span: vec![word("common")], ..Default::default() });
    let deleted = copy.delete_traces(&what).unwrap().traces_deleted;
    let left = copy.get_trace("a").unwrap().len();
    println!("review 7: a delete by a filter of the word took {deleted} runs of the copy, and {left} spans with the word are left");
    assert_eq!(first, (3, vec!["b2".to_string(), "b1".into(), "b0".into()]));
    assert_eq!((second, deleted, left), ((3, fine.map(String::from).to_vec()), 1, 0), "the copy lost its rows");
}

/// The same with one folder: a store is put back from a copy of its folder while the process runs, and goes another way.
#[test]
fn finding_a_store_put_back_from_a_copy() {
    let _one = alone();
    let dir = Dir::new("rev7-restore");
    let (home, copy) = (dir.0.join("s"), dir.0.join("copy"));
    let open = || Store::open(&home, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    two_runs(&home).close().unwrap();
    copy_dir(&home, &copy);
    let st = open();
    st.delete_trace("a").unwrap();
    st.commit().unwrap();
    assert_eq!(st.count(&word("common")).unwrap(), 3);
    st.close().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    copy_dir(&copy, &home);
    let st = open();
    assert_eq!(st.count(&word("common")).unwrap(), 6);
    st.delete_trace("b").unwrap();
    st.commit().unwrap();
    assert_eq!(st.get_trace("a").unwrap().len(), 3);
    assert_eq!(st.count(&word("common")).unwrap(), 3, "run a is there, and the count does not find it");
}

/// `Options::pack_scan_bytes` of a read-only open is ignored without a word.
#[test]
fn finding_a_read_only_open_ignores_the_work_limit() {
    let _one = alone();
    let dir = Dir::new("rev7-read-only");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, pack_scan_bytes: 1, ..Default::default() }).unwrap();
    let mut s = Span::new("t", "s", "tool_call", 1);
    s.input = format!("one two three four five six seven eight nine ten {}", "padding ".repeat(80));
    st.write(vec![s]).unwrap();
    st.commit().unwrap();
    testing::publish_packs(&st, &["t".into()], Some(small_shape())).unwrap();
    let fl = phrase("one two three four five six seven eight nine ten");
    assert!(st.count(&fl).is_err());
    let ro = Store::open(dir.0.join("s"), Options { read_only: true, pack_scan_bytes: 1, ..Default::default() }).unwrap();
    let got = ro.count(&fl);
    println!("review 7: a limit of 1 byte: the writer refuses, the read-only store says {got:?}");
    assert!(got.is_err());
}

/// The work limit is of ONE call (8.4). A trace list with N conditions reads N times the limit.
#[test]
fn finding_the_work_limit_is_of_one_condition_not_of_one_call() {
    let _one = alone();
    let dir = Dir::new("rev7-limit");
    let make = |name: &str, scan: u64| {
        let st = Store::open(dir.0.join(name), Options { commit_interval: None, durability: Durability::None, pack_scan_bytes: scan, ..Default::default() }).unwrap();
        for t in 0..6i64 {
            st.write((0..4).map(|i| { let mut s = Span::new(format!("t{t}"), format!("s{i}"), "tool_call", t * 1000 + i); s.input = format!("one two three four five six seven eight nine ten {} end{t}{i}", "padding ".repeat(80)); s }).collect::<Vec<_>>()).unwrap();
        }
        st.commit().unwrap();
        testing::publish_packs(&st, &(0..6).map(|t| format!("t{t}")).collect::<Vec<_>>(), Some(small_shape())).unwrap();
        st
    };
    let plain = || testing::pack_search_counts()[5];
    let long = "one two three four five six seven eight nine ten";
    let free = make("free", u64::MAX);
    let before = plain();
    free.count(&phrase(long)).unwrap();
    let need = plain() - before;
    assert!(need > 0);
    let st = make("limit", need);
    let conds: Vec<Value> = (0..5).map(|i| json!({"text": {"phrase": long}, "from": -i})).collect();
    let tq: TraceQuery = serde_json::from_value(json!({"anySpan": conds})).unwrap();
    let before = plain();
    let got = st.find_traces(&tq);
    let read = plain() - before;
    println!("review 7: one call with 5 conditions read {read} plain bytes with a limit of {need}: {}", got.as_ref().map(|l| l.count.to_string()).unwrap_or_else(|e| e.to_string()));
    assert!(read <= need, "one call read {read} plain bytes, over the limit of {need}");
}

/// The kept packs of a segment take room of the wide part and never give it back for others: with every commit that
/// deletes, a new entry. At last every call works alone in the lane, for the life of the process.
#[test]
fn finding_the_kept_segments_fill_the_account() {
    let _one = alone();
    let dir = Dir::new("rev7-kept");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    for t in 0..60i64 {
        st.write((0..4).map(|i| { let mut s = Span::new(format!("t{t:02}"), format!("s{i}"), "tool_call", t * 1000 + i); s.input = format!("common words {t} {i}"); s }).collect::<Vec<_>>()).unwrap();
    }
    st.commit().unwrap();
    for t in 0..60 {
        testing::publish_packs(&st, &[format!("t{t:02}")], None).unwrap();
    }
    let was = testing::set_pack_memory((4 << 20) + (300 << 10), 4 << 20);
    st.count(&word("common")).unwrap();
    let start = testing::pack_memory();
    let mut held = vec![start.held];
    for r in 0..150i64 {
        // One packed span is replaced: a commit, a new delete number of its segment.
        let mut s = Span::new(format!("t{:02}", r % 60), format!("s{}", r % 4), "tool_call", (r % 60) * 1000 + r % 4);
        s.input = format!("common words again {r}");
        st.upsert(vec![s]).unwrap();
        st.commit().unwrap();
        assert_eq!(st.count(&word("common")).unwrap(), 240);
        held.push(testing::pack_memory().held);
    }
    drop(st);
    let after = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    println!("review 7: bytes held between calls, every 15th commit: {:?}; after the store closed: {} of a wide part of {}", held.iter().step_by(15).collect::<Vec<_>>(), after.held, after.limit - after.floor);
    assert!(after.held < 20 << 10, "{} bytes are held with no store open", after.held);
}

const LONG_TAIL: &str = "zzb one two three four five six seven eight nine ten";

/// The pack thread of a count goes on after its call has ended with an error of the live part.
#[test]
fn finding_the_pack_thread_outlives_a_refused_call() {
    let _one = alone();
    let dir = Dir::new("rev7-thread");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    // The live segment has the most documents, so it is asked first.
    st.write((0..6000).map(|i| Span::new("many", format!("m{i}"), "tool_call", i)).collect::<Vec<_>>()).unwrap();
    // Live rows with more different words than the word limit: the live part refuses.
    for k in 0..5i64 {
        let mut s = Span::new("live", format!("l{k}"), "tool_call", k);
        s.input = (0..4000).map(|i| format!("y{}za {LONG_TAIL} ", k * 4000 + i)).collect();
        st.write(vec![s]).unwrap();
    }
    st.commit().unwrap();
    let mut traces = vec![];
    for t in 0..1200i64 {
        st.write((0..4).map(|i| { let mut s = Span::new(format!("t{t}"), format!("s{i}"), "tool_call", t * 1000 + i); s.input = format!("{} p{}za {LONG_TAIL}", format!("filler{t}x{i} ").repeat(2000), t * 4 + i); s }).collect::<Vec<_>>()).unwrap();
        traces.push(format!("t{t}"));
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &traces, Some(small_shape())).unwrap();
    testing::pack_search_order(1, 0);
    let before = testing::pack_search_counts();
    let r = st.count(&Filter { text: Some(Text::Contains(format!("za {LONG_TAIL}"))), ..Default::default() });
    // `packs opened` of the account: it goes up when the thread is at work.
    let c = (testing::pack_search_counts(), testing::pack_memory().counts[0]);
    let at_return = testing::pack_memory().held;
    std::thread::sleep(Duration::from_secs(3));
    let d = (testing::pack_search_counts(), testing::pack_memory().counts[0]);
    testing::pack_search_order(0, 0);
    println!("review 7: reservations at the return {}, 3 s later {}", c.1, d.1);
    println!("review 7: {:?}; asked {}..{}: frames at the return {}, 3 s later {}; held {} then {}", r.map_err(|e| e.to_string()), before[0], d.0[0], c.0[4] - before[4], d.0[4] - before[4], at_return, testing::pack_memory().held);
    assert_eq!(c, d, "the search of the packs went on after the call");
}

/// The answers of calls that are over their search but still live (an export that a client reads slowly) hold bytes of
/// the floor after the lane is free. Enough of them, and the account passes its limit, for as long as they live.
#[test]
fn finding_answers_of_the_lane_pass_the_limit() {
    let _one = alone();
    let dir = Dir::new("rev7-floor");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    // Packs with many rows: an answer has a size.
    for k in 0..6i64 {
        let mut traces = vec![];
        for r in 0..100i64 {
            let t = format!("p{k}r{r:03}");
            st.write((0..100).map(|i| { let mut s = Span::new(&t, format!("s{i:02}"), "tool_call", (k * 100 + r) * 1000 + i); s.input = "common".into(); s }).collect::<Vec<_>>()).unwrap();
            traces.push(t);
        }
        st.commit().unwrap();
        testing::publish_packs(&st, &traces, None).unwrap();
    }
    let was = testing::set_pack_memory(7 << 20, 6 << 20);
    let x: ExportQuery = serde_json::from_value(json!({"filter": {"text": {"words": "common"}}})).unwrap();
    let mut open = vec![];
    let mut first = None;
    for n in 0..1500 {
        let mut e = st.export(&x).unwrap();
        e.next().unwrap().unwrap();
        open.push(e);
        if first.is_none() && testing::pack_memory().counts[5] > 0 {
            first = Some((n, testing::pack_memory()));
        }
    }
    let state = testing::pack_memory();
    drop(open);
    testing::set_pack_memory(was.0, was.1);
    println!("review 7: exports open: the first forced reservation at {first:?}; at the end {state:?}");
    assert!(state.high <= state.limit, "the account held {} of {}", state.high, state.limit);
}

/// Start values of the account, 200 small packs, pages of 8,000 rows: each group leaves its ranks reserved for the
/// life of the call.
#[test]
fn finding_large_pages_at_the_start_values() {
    let _one = alone();
    let dir = Dir::new("rev7-pages");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    for k in 0..200i64 {
        let t = format!("p{k:03}");
        st.write((0..50).map(|i| { let mut s = Span::new(&t, format!("s{i:02}"), "tool_call", k * 1000 + i); s.input = format!("common {}", if i == 7 { "seldom" } else { "often" }); s }).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        testing::publish_packs(&st, &[t], None).unwrap();
    }
    let was = testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
    let q = SearchQuery { filter: word("seldom"), limit: 8000, ..Default::default() };
    assert_eq!(st.search_query(&q).unwrap().spans.len(), 200);
    let one = testing::pack_memory();
    let callers: usize = std::env::var("REVIEW7_CALLERS").map_or(32, |v| v.parse().unwrap());
    std::thread::scope(|s| {
        for _ in 0..callers {
            s.spawn(|| for _ in 0..10 { assert_eq!(st.search_query(&q).unwrap().spans.len(), 200) });
        }
    });
    let state = testing::pack_memory();
    testing::set_pack_memory(was.0, was.1);
    println!("review 7: one page of 8,000 held at most {}; {callers} callers: {state:?}", one.high);
    assert!(state.high <= state.limit && state.counts[5] == 0, "{state:?}");
}
