//! The tight pack, gate 9a: an upgrade in place of a store with packs that is STOPPED at each of its steps, and the
//! same for its undo and its finalize (ANU-157; docs/pack-design.md section 10; docs/agent-pack-copies.md). Only in
//! a build with the test format.
//!
//! A child process ends itself (`abort`, no clean-up) right after a step (`testing::UPGRADE_ABORT_AT`). The store
//! that it works on has two packs (one of generation 1 with emptied rows, one with a dead row), a replaced packed
//! span, a second copy of a packed span, and a TAIL: writes, a delete of a packed trace and a replace of a packed
//! span that only the write log holds. With pieces on and off.
//!
//! THE RULE at each stop: the store opens, every read is the read of the control (the same writes into a store
//! with no packs), rule I4 holds, `packs/` of the live folder has the named files and no other, and no folder of an
//! upgrade that did not finish is left. Then the upgrade is done (again), and undone: the same reads each time.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of the support files: each test file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackWhich};
use magpiedb::upgrade::{finalize, rebuild_same, undo};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_copies_support/common.rs");

fn log(pieces: bool) -> Options {
    Options { durability: Durability::Os, ..options(pieces) }
}

/// A run with all its spans in one hour.
fn in_hour(seed: u64, trace: &str, hour: i64) -> Vec<Span> {
    let mut spans = run(&mut Rng(seed), trace, 6, 0);
    for (i, s) in spans.iter_mut().enumerate() {
        s.started_at = hour * HOUR + i as i64 * 1000;
        s.ended_at = Some(s.started_at + 9);
    }
    spans
}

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

/// The writes of the case, the same in the store with packs (`pack`) and in the control. It ends with a tail that
/// no commit holds.
fn make(st: &Store, pack: bool, m: &mut Model) {
    let groups: [Vec<Vec<Span>>; 2] = [(0..6).map(|t| in_hour(10 + t, &format!("a{t}"), t as i64)).collect(), (0..4).map(|t| in_hour(30 + t, &format!("b{t}"), 20 + t as i64)).collect()];
    for runs in &groups {
        for spans in runs {
            put(st, m, spans.clone(), false);
        }
        st.commit().unwrap();
        if pack {
            let ids: Vec<String> = runs.iter().map(|r| r[0].trace_id.clone()).collect();
            let done = testing::publish_packs(st, &ids, Some(small_shape())).unwrap();
            assert_eq!(done.traces.len(), ids.len(), "every run of the group is packed");
        }
    }
    // A packed span replaced with another text, and a second copy of a packed span with the same start.
    let mut new = groups[0][0][1].clone();
    new.input = format!("{} and a made-up line more", new.input);
    put(st, m, vec![new], true);
    let mut copy = groups[1][0][2].clone();
    copy.output = "the second copy of this step".into();
    put(st, m, vec![copy], false);
    st.commit().unwrap();
    // Two deleted traces of the first pack, and that pack made again: generation 1, with rows that it holds empty.
    delete(st, m, "a1");
    delete(st, m, "a2");
    st.commit().unwrap();
    if pack {
        let again = testing::pack_again(st, PackWhich::EveryDead, Some(small_shape())).unwrap();
        assert!(again.again.contains(&(0, 1)) && again.rows_emptied > 0, "{again:?}");
    }
    // A deleted trace of the second pack: dead rows that still hold their text.
    delete(st, m, "b3");
    st.commit().unwrap();
    // THE TAIL, in the write log alone: a new run, a delete of a packed trace, a replace of a packed span.
    put(st, m, in_hour(50, "other", 30), false);
    delete(st, m, "a3");
    let mut new = groups[1][1][0].clone();
    new.output = "a new answer that only the log holds".into();
    put(st, m, vec![new], true);
}

/// The drop of the case `apart-drop`: it takes runs of the first pack and leaves others of it.
const CUTOFF: i64 = 4 * HOUR;
/// The delete of the case `apart-delete`: a run of each pack.
const GONE: [&str; 2] = ["a4", "b0"];

/// The child: it runs only with its folder in the environment.
#[test]
fn a_stop_child() {
    let Ok(dir) = std::env::var("MAGPIE_COPIES_DIR") else { return };
    let mode = std::env::var("MAGPIE_COPIES_MODE").unwrap();
    let step: u64 = std::env::var("MAGPIE_COPIES_STEP").unwrap().parse().unwrap();
    let pieces = std::env::var("MAGPIE_COPIES_PIECES").unwrap() == "true";
    testing::CUT_ALL.set(true);
    testing::PACK_THREAD[3].store(1, Relaxed);
    let out = match mode.as_str() {
        "make" => {
            let st = Store::open(&dir, log(pieces)).unwrap();
            make(&st, true, &mut Model::default());
            // No close and no commit: the tail stays in the log.
            std::process::abort();
        }
        "apart-plain" | "apart-drop" | "apart-delete" => {
            // The store stops BETWEEN the two commits of a commit: of the tail, of a drop, of a delete.
            let st = Store::open(&dir, log(pieces)).unwrap();
            make(&st, true, &mut Model::default());
            match mode.as_str() {
                "apart-plain" => {
                    testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
                    let _ = st.commit();
                }
                "apart-drop" => {
                    st.commit().unwrap();
                    testing::ABORT_IN_DROP.store(true, Relaxed);
                    let _ = st.drop_before(CUTOFF);
                }
                _ => {
                    st.commit().unwrap();
                    testing::ABORT_IN_DELETE.store(true, Relaxed);
                    let _ = st.delete_traces(&DeleteTraces::TraceIds(GONE.iter().map(|t| t.to_string()).collect()));
                }
            }
            "the store did not stop between its two commits".to_string()
        }
        "upgrade" => {
            testing::UPGRADE_ABORT_AT.store(step, Relaxed);
            format!("{:?}", rebuild_same(&dir, &log(pieces)))
        }
        "undo" => {
            testing::UPGRADE_ABORT_AT.store(step, Relaxed);
            format!("{:?}", undo(&dir, true))
        }
        _ => {
            testing::UPGRADE_ABORT_AT.store(step, Relaxed);
            format!("{:?}", finalize(&dir))
        }
    };
    // Not reached: the parent sees a child that ended well, and fails.
    println!("the work ended with {out} and the process did not stop at step {step}");
}

fn child(dir: &Path, mode: &str, step: u64, pieces: bool) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_stop_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_COPIES_DIR", dir)
        .env("MAGPIE_COPIES_MODE", mode)
        .env("MAGPIE_COPIES_STEP", step.to_string())
        .env("MAGPIE_COPIES_PIECES", pieces.to_string())
        .output()
        .unwrap();
    assert!(!out.status.success(), "pieces {pieces}, {mode} at step {step}: the child did not stop: {}", String::from_utf8_lossy(&out.stdout));
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        match e.file_type().unwrap().is_dir() {
            true => copy_folder(&e.path(), &to.join(e.file_name())),
            false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

/// The names of the steps of one call, made in this process on a copy of the store.
fn steps_of(base: &Path, to: &Path, call: impl FnOnce(&Path)) -> Vec<String> {
    copy_folder(base, to);
    testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(Vec::new()));
    call(to);
    testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap())
}

struct Case<'a> {
    pieces: bool,
    model: &'a Model,
    want: &'a [(String, String)],
}

impl Case<'_> {
    /// THE RULE: the store opens and reads as the control. Returns the folder of its live files.
    fn holds(&self, ctx: &str, dir: &Path) -> PathBuf {
        let st = Store::open(dir, log(self.pieces)).unwrap_or_else(|e| panic!("{ctx}: the store does not open: {e}"));
        let live = magpiedb::internals::live_folder(dir).unwrap();
        let named = testing::packs(&st);
        assert_eq!(named.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(0, 1), (1, 0)], "{ctx}: the packs of the commit");
        assert_eq!(names(&live.join("packs")), named.iter().map(|n| n.2.clone()).collect::<Vec<_>>(), "{ctx}: the files of packs/ in the live folder");
        // No folder of an upgrade that did not finish: only the live generation, and an older one (the old copy).
        let live_gen = live.file_name().unwrap().to_string_lossy().to_string();
        for gen in names(dir).into_iter().filter(|n| n.starts_with("gen-")) {
            assert!(live != dir && gen <= live_gen, "{ctx}: the folder {gen} is left (the live folder is {})", live.display());
        }
        let rule = testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
        assert!(rule.packed > 0, "{ctx}: {rule:?}");
        assert_eq!(st.count(&Filter::default()).unwrap(), self.model.spans.values().map(|c| c.len() as u64).sum::<u64>(), "{ctx}: every accepted write once");
        same_reads(ctx, &reads(&st, self.model), self.want);
        as_written(ctx, &st, self.model);
        st.close().unwrap();
        live
    }
}

#[test]
fn an_upgrade_with_packs_that_is_stopped_at_each_of_its_steps() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let (mut stops, mut carried) = (0, 0);
    for pieces in [true, false] {
        let dir = Dir::new(&format!("copies-stops-{pieces}"));
        testing::CUT_ALL.set(true);
        // The control: the same writes and no pack.
        let mut model = Model::default();
        let control = Store::open(dir.join("control"), log(pieces)).unwrap();
        make(&control, false, &mut model);
        control.commit().unwrap();
        let want = reads(&control, &model);
        let case = Case { pieces, model: &model, want: &want };
        // The store with packs and a tail, as a child left it: each stop starts from a copy of it.
        let base = dir.join("base");
        child(&base, "make", 0, pieces);
        assert!(std::fs::read_dir(base.join("wal")).unwrap().count() > 0, "the store has a write log");

        // 1. THE UPGRADE.
        let names_up = steps_of(&base, &dir.join("steps-upgrade"), |d| drop(rebuild_same(d, &log(pieces)).unwrap()));
        let carry = names_up.iter().position(|n| n == "carry-packs").expect("the upgrade of a store with packs has the step `carry-packs`");
        let published = names_up.iter().position(|n| n == "publish-rename-record").unwrap();
        assert!(carry < names_up.iter().position(|n| n == "build").unwrap(), "{names_up:?}");
        carried += testing::UPGRADE_PACKS[3].load(Relaxed);
        assert_eq!((testing::UPGRADE_PACKS[0].load(Relaxed), testing::UPGRADE_PACKS[5].load(Relaxed)), (2, 0), "two packs carried by a link, and no frame unpacked");
        case.holds(&format!("pieces {pieces}, the whole upgrade"), &dir.join("steps-upgrade"));
        for (i, name) in names_up.iter().enumerate() {
            let ctx = format!("pieces {pieces}, the upgrade stopped after step {} ({name})", i + 1);
            let store = dir.join(&format!("up-{i}"));
            copy_folder(&base, &store);
            child(&store, "upgrade", i as u64 + 1, pieces);
            stops += 1;
            // What the stop left, before any open: a new folder with the linked packs from the step on.
            if i >= carry && i < published {
                assert_eq!(names(&store.join("gen-0000000002").join("packs")).len(), 2, "{ctx}: the new folder has the two packs");
            }
            let live = case.holds(&ctx, &store);
            assert_eq!(live != store, i >= published, "{ctx}: the store is the new folder from the rename of the record on");
            if live == store {
                // The store is the source. The upgrade is done again, from its start.
                let report = rebuild_same(&store, &log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the upgrade after the stop failed: {e}"));
                assert!(report.steps.contains(&"carry-packs".to_string()), "{ctx}");
                let live = case.holds(&format!("{ctx}, then the whole upgrade"), &store);
                assert_ne!(live, store, "{ctx}");
            }
            // UNDO: the old folder again, with its packs. No write came after the upgrade: nothing is lost.
            let back = undo(&store, false).unwrap_or_else(|e| panic!("{ctx}: the undo failed: {e}"));
            assert_eq!(back.writes_lost, 0, "{ctx}");
            assert_eq!(case.holds(&format!("{ctx}, then the undo"), &store), store, "{ctx}: the store is the old folder after the undo");
            let _ = std::fs::remove_dir_all(&store);
        }

        // 2. THE UNDO, stopped at each step.
        let upgraded = dir.join("upgraded");
        copy_folder(&base, &upgraded);
        rebuild_same(&upgraded, &log(pieces)).unwrap();
        let names_undo = steps_of(&upgraded, &dir.join("steps-undo"), |d| drop(undo(d, true).unwrap()));
        assert!(names_undo.contains(&"undo-remove-generation".to_string()), "{names_undo:?}");
        for (i, name) in names_undo.iter().enumerate() {
            let ctx = format!("pieces {pieces}, the undo stopped after step {} ({name})", i + 1);
            let store = dir.join(&format!("undo-{i}"));
            copy_folder(&upgraded, &store);
            child(&store, "undo", i as u64 + 1, pieces);
            stops += 1;
            let live = case.holds(&ctx, &store);
            if live != store {
                // The record still names the new folder: the undo is done again.
                undo(&store, true).unwrap_or_else(|e| panic!("{ctx}: the undo after the stop failed: {e}"));
            }
            assert_eq!(case.holds(&format!("{ctx}, undone"), &store), store, "{ctx}");
            assert!(names(&store).iter().all(|n| !n.starts_with("gen-")), "{ctx}: {:?}", names(&store));
            // And the store upgrades again.
            rebuild_same(&store, &log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the upgrade after the undo failed: {e}"));
            case.holds(&format!("{ctx}, upgraded again"), &store);
            let _ = std::fs::remove_dir_all(&store);
        }

        // 3. THE FINALIZE, stopped at each step: the old copy goes, with its packs, and the new folder keeps its own.
        let names_fin = steps_of(&upgraded, &dir.join("steps-finalize"), |d| drop(finalize(d).unwrap()));
        assert!(names_fin.contains(&"finalize-remove-old-files".to_string()), "{names_fin:?}");
        for (i, name) in names_fin.iter().enumerate() {
            let ctx = format!("pieces {pieces}, the finalize stopped after step {} ({name})", i + 1);
            let store = dir.join(&format!("fin-{i}"));
            copy_folder(&upgraded, &store);
            child(&store, "finalize", i as u64 + 1, pieces);
            stops += 1;
            assert_ne!(case.holds(&ctx, &store), store, "{ctx}");
            finalize(&store).unwrap_or_else(|e| panic!("{ctx}: the finalize after the stop failed: {e}"));
            assert!(!store.join("packs").exists() && !store.join("meta.json").exists() && !store.join("traces").exists(), "{ctx}: a part of the old copy is left: {:?}", names(&store));
            assert_ne!(case.holds(&format!("{ctx}, finalized"), &store), store, "{ctx}");
            let _ = std::fs::remove_dir_all(&store);
        }
    }
    println!("pack_copies_stops: {stops} stops; {carried} packed spans carried by the two whole upgrades");
    assert!(stops >= 40 && carried > 0);
}

/// A source that stopped between the two commits of a commit (a plain one, a drop, a delete), with packs: the
/// summaries of such a source are not those of its spans, so the upgrade takes the first characters of a carried
/// span from its row. The upgraded store reads as the control, and as a plain open of a copy of the same folder.
#[test]
fn an_upgrade_of_a_store_with_packs_that_stopped_between_its_two_commits() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        for case in ["apart-plain", "apart-drop", "apart-delete"] {
            let ctx = format!("pieces {pieces}, {case}");
            let dir = Dir::new(&format!("copies-{case}-{pieces}"));
            testing::CUT_ALL.set(true);
            let mut model = Model::default();
            let control = Store::open(dir.join("control"), log(pieces)).unwrap();
            make(&control, false, &mut model);
            control.commit().unwrap();
            match case {
                "apart-drop" => {
                    control.drop_before(CUTOFF).unwrap();
                    model.spans.retain(|_, copies| copies[0].started_at >= CUTOFF);
                }
                "apart-delete" => {
                    control.delete_traces(&DeleteTraces::TraceIds(GONE.iter().map(|t| t.to_string()).collect())).unwrap();
                    model.spans.retain(|k, _| !GONE.contains(&k.0.as_str()));
                }
                _ => {}
            }
            control.commit().unwrap();
            let want = reads(&control, &model);
            let (crash, opened) = (dir.join("crash"), dir.join("opened"));
            child(&crash, case, 0, pieces);
            copy_folder(&crash, &opened);
            // A plain open of the folder repairs it: the reads of the control.
            let st = Store::open(&opened, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the folder does not open: {e}"));
            testing::pack_rule(&st).unwrap();
            same_reads(&format!("{ctx}: a plain open"), &reads(&st, &model), &want);
            st.close().unwrap();
            // The upgrade of the folder as the stop left it.
            let report = rebuild_same(&crash, &log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the upgrade failed: {e}"));
            assert_eq!(report.apart.as_deref(), Some(case.trim_start_matches("apart-")), "{ctx}: {report:?}");
            let did: Vec<u64> = testing::UPGRADE_PACKS.iter().map(|n| n.load(Relaxed)).collect();
            assert!(did[0] >= 1 && did[3] > 0 && did[4] > 0, "{ctx}: packs carried, packed spans carried, previews from a row: {did:?}");
            let st = Store::open(&crash, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the upgraded store does not open: {e}"));
            let rule = testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            assert!(rule.packed > 0, "{ctx}: {rule:?}");
            same_reads(&format!("{ctx}: the upgraded store"), &reads(&st, &model), &want);
            as_written(&ctx, &st, &model);
            st.close().unwrap();
            // The undo gives the folder of the stop back, and a plain open of it reads the same.
            undo(&crash, true).unwrap_or_else(|e| panic!("{ctx}: the undo failed: {e}"));
            let st = Store::open(&crash, log(pieces)).unwrap();
            same_reads(&format!("{ctx}: after the undo"), &reads(&st, &model), &want);
        }
    }
}
