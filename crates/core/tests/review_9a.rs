//! REVIEW of the tight pack, gate 9a (the copies of a store with packs). Not a part of the product.
//!
//! - `r1`: four stores with writers, publishes, rounds and purges that never stop, next to backups in a loop.
//! - `r2`: a child that is killed at a random moment of an upgrade, an undo, a finalize, a purge after an upgrade.
//! - `r3`: random stores (ties, empty texts, drops, scores, every fact) upgraded, undone, upgraded again.
//! - `r4`: packs on another file system: the hard link fails for real; and a disk that fills in the copy of a pack.
//! - `r5`: single cases.
//!
//! Counts by the environment: REVIEW_BACKUPS (300), REVIEW_KILLS (300), REVIEW_FUZZ (60).
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackWhich};
use magpiedb::upgrade::{finalize, rebuild_same, undo};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");
include!("pack_copies_support/common.rs");

fn env(name: &str, or: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or)
}

/// Some letters in a word that no other text has: no letter twice, so no packer cuts it.
fn secret(rng: &mut Rng) -> String {
    let mut l: Vec<u8> = (b'a'..=b'z').collect();
    for i in (1..l.len()).rev() {
        l.swap(i, rng.below(i + 1));
    }
    String::from_utf8(l[..22].to_vec()).unwrap()
}

/// A run with every fact that a span can have.
fn rich(rng: &mut Rng, trace: &str, steps: usize, at: i64) -> Vec<Span> {
    let mut spans = run(rng, trace, steps, at);
    for s in spans.iter_mut() {
        if rng.one_in(2) {
            s.model = Some(format!("model-{}", rng.below(3)));
            s.cost = Some(rng.below(1000) as f64 / 7000.0);
            (s.input_cost, s.output_cost) = (Some(0.25), Some(rng.below(9) as f64 / 13.0));
        }
        if rng.one_in(3) {
            s.tags = vec![format!("tag{}", rng.below(4)), "all".into()];
            s.attributes = Some(serde_json::json!({"user": {"plan": format!("p{}", rng.below(3))}, "n": rng.below(5), "list": [1, "two", null], "deep": {"text": words(rng, "attr", 6)}}));
        }
        if rng.one_in(4) {
            s.events = Some(serde_json::json!([{"name": "tokens", "at": 5, "body": words(rng, "event", 5)}]));
            (s.cache_read_tokens, s.reasoning_tokens) = (s.input_tokens / 2, s.output_tokens / 2);
            s.time_to_first_token_ms = Some(rng.below(9) as u64);
        }
        if rng.one_in(4) {
            (s.service, s.environment) = (Some("svc".into()), Some(format!("e{}", rng.below(2))));
        }
        match rng.below(14) {
            0 => s.input = "   ".into(),
            1 => s.output = "\u{0}\u{1f}\u{2028}".into(),
            2 => s.input = "\u{1f600}".repeat(199 + rng.below(4)),
            3 => s.ended_at = None,
            4 => s.parent_span_id = Some("nobody".into()),
            _ => {}
        }
    }
    spans
}

/// More reads: a search in the texts, the facts, the sums, the scores.
fn more_reads(st: &Store, m: &Model) -> Vec<(String, String)> {
    let mut out = reads(st, m);
    let mut find: Vec<Text> = vec![Text::words("short"), Text::words("ok"), Text::prefix("sysw1"), Text::contains("w12"), Text::words("istanbul"), Text::phrase("late answer")];
    for c in m.spans.values().step_by(5) {
        if let Some(w) = c[0].output.split_whitespace().nth(1) {
            if w.len() < 60 && w.chars().any(|c| c.is_alphanumeric()) {
                find.push(Text::words(w));
            }
        }
    }
    for t in find {
        let filter = Filter { text: Some(t.clone()), ..Default::default() };
        let page = st.search_query(&SearchQuery { filter: filter.clone(), limit: 1000, preview_chars: Some(50), ..Default::default() }).map(|p| format!("{p:?}")).unwrap_or_else(|e| e.to_string());
        out.push((format!("search {t:?}"), page));
        let trace = TraceQuery { filter: TraceFilter { any_span: vec![filter.clone()], ..Default::default() }, limit: 1000, ..Default::default() };
        out.push((format!("traces with {t:?}"), st.find_traces(&trace).map(|p| format!("{p:?}")).unwrap_or_else(|e| e.to_string())));
    }
    let metrics = [Metric::InputTokens, Metric::OutputTokens, Metric::TotalTokens, Metric::CostNanos, Metric::DurationMs, Metric::CacheReadTokens];
    for by in [GroupBy::All, GroupBy::Field(StrField::Model), GroupBy::Field(StrField::Kind), GroupBy::Field(StrField::SessionId), GroupBy::Attribute("user.plan".into()), GroupBy::Time { bucket_ms: HOUR }] {
        out.push((format!("aggregate {by:?}"), format!("{:?}", st.aggregate(&Filter::default(), by, &metrics).unwrap())));
    }
    for f in [
        Filter { tag: Some("tag1".into()), ..Default::default() },
        Filter { has_error: Some(true), ..Default::default() },
        Filter { error_text: Some(Text::words("failed")), ..Default::default() },
        Filter { attributes: vec![("user.plan".into(), "p1".into())], ..Default::default() },
        Filter { root_only: true, ..Default::default() },
        Filter { service: Some("svc".into()), ..Default::default() },
    ] {
        out.push((format!("count {f:?}"), st.count(&f).unwrap().to_string()));
    }
    for t in m.traces() {
        out.push((format!("scores of {t}"), format!("{:?}", st.get_scores(&t).unwrap())));
    }
    out.push(("counts".into(), format!("{} {}", st.span_count(), st.trace_count())));
    out
}

fn log(pieces: bool) -> Options {
    Options { durability: Durability::Os, ..options(pieces) }
}

// ---------------------------------------------------------------------------------------------------------------- r1

#[derive(Clone, Debug)]
enum Act {
    Put(Vec<Span>, bool),
    Delete(String),
}

/// Four stores. Of each: one thread writes without an end (a write, a replace, a delete, each ONE record of the
/// write log), one publishes packs, one makes rounds, one purges, and the test thread makes backups. Then each
/// backup, at the write-log number that its report says, is compared with a control at that number.
#[test]
fn r1_backups_next_to_work_that_never_stops() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let want = env("REVIEW_BACKUPS", 300).div_ceil(4);
    let totals: [AtomicU64; 9] = Default::default();
    std::thread::scope(|all| {
        for n in 0..4u64 {
            let totals = &totals;
            all.spawn(move || one_store(n, n % 2 == 0, want, totals));
        }
    });
    println!(
        "r1: backups {}, of them with packs {}, with a pack of a later generation {}; publishes {}, publishes cancelled {}, rounds with a change {}, purges {}, writes {}, copies looked at for purged texts {}",
        totals[0].load(Relaxed), totals[1].load(Relaxed), totals[2].load(Relaxed), totals[3].load(Relaxed), totals[4].load(Relaxed), totals[5].load(Relaxed), totals[6].load(Relaxed), totals[7].load(Relaxed), totals[8].load(Relaxed)
    );
}

fn one_store(n: u64, pieces: bool, want: usize, totals: &[AtomicU64; 9]) {
    let dir = Dir::new(&format!("r1-{n}"));
    testing::CUT_ALL.set(true);
    let opts = Options { commit_interval: Some(Duration::from_millis(15)), ..log(pieces) };
    let st = Store::open(dir.join("store"), opts.clone()).unwrap();
    let stop = AtomicBool::new(false);
    let acts: Mutex<Vec<Act>> = Mutex::default();
    // The live traces, with their secret; the secrets whose trace was deleted; those that a purge took since.
    let live: Mutex<Vec<(String, String)>> = Mutex::default();
    let gone: Mutex<Vec<String>> = Mutex::default();
    let purged: Mutex<Vec<String>> = Mutex::default();
    let mut copies: Vec<(PathBuf, u64)> = Vec::new();
    std::thread::scope(|s| {
        s.spawn(|| {
            testing::CUT_ALL.set(true);
            let mut rng = Rng(100 + n);
            let mut i = 0i64;
            while !stop.load(Relaxed) {
                i += 1;
                let many = live.lock().unwrap().len();
                let act = if many > 14 || (many > 6 && rng.one_in(3)) {
                    let (t, word) = live.lock().unwrap().remove(rng.below(many));
                    let act = Act::Delete(t.clone());
                    st.delete_trace(&t).unwrap();
                    gone.lock().unwrap().push(word);
                    act
                } else if many > 3 && rng.one_in(4) {
                    // A replace of a span that is there, or a second copy of it.
                    let (t, _) = live.lock().unwrap()[rng.below(many)].clone();
                    let mut old = acts.lock().unwrap().iter().rev().find_map(|a| match a { Act::Put(s, _) if s[0].trace_id == t => Some(s[s.len() - 1].clone()), _ => None }).unwrap();
                    old.output = words(&mut rng, "again", 12);
                    let up = rng.one_in(2);
                    if up { st.upsert(vec![old.clone()]) } else { st.write(vec![old.clone()]) }.unwrap();
                    Act::Put(vec![old], up)
                } else {
                    let t = format!("t{i:05}");
                    let word = secret(&mut rng);
                    let steps = 2 + rng.below(4);
                    let mut spans = rich(&mut rng, &t, steps, (i % 5) * HOUR + i * 1000);
                    for s in spans.iter_mut() {
                        s.input = format!("{} {word} {}", s.input, i);
                        s.output = format!("{word} {}", s.output);
                    }
                    st.write(spans.clone()).unwrap();
                    live.lock().unwrap().push((t, word));
                    Act::Put(spans, false)
                };
                acts.lock().unwrap().push(act);
                std::thread::sleep(Duration::from_millis(1 + rng.below(8) as u64));
            }
        });
        s.spawn(|| {
            testing::CUT_ALL.set(true);
            let mut rng = Rng(200 + n);
            while !stop.load(Relaxed) {
                let ids: Vec<String> = live.lock().unwrap().iter().map(|t| t.0.clone()).filter(|_| rng.one_in(2)).collect();
                if !ids.is_empty() {
                    match testing::publish_packs(&st, &ids, Some(small_shape())) {
                        Ok(d) => drop(totals[3].fetch_add(u64::from(d.pack.is_some()), Relaxed)),
                        Err(_) => drop(totals[4].fetch_add(1, Relaxed)),
                    }
                }
                std::thread::sleep(Duration::from_millis(rng.below(10) as u64));
            }
        });
        s.spawn(|| {
            while !stop.load(Relaxed) {
                if let Ok(a) = testing::pack_again(&st, PackWhich::EveryDead, Some(small_shape())) {
                    totals[5].fetch_add(u64::from(a.again.len() + a.let_go.len() > 0), Relaxed);
                }
                std::thread::sleep(Duration::from_millis(7));
            }
        });
        s.spawn(|| {
            while !stop.load(Relaxed) {
                let took = gone.lock().unwrap().clone();
                st.purge_deleted().unwrap_or_else(|e| panic!("store {n}: a purge failed: {e}"));
                *purged.lock().unwrap() = took;
                totals[6].fetch_add(1, Relaxed);
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        let started = Instant::now();
        // The other threads must stop when an assert below fails.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Relaxed);
            }
        }
        let _stop = Stop(&stop);
        while acts.lock().unwrap().len() < 10 {
            std::thread::sleep(Duration::from_millis(5));
        }
        for k in 0..want {
            assert!(started.elapsed() < Duration::from_secs(1500), "store {n}: {k} backups only");
            let to = dir.join(&format!("copy-{k}"));
            let before = purged.lock().unwrap().clone();
            let report = if k % 2 == 0 { st.backup(&to) } else { magpiedb::backup(dir.join("store"), &to) }.unwrap_or_else(|e| panic!("store {n}: backup {k} failed: {e}"));
            // A text that a purge had taken before the backup began is in no file of the copy.
            if k % 6 == 0 && !before.is_empty() {
                let last: Vec<&str> = before.iter().rev().take(12).map(String::as_str).collect();
                let (places, looked) = found(&to, &last);
                assert!(places.is_empty(), "store {n}, backup {k}: purged texts in the copy: {places:#?}");
                assert!(looked.files > 0);
                totals[8].fetch_add(1, Relaxed);
            }
            copies.push((to, report.wal_seq));
        }
    });
    totals[7].fetch_add(acts.lock().unwrap().len() as u64, Relaxed);
    st.close().unwrap();
    // The control, record by record.
    let acts = acts.into_inner().unwrap();
    let control = Store::open(dir.join("control"), Options { commit_interval: None, ..opts.clone() }).unwrap();
    let mut model = Model::default();
    let mut at = 0usize;
    for (k, (to, seq)) in copies.iter().enumerate() {
        assert!(*seq as usize >= at && *seq as usize <= acts.len(), "store {n}, copy {k}: record {seq} after {at} of {}", acts.len());
        while at < *seq as usize {
            match &acts[at] {
                Act::Put(spans, up) => {
                    if *up { control.upsert(spans.clone()) } else { control.write(spans.clone()) }.unwrap();
                    for s in spans {
                        let c = model.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default();
                        if *up {
                            c.clear();
                        }
                        c.push(s.clone());
                    }
                }
                Act::Delete(t) => {
                    control.delete_trace(t).unwrap();
                    model.spans.retain(|k, _| k.0 != *t);
                }
            }
            at += 1;
        }
        control.commit().unwrap();
        let ctx = format!("store {n}, pieces {pieces}, copy {k} at record {seq}");
        let copy = Store::open(to, Options { read_only: k % 3 != 0, ..Options { commit_interval: None, ..opts.clone() } }).unwrap_or_else(|e| panic!("{ctx}: does not open: {e}"));
        let rule = testing::pack_rule(&copy).unwrap_or_else(|e| panic!("{ctx}: {e}"));
        let named = testing::packs(&copy);
        let mut files: Vec<String> = named.iter().map(|n| n.2.clone()).collect();
        files.sort();
        assert_eq!(names(&to.join("packs")), files, "{ctx}: the files of packs/");
        same_reads(&ctx, &more_reads(&copy, &model), &more_reads(&control, &model));
        as_written(&ctx, &copy, &model);
        totals[0].fetch_add(1, Relaxed);
        totals[1].fetch_add(u64::from(rule.packed > 0), Relaxed);
        totals[2].fetch_add(u64::from(named.iter().any(|n| n.1 > 0)), Relaxed);
        drop(copy);
        let _ = std::fs::remove_dir_all(to);
    }
}

// ---------------------------------------------------------------------------------------------------------------- r2

fn put(st: &Store, m: &mut Model, spans: Vec<Span>, upsert: bool) {
    if upsert { st.upsert(spans.clone()) } else { st.write(spans.clone()) }.unwrap();
    for s in spans {
        let copies = m.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default();
        if upsert {
            copies.clear();
        }
        copies.push(s);
    }
}

fn delete(st: &Store, m: &mut Model, trace: &str) {
    st.delete_trace(trace).unwrap();
    m.spans.retain(|k, _| k.0 != trace);
}

/// The store of the kills: three packs (one made again), live spans, ties, scores, and a tail in the write log.
/// With `secret`: the trace `gone` holds the planted words, is packed and is NOT deleted.
fn make(st: &Store, pack: bool, m: &mut Model) {
    let mut rng = Rng(4242);
    let mut ids = Vec::new();
    for g in 0..3 {
        let mut of = Vec::new();
        for t in 0..6 {
            let id = format!("g{g}t{t}");
            let spans = rich(&mut rng, &id, 6, t * HOUR + g * 50);
            put(st, m, spans, false);
            st.write_scores(vec![Score::new(&id, "quality", t as f64 / 3.0, 5)]).unwrap();
            of.push(id);
        }
        if g == 1 {
            let mut spans = rich(&mut rng, "gone", 5, HOUR);
            for s in spans.iter_mut() {
                s.input = format!("{} {}", PLANTED[2], s.input);
                s.output = format!("{} {}", PLANTED[3], s.output);
            }
            put(st, m, spans, false);
            of.push("gone".into());
        }
        st.commit().unwrap();
        if pack {
            let done = testing::publish_packs(st, &of, Some(small_shape())).unwrap();
            assert_eq!(done.traces.len(), of.len());
        }
        ids.push(of);
    }
    delete(st, m, "g0t1");
    delete(st, m, "g0t2");
    st.commit().unwrap();
    if pack {
        testing::pack_again(st, PackWhich::EveryDead, Some(small_shape())).unwrap();
    }
    let mut copy = m.spans[&("g1t2".to_string(), "g1t2-s02".to_string())][0].clone();
    copy.output = "another copy".into();
    put(st, m, vec![copy], false);
    delete(st, m, "g2t0");
    st.commit().unwrap();
    // The tail.
    put(st, m, rich(&mut rng, "tail", 5, 9 * HOUR), false);
    delete(st, m, "g1t3");
    let mut new = m.spans[&("g2t4".to_string(), "g2t4-s01".to_string())][0].clone();
    new.output = "only the log has this answer".into();
    put(st, m, vec![new], true);
}

#[test]
fn r2_child() {
    let Ok(dir) = std::env::var("REVIEW_DIR") else { return };
    let pieces = std::env::var("REVIEW_PIECES").unwrap() == "true";
    testing::CUT_ALL.set(true);
    testing::PACK_THREAD[3].store(1, Relaxed);
    let go = std::env::var("REVIEW_GO").unwrap();
    let mode = std::env::var("REVIEW_MODE").unwrap();
    if mode == "make" {
        let st = Store::open(&dir, log(pieces)).unwrap();
        make(&st, true, &mut Model::default());
        std::fs::write(go, b"").unwrap();
        std::process::abort();
    }
    std::fs::write(go, b"").unwrap();
    match mode.as_str() {
        "upgrade" => drop(rebuild_same(&dir, &log(pieces)).unwrap()),
        "undo" => drop(undo(&dir, true).unwrap()),
        "finalize" => drop(finalize(&dir).unwrap()),
        "purge" => {
            let st = Store::open(&dir, log(pieces)).unwrap();
            st.delete_trace("gone").unwrap();
            st.commit().unwrap();
            st.purge_deleted().unwrap();
            st.close().unwrap();
        }
        _ => unreachable!(),
    }
}

/// Starts the child and kills it `after` its start of the work. None: it came to its end first (or is not killed).
fn child(dir: &Path, go: &Path, mode: &str, pieces: bool, after: Option<Duration>) -> (bool, Duration) {
    let _ = std::fs::remove_file(go);
    let mut c = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["r2_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("REVIEW_DIR", dir)
        .env("REVIEW_GO", go)
        .env("REVIEW_MODE", mode)
        .env("REVIEW_PIECES", pieces.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    while !go.exists() {
        if let Some(s) = c.try_wait().unwrap() {
            panic!("the child {mode} ended before its work: {s}");
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    let start = Instant::now();
    if let Some(after) = after {
        std::thread::sleep(after);
        if c.try_wait().unwrap().is_none() {
            c.kill().unwrap();
            c.wait().unwrap();
            return (true, start.elapsed());
        }
    }
    let s = c.wait().unwrap();
    assert!(mode == "make" || s.success(), "the child {mode} failed by itself: {s}");
    (false, start.elapsed())
}

/// `cp -a`: hard links inside the folder stay hard links (a store right after an upgrade has them).
fn cp(from: &Path, to: &Path) {
    let s = std::process::Command::new("cp").arg("-a").arg(from).arg(to).status().unwrap();
    assert!(s.success());
}

#[test]
fn r2_a_kill_at_a_random_moment() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let kills = env("REVIEW_KILLS", 300);
    let mut rng = Rng(77);
    let mut done: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    for pieces in [true, false] {
        let dir = Dir::new(&format!("r2-{pieces}"));
        testing::CUT_ALL.set(true);
        let mut model = Model::default();
        let control = Store::open(dir.join("control"), log(pieces)).unwrap();
        make(&control, false, &mut model);
        control.commit().unwrap();
        let want = more_reads(&control, &model);
        // After the purge of the mode "purge": the trace is gone.
        control.delete_trace("gone").unwrap();
        control.commit().unwrap();
        let mut less = model.clone();
        less.spans.retain(|k, _| k.0 != "gone");
        let want_less = more_reads(&control, &less);
        let (base, up, go) = (dir.join("base"), dir.join("up"), dir.join("go"));
        child(&base, &go, "make", pieces, None);
        cp(&base, &up);
        rebuild_same(&up, &log(pieces)).unwrap();
        let live = magpiedb::internals::live_folder(&up).unwrap();
        for f in names(&live.join("packs")) {
            assert!(same_file(&live.join("packs").join(&f), &up.join("packs").join(&f)), "the test needs links");
        }
        let holds = |ctx: &str, store: &Path| -> (PathBuf, bool) {
            let st = Store::open(store, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the store does not open: {e}"));
            testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            let is_less = st.get_trace("gone").unwrap().is_empty();
            let (m, w) = if is_less { (&less, &want_less) } else { (&model, &want) };
            same_reads(ctx, &more_reads(&st, m), w);
            as_written(ctx, &st, m);
            let live = magpiedb::internals::live_folder(store).unwrap();
            let mut files: Vec<String> = testing::packs(&st).iter().map(|n| n.2.clone()).collect();
            files.sort();
            assert_eq!(names(&live.join("packs")), files, "{ctx}: the files of packs/");
            st.close().unwrap();
            (live, is_less)
        };
        for mode in ["upgrade", "undo", "finalize", "purge"] {
            let from = if mode == "upgrade" { &base } else { &up };
            // How long the whole work takes.
            let t = dir.join("time");
            let mut whole = Duration::ZERO;
            for _ in 0..3 {
                cp(from, &t);
                whole = whole.max(child(&t, &go, mode, pieces, None).1);
                std::fs::remove_dir_all(&t).unwrap();
            }
            let n = match mode { "upgrade" => kills * 4 / 10, "purge" | "undo" | "finalize" => kills * 2 / 10, _ => 0 } / 2;
            for k in 0..n {
                let ctx = format!("pieces {pieces}, {mode}, kill {k}");
                let store = dir.join("store");
                cp(from, &store);
                let after = Duration::from_nanos((rng.next() % (whole.as_nanos() as u64 * 11 / 10)).max(1));
                let (killed, _) = child(&store, &go, mode, pieces, Some(after));
                let d = done.entry(mode.to_string()).or_default();
                d[0] += 1;
                d[1] += usize::from(killed);
                let (live, is_less) = holds(&format!("{ctx} after {after:?}"), &store);
                d[2] += usize::from(live != store);
                assert!(mode == "purge" || !is_less, "{ctx}: a trace is lost");
                if mode == "purge" {
                    // The purge is asked again: the text is in no file, and there is no way back to the old copy.
                    let st = Store::open(&store, log(pieces)).unwrap();
                    st.delete_trace("gone").unwrap();
                    st.commit().unwrap();
                    st.purge_deleted().unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    st.close().unwrap();
                    if k % 5 == 0 {
                        let (places, _) = found(&store, &[PLANTED[2], PLANTED[3]]);
                        assert!(places.is_empty(), "{ctx}: {places:#?}");
                    }
                    assert!(undo(&store, true).is_err(), "{ctx}: an undo after a purge");
                }
                // A second upgrade works (a store keeps one old copy: it is finalized first).
                if live != store {
                    finalize(&store).unwrap_or_else(|e| panic!("{ctx}: finalize: {e}"));
                }
                rebuild_same(&store, &log(pieces)).unwrap_or_else(|e| panic!("{ctx}: a second upgrade: {e}"));
                holds(&format!("{ctx}, upgraded again"), &store);
                if k % 3 == 0 {
                    undo(&store, true).unwrap_or_else(|e| panic!("{ctx}: undo: {e}"));
                    holds(&format!("{ctx}, upgraded again and undone"), &store);
                }
                std::fs::remove_dir_all(&store).unwrap();
            }
        }
    }
    println!("r2: [children, killed before their end, stores found in the new folder] by mode: {done:?}");
}

// ---------------------------------------------------------------------------------------------------------------- r3

#[test]
fn r3_random_stores_upgraded() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let first = env("REVIEW_SEED", 1);
    let (mut refused, mut carried, mut unpacked, mut wrong) = (Vec::new(), 0, 0, Vec::new());
    let n = env("REVIEW_FUZZ", 60);
    for seed in first..first + n {
        let got = std::panic::catch_unwind(|| one_random(seed as u64));
        match got {
            Ok(Ok((c, u))) => (carried, unpacked) = (carried + c, unpacked + u),
            Ok(Err(e)) => refused.push((seed, e)),
            Err(p) => wrong.push((seed, p.downcast_ref::<String>().cloned().unwrap_or_default().chars().take(400).collect::<String>())),
        }
        testing::UPGRADE_UNPACK.store(0, Relaxed);
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        testing::UPGRADE_PART_ROWS.set(0);
    }
    println!("r3: {n} random stores, {carried} spans carried, {unpacked} packs unpacked; refused {refused:#?}; wrong {wrong:#?}");
    assert!(refused.is_empty() && wrong.is_empty());
}

fn one_random(seed: u64) -> std::result::Result<(u64, u64), String> {
    let mut rng = Rng(seed * 7919 + 13);
    for _ in 0..5 {
        rng.next();
    }
    let pieces = rng.one_in(2);
    let cut = rng.one_in(2);
    let mut p = Pair::with(&format!("r3-{seed}"), log(pieces), None, cut);
    let mut nth = 0;
    let steps = 12 + rng.below(40);
    for _ in 0..steps {
        let known: Vec<(String, String)> = p.model.spans.keys().cloned().collect();
        match rng.below(16) {
            0..=4 => {
                nth += 1;
                let n = 1 + rng.below(6);
                let at = rng.below(6) as i64 * HOUR;
                let spans = rich(&mut rng, &format!("t{nth}"), n, at);
                for s in spans.chunks(1 + rng.below(3)) {
                    p.write(s.to_vec(), false);
                }
            }
            5..=9 if !known.is_empty() => {
                let k = &known[rng.below(known.len())];
                let c = &p.model.spans[k];
                let mut s = c[rng.below(c.len())].clone();
                match rng.below(8) {
                    0 => s.input = String::new(),
                    1 => s.output = String::new(),
                    2 => s.output = words(&mut rng, "o", 8),
                    3 => s.input = words(&mut rng, "i", 8),
                    4 => (s.input, s.output) = (words(&mut rng, "b", 5), words(&mut rng, "c", 5)),
                    5 => {
                        s.started_at += rng.below(3) as i64 - 1;
                        s.ended_at = s.ended_at.map(|e| e.max(s.started_at) + rng.below(3) as i64);
                    }
                    6 => s.parent_span_id = if s.parent_span_id.is_some() { None } else { Some("x".into()) },
                    _ => {}
                }
                let up = rng.one_in(3);
                p.write(vec![s], up);
            }
            10 if !known.is_empty() => {
                let t = known[rng.below(known.len())].0.clone();
                p.delete(&t);
            }
            11 | 12 => {
                let ids: Vec<String> = p.model.traces().into_iter().filter(|_| rng.one_in(2)).collect();
                if !ids.is_empty() {
                    p.publish(&ids);
                }
            }
            13 => {
                p.commit();
                match rng.below(3) {
                    0 => drop(p.packed().purge_deleted().unwrap()),
                    _ => drop(testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap()),
                }
            }
            14 if rng.one_in(3) => {
                let cutoff = rng.below(4) as i64 * HOUR;
                p.commit();
                for st in p.stores.as_ref().unwrap() {
                    st.drop_before(cutoff).unwrap();
                }
                for c in p.model.spans.values_mut() {
                    c.retain(|s| s.started_at >= cutoff);
                }
                p.model.spans.retain(|_, c| !c.is_empty());
            }
            15 if !known.is_empty() => {
                let t = known[rng.below(known.len())].0.clone();
                for st in p.stores.as_ref().unwrap() {
                    st.write_scores(vec![Score::new(&t, "q", 0.5, 7)]).unwrap();
                }
            }
            _ => {}
        }
        if rng.one_in(3) {
            p.commit();
        }
    }
    p.commit();
    let named = testing::packs(p.packed());
    let same = |p: &Pair, when: &str| {
        testing::pack_rule(p.packed()).unwrap_or_else(|e| panic!("seed {seed}, {when}: {e}"));
        same_reads(&format!("seed {seed}, pieces {pieces}, {when}"), &more_reads(p.packed(), &p.model), &more_reads(p.control(), &p.model));
        as_written(when, p.packed(), &p.model);
    };
    same(&p, "before");
    if rng.one_in(3) {
        testing::UPGRADE_UNPACK.store(rng.next(), Relaxed);
    }
    testing::UPGRADE_NO_LINKS.store(rng.one_in(4), Relaxed);
    let small = rng.one_in(2);
    let mut did = (0, 0);
    let next = named.iter().map(|n| n.0 + 1).max().unwrap_or(0);
    for turn in 0..2 {
        if rng.one_in(2) {
            // A tail that no commit holds is applied in the new folder. (`closed` closes with a commit.)
            nth += 1;
            let spans = rich(&mut rng, &format!("t{nth}"), 3, HOUR);
            p.write(spans, false);
        }
        let up = closed(&mut p, |dir, opts| {
            if small {
                testing::UPGRADE_PART_ROWS.set(4);
            }
            let up = rebuild_same(dir, &if small { Options { max_queued_bytes: 2_000, trace_cache_spans: 3, ..opts.clone() } } else { opts.clone() });
            testing::UPGRADE_PART_ROWS.set(0);
            up
        });
        up.map_err(|e| format!("turn {turn}: {e}"))?;
        did.0 += testing::UPGRADE_PACKS[3].load(Relaxed);
        did.1 += testing::UPGRADE_PACKS[2].load(Relaxed);
        same(&p, &format!("upgrade {turn}"));
        // The bytes: the named files and no other.
        let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
        let ro = Store::open(&p.dirs[0], Options { read_only: true, ..Default::default() }).unwrap();
        assert_eq!(ro.disk_bytes().unwrap(), folder_bytes(&live) + folder_bytes(&live.join("traces")) + std::fs::read_dir(live.join("packs")).map_or(0, |_| folder_bytes(&live.join("packs"))), "seed {seed}: disk_bytes");
        drop(ro);
        let ids: Vec<String> = p.model.traces().into_iter().filter(|_| rng.one_in(2)).collect();
        if !ids.is_empty() {
            let d = p.publish(&ids);
            if let Some(id) = d.pack {
                assert!(id >= next || p.model.spans.is_empty(), "seed {seed}: the id {id} was used before (next was {next})");
            }
            same(&p, "a pack after the upgrade");
        }
        if turn == 0 {
            if rng.one_in(2) {
                let model = p.model.clone();
                closed(&mut p, |dir, _| undo(dir, true)).map_err(|e| format!("undo: {e}"))?;
                p.model = model;
                same(&p, "undo");
            } else {
                closed(&mut p, |dir, _| finalize(dir)).map_err(|e| format!("finalize: {e}"))?;
            }
        }
    }
    Ok(did)
}

// ---------------------------------------------------------------------------------------------------------------- r4

fn mounted(at: &Path, mb: usize) -> bool {
    std::fs::create_dir_all(at).unwrap();
    std::process::Command::new("mount").args(["-t", "tmpfs", "-o", &format!("size={mb}m"), "tmpfs"]).arg(at).status().is_ok_and(|s| s.success())
}

struct Mount(PathBuf);
impl Drop for Mount {
    fn drop(&mut self) {
        let _ = std::process::Command::new("umount").arg("-l").arg(&self.0).status();
    }
}

/// `packs/` of the old folder is on another file system: `link` gives EXDEV, no test switch.
#[test]
fn r4_the_hard_link_fails_for_real() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let mut p = Pair::with(&format!("r4-link-{pieces}"), log(pieces), None, true);
        fill(&mut p, 51);
        let named = testing::packs(p.packed());
        let at = p.dirs[0].join("packs");
        let aside = p._dir.join("aside");
        let mut m = None;
        closed(&mut p, |dir, opts| {
            cp(&at, &aside);
            for f in names(&at) {
                std::fs::remove_file(at.join(f)).unwrap();
            }
            assert!(mounted(&at, 64), "the test needs a mount");
            m = Some(Mount(at.clone()));
            for f in names(&aside) {
                std::fs::copy(aside.join(&f), at.join(&f)).unwrap();
            }
            rebuild_same(dir, opts).unwrap_or_else(|e| panic!("pieces {pieces}: {e}"));
        });
        assert_eq!((testing::UPGRADE_PACKS[0].load(Relaxed), testing::UPGRADE_PACKS[1].load(Relaxed)), (0, 2), "copies, no links");
        assert_eq!(testing::packs(p.packed()), named);
        p.same("after an upgrade with copies");
        closed(&mut p, |dir, _| undo(dir, true)).unwrap();
        p.same("after the undo");
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        drop(m);
    }
}

/// The volume fills in the middle of the copy of a pack: the error says so, the new folder is gone, the store is the
/// source, and with room the upgrade works. Then the same for a backup.
#[test]
fn r4_a_full_disk_in_the_copy_of_a_pack() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let dir = Dir::new("r4-full");
    let vol = dir.join("vol");
    assert!(mounted(&vol, 48));
    let _m = Mount(vol.clone());
    testing::CUT_ALL.set(false);
    let store = vol.join("store");
    let opts = Options { min_free_bytes: Some(0), ..log(true) };
    let st = Store::open(&store, opts.clone()).unwrap();
    let mut model = Model::default();
    let mut rng = Rng(9);
    // About 3 MB of letters that do not pack.
    let mut ids = Vec::new();
    for t in 0..12 {
        let mut s = Span::new(format!("t{t}"), "s", "model_generation", t * 1000);
        s.input = (0..12_000).map(|_| format!("{:016x} ", rng.next())).collect();
        s.output = "short".into();
        put(&st, &mut model, vec![s], false);
        ids.push(format!("t{t}"));
    }
    st.commit().unwrap();
    let done = testing::publish_packs(&st, &ids, None).unwrap();
    st.purge_deleted().unwrap();
    let want = more_reads(&st, &model);
    st.close().unwrap();
    println!("r4: the pack has {} bytes", done.bytes);
    assert!(done.bytes > 1 << 20);
    let before = hashes(&store);
    // The room check sees much room (the test switch), the volume has half a pack.
    let fill = |leave: u64| {
        let (free, _) = magpiedb_free(&vol);
        std::fs::write(vol.join("filler"), vec![1u8; free.saturating_sub(leave) as usize]).unwrap();
    };
    fill(done.bytes / 2);
    testing::FREE_BYTES.set(Some(1 << 40));
    testing::UPGRADE_NO_LINKS.store(true, Relaxed);
    let e = rebuild_same(&store, &opts).unwrap_err().to_string();
    println!("r4: {e}");
    testing::FREE_BYTES.set(None);
    assert!(e.contains("DISK_FULL"), "{e}");
    same_files("a full disk", &hashes(&store), &before);
    assert!(names(&store).iter().all(|n| !n.starts_with("gen-")), "{:?}", names(&store));
    // With the true number the call says at its start that there is no room.
    let e = rebuild_same(&store, &opts).unwrap_err().to_string();
    assert!(e.contains("DISK_FULL"), "{e}");
    same_files("no room at the start", &hashes(&store), &before);
    // A backup onto the full volume.
    let e = magpiedb::backup(&store, vol.join("copy")).unwrap_err().to_string();
    assert!(e.contains("DISK_FULL"), "{e}");
    assert!(!vol.join("copy").exists());
    std::fs::remove_file(vol.join("filler")).unwrap();
    rebuild_same(&store, &opts).unwrap();
    testing::UPGRADE_NO_LINKS.store(false, Relaxed);
    let st = Store::open(&store, opts).unwrap();
    same_reads("with room again", &more_reads(&st, &model), &want);
    st.close().unwrap();
}

/// (free bytes, 0) of a volume, by `df`.
fn magpiedb_free(at: &Path) -> (u64, u64) {
    let out = std::process::Command::new("df").args(["-B1", "--output=avail"]).arg(at).output().unwrap();
    (String::from_utf8_lossy(&out.stdout).lines().nth(1).unwrap().trim().parse().unwrap(), 0)
}

// ---------------------------------------------------------------------------------------------------------------- r5

fn plain(trace: &str, id: &str, at: i64, end: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "tool_call", at);
    (s.ended_at, s.parent_span_id) = (Some(end), Some("p".into()));
    (s.input, s.output) = (input.into(), output.into());
    s
}

/// Three copies of one span id: the kept input comes from the first, the kept output from a tie of a packed and a
/// live copy. The kept texts of a carried span are found by the span id alone.
#[test]
fn r5_three_copies_of_one_span_id() {
    let _one = alone();
    let mut p = Pair::new("r5-three", false, false);
    p.write(vec![plain("t", "y", 100, 101, "zz the first copy", "")], false);
    p.write(vec![plain("t", "y", 200, 300, "aa packed", "the answer of the packed copy")], false);
    p.commit();
    p.publish(&["t".to_string()]);
    p.write(vec![plain("t", "y", 200, 300, "bb live", "the answer of the live copy")], false);
    p.commit();
    p.same("before");
    let up = closed(&mut p, |dir, opts| rebuild_same(dir, opts));
    println!("r5 three copies: {:?}", up.as_ref().map(|_| ()).map_err(|e| e.to_string()));
    up.unwrap();
    p.same("after");
}

/// A store that ever had a pack and has no live span: every trace deleted, or every span dropped by its age (the
/// store of a tenant that is quiet for longer than the retention). With and without a score that stays, with and
/// without pieces, and the same store with no pack ever (the control of the finding).
#[test]
fn r5_a_store_with_packs_and_no_live_span() {
    let _one = alone();
    let mut bad = Vec::new();
    for case in 0..16 {
        let (drop_all, score, pieces, packs) = (case & 1 != 0, case & 2 != 0, case & 4 != 0, case & 8 != 0);
        let ctx = format!("dropped by age {drop_all}, a score stays {score}, pieces {pieces}, had packs {packs}");
        let mut p = Pair::with("r5-none", log(pieces), None, true);
        if packs {
            fill(&mut p, 12);
        } else {
            traffic(&mut p, &mut Rng(12), "a", 6);
        }
        let old: Vec<u64> = testing::packs(p.packed()).iter().map(|n| n.0).collect();
        for st in p.stores.as_ref().unwrap() {
            if drop_all {
                st.drop_before(1000 * HOUR).unwrap();
            } else {
                for t in p.model.traces() {
                    st.delete_trace(&t).unwrap();
                }
            }
            if score {
                st.write_scores(vec![Score::new("alone", "q", 1.0, 2000 * HOUR)]).unwrap();
            }
        }
        p.model.spans.clear();
        p.commit();
        if let Err(e) = closed(&mut p, |dir, opts| rebuild_same(dir, opts)) {
            bad.push(format!("{ctx}: {}", e.to_string().split("the new generation").nth(1).unwrap_or("?")));
            continue;
        }
        p.same("after the upgrade");
        let spans = run(&mut Rng(3), "new", 4, HOUR);
        p.write(spans, false);
        p.commit();
        p.publish(&["new".to_string()]);
        println!("r5 no live span, {ctx}: packs before {old:?}, the first pack after {:?}", testing::packs(p.packed()).iter().map(|n| n.0).collect::<Vec<_>>());
        p.same("a new pack");
        closed(&mut p, |dir, _| undo(dir, true)).unwrap();
        testing::pack_rule(p.packed()).unwrap();
        assert_eq!(p.packed().span_count(), 0);
    }
    assert!(bad.is_empty(), "refused upgrades: {bad:#?}");
}

/// `Options::pack_after` is on in the options of the upgrade: the open that applies the tail starts the pack thread.
#[test]
fn r5_an_upgrade_with_the_pack_thread_on() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    for k in 0..12 {
        let mut p = Pair::with("r5-thread", log(k % 2 == 0), None, true);
        fill(&mut p, 200 + k);
        closed(&mut p, |dir, opts| rebuild_same(dir, &Options { pack_after: Some(Duration::ZERO), ..opts.clone() })).unwrap_or_else(|e| panic!("{k}: {e}"));
        p.same("after");
        closed(&mut p, |dir, _| undo(dir, false)).unwrap_or_else(|e| panic!("{k}: undo: {e}"));
        p.same("undone");
    }
}
