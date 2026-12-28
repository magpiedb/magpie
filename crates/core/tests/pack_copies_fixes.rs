//! The tests of the repairs after the review of gate 9a of the tight pack (review/pack-fixes-9a.md): the copies of
//! a store with packs in `crates/core`. Only in a build with the test format.
//!
//! The tests of the gate itself: `tests/pack_copies.rs`, `tests/pack_copies_stops.rs`, `tests/pack_copies_race.rs`.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of the support files: each test file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackWhich};
use magpiedb::upgrade::{rebuild_same, undo};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_copies_support/common.rs");

fn log(pieces: bool) -> Options {
    Options { durability: Durability::Os, ..options(pieces) }
}

/// The ids of the packs that the store with packs names.
fn ids(p: &Pair) -> Vec<u64> {
    testing::packs(p.packed()).iter().map(|n| n.0).collect()
}

/// A new run in both stores, and a pack of it.
fn pack_a_new_run(p: &mut Pair, seed: u64) {
    let spans = run(&mut Rng(seed), "new", 4, HOUR);
    p.write(spans, false);
    p.publish(&["new".to_string()]);
}

// ------------------------------------------------------------------------------- 1. packs before, and no live span

/// A store that ever had a pack and has no live span upgrades: every trace deleted, or every span dropped by its age
/// (a tenant that is quiet for longer than its retention). With and without a score that stays, with and without
/// pieces; and the same stores with no pack ever. The next pack gets an id that no pack had.
#[test]
fn a_store_that_had_packs_and_has_no_live_span_upgrades() {
    let _one = alone();
    let mut bad = Vec::new();
    for case in 0..16 {
        let (drop_all, score, pieces, packs) = (case & 1 != 0, case & 2 != 0, case & 4 != 0, case & 8 != 0);
        let ctx = format!("dropped by age {drop_all}, a score stays {score}, pieces {pieces}, had packs {packs}");
        let mut p = Pair::with("no-live", log(pieces), None, true);
        if packs {
            fill(&mut p, 12);
        } else {
            traffic(&mut p, &mut Rng(12), "a", 6);
        }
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
        let next = if packs { 2 } else { 0 };
        if let Err(e) = closed(&mut p, |dir, opts| rebuild_same(dir, opts)) {
            bad.push(format!("{ctx}: {e}"));
            continue;
        }
        assert_eq!(ids(&p), Vec::<u64>::new(), "{ctx}: no pack is carried");
        p.same(&format!("{ctx}, after the upgrade"));
        pack_a_new_run(&mut p, 3);
        assert_eq!(ids(&p), vec![next], "{ctx}: the id of the next pack went over");
        p.same(&format!("{ctx}, a new pack"));
        closed(&mut p, |dir, _| undo(dir, true)).unwrap();
        testing::pack_rule(p.packed()).unwrap();
        assert_eq!(p.packed().span_count(), 0, "{ctx}: after the undo");
    }
    assert!(bad.is_empty(), "{} refused upgrades: {bad:#?}", bad.len());
}

/// The writes of the case below, the same in the store with packs and in the control: five runs, and the packs of
/// them. `last`: every span goes (and for `plain` a new run comes) in the commit that the child does not end.
fn make_none(st: &Store, pack: bool, m: &mut Model, mode: &str, last: impl Fn()) {
    let write = |m: &mut Model, spans: Vec<Span>| {
        st.write(spans.clone()).unwrap();
        for s in spans {
            m.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push(s);
        }
    };
    for t in 0..5 {
        write(m, run(&mut Rng(t), &format!("a{t}"), 5, t as i64 * HOUR));
    }
    st.commit().unwrap();
    let all = m.traces();
    if pack {
        testing::publish_packs(st, &all, Some(small_shape())).unwrap();
    }
    m.spans.clear();
    let gone = DeleteTraces::TraceIds(all);
    match mode {
        "drop" => {
            last();
            let _ = st.drop_before(1000 * HOUR);
        }
        "delete" => {
            last();
            let _ = st.delete_traces(&gone);
        }
        _ => {
            st.delete_traces(&gone).unwrap();
            st.commit().unwrap();
            write(m, run(&mut Rng(9), "late", 5, 9 * HOUR));
            last();
            let _ = st.commit();
        }
    }
}

/// The child: it runs only with its folder in the environment, and stops between the two commits of a commit.
#[test]
fn a_child_that_stops_between_its_two_commits() {
    let Ok(dir) = std::env::var("MAGPIE_FIXES_DIR") else { return };
    let mode = std::env::var("MAGPIE_FIXES_MODE").unwrap();
    testing::CUT_ALL.set(true);
    testing::PACK_THREAD[3].store(1, Relaxed);
    let st = Store::open(&dir, log(std::env::var("MAGPIE_FIXES_PIECES").unwrap() == "true")).unwrap();
    make_none(&st, true, &mut Model::default(), &mode, || {
        let stop = match mode.as_str() {
            "drop" => &testing::ABORT_IN_DROP,
            "delete" => &testing::ABORT_IN_DELETE,
            _ => &testing::ABORT_BETWEEN_COMMITS,
        };
        stop.store(true, Relaxed);
    });
    println!("the store did not stop between its two commits");
}

/// The same for a source that stopped between its two commits, where no span is left once the open repairs it: in
/// the drop of all, in the delete of all, and in the first commit after it.
#[test]
fn a_store_with_packs_that_stopped_between_two_commits_with_no_live_span_upgrades() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut bad = Vec::new();
    for pieces in [true, false] {
        for mode in ["drop", "delete", "plain"] {
            let ctx = format!("pieces {pieces}, {mode}");
            let dir = Dir::new(&format!("none-{mode}-{pieces}"));
            let crash = dir.join("crash");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["a_child_that_stops_between_its_two_commits", "--exact", "--test-threads=1", "--nocapture"])
                .envs([("MAGPIE_FIXES_DIR", crash.to_str().unwrap()), ("MAGPIE_FIXES_MODE", mode), ("MAGPIE_FIXES_PIECES", &pieces.to_string())])
                .output()
                .unwrap();
            assert!(!out.status.success(), "{ctx}: the child did not stop: {}", String::from_utf8_lossy(&out.stdout));
            testing::CUT_ALL.set(true);
            let mut model = Model::default();
            let control = Store::open(dir.join("control"), log(pieces)).unwrap();
            make_none(&control, false, &mut model, mode, || {});
            let report = match rebuild_same(&crash, &log(pieces)) {
                Ok(report) => report,
                Err(e) => {
                    bad.push(format!("{ctx}: {e}"));
                    continue;
                }
            };
            assert_eq!((report.apart.as_deref(), report.spans), (Some(mode), 0), "{ctx}: {report:?}");
            let st = Store::open(&crash, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the upgraded store does not open: {e}"));
            testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            same_reads(&ctx, &reads(&st, &model), &reads(&control, &model));
            as_written(&ctx, &st, &model);
            // The next pack does not take the id of the pack of before, and the purge removes what has no live row.
            for s in [&st, &control] {
                s.write(run(&mut Rng(3), "new", 4, HOUR)).unwrap();
                s.commit().unwrap();
            }
            for s in run(&mut Rng(3), "new", 4, HOUR) {
                model.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push(s);
            }
            testing::publish_packs(&st, &["new".to_string()], Some(small_shape())).unwrap();
            st.purge_deleted().unwrap();
            assert_eq!(testing::packs(&st).iter().map(|n| n.0).collect::<Vec<_>>(), vec![1], "{ctx}: the packs after a new one and a purge");
            same_reads(&format!("{ctx}, a new pack"), &reads(&st, &model), &reads(&control, &model));
        }
    }
    assert!(bad.is_empty(), "{} refused upgrades: {bad:#?}", bad.len());
}

// ------------------------------------------------------------------------------- 2. several copies of one span id

fn one(trace: &str, id: &str, [at, end]: [i64; 2], input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "tool_call", at);
    (s.ended_at, s.parent_span_id) = (Some(end), Some("p".into()));
    (s.input, s.output) = (input.into(), output.into());
    s
}

/// Three copies of one span id: the kept input is of the first copy, and the kept output is of a tie of two copies
/// with the same facts. The kept texts of a carried copy must be a pair that one copy has. Every choice of the
/// copies that are packed; each upgraded store reads as the control, with the previews.
#[test]
fn an_upgrade_with_three_copies_of_one_span_id() {
    let _one = alone();
    let (mut bad, mut read) = (Vec::new(), Vec::new());
    for packed in 0..=3 {
        for swap in [false, true] {
            let ctx = format!("the first {packed} copies are packed, the texts of the tie are changed round {swap}");
            let mut p = Pair::new("three", false, false);
            let (a, b) = (("aa made up", "the answer of copy a"), ("bb made up", "the answer of copy b"));
            let (second, third) = if swap { (b, a) } else { (a, b) };
            let copies = [
                one("t", "y", [100, 101], "zz the first copy", ""),
                one("t", "y", [200, 300], second.0, second.1),
                one("t", "y", [200, 300], third.0, third.1),
            ];
            // A trace next to it with one copy of each id: its kept texts still come from the summary, not a row.
            p.write(vec![one("u", "y", [100, 200], "one copy", "its answer")], false);
            for (i, c) in copies.into_iter().enumerate() {
                if i == packed {
                    p.publish(&if packed == 0 { vec!["u".to_string()] } else { vec!["t".to_string(), "u".to_string()] });
                }
                p.write(vec![c], false);
            }
            if packed == 3 {
                p.publish(&["t".to_string(), "u".to_string()]);
            }
            p.commit();
            p.same(&format!("{ctx}, before"));
            if let Err(e) = closed(&mut p, |dir, opts| rebuild_same(dir, opts)) {
                bad.push(format!("{ctx}: {e}"));
                continue;
            }
            let rows = testing::UPGRADE_PACKS[4].load(Relaxed);
            if rows != packed as u64 {
                read.push(format!("{ctx}: {rows}"));
            }
            p.same(&format!("{ctx}, after"));
        }
    }
    assert!(bad.is_empty(), "{} refused upgrades: {bad:#?}", bad.len());
    assert!(read.is_empty(), "only the copies of an id with several copies are read from their rows: {read:#?}");
}
