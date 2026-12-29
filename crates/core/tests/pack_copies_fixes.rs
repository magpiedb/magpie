//! The tests of the repairs after the review of gate 9a of the tight pack (review/pack-fixes-9a.md): the copies of
//! a store with packs in `crates/core`. Only in a build with the test format.
//!
//! The tests of the gate itself: `tests/pack_copies.rs`, `tests/pack_copies_stops.rs`, `tests/pack_copies_race.rs`.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of the support files: each test file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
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

// ------------------------------------------------------------------------------- 4. what no test asked

/// Closes both stores of the pair: their merges end, and no file changes any more.
fn close(p: &mut Pair) {
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
}

fn open(p: &mut Pair) {
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// What an upgrade flushes of the packs, in order: each COPY of a pack file, then the folder `packs/` of the new
/// generation (also with hard links: the names are new), all before the first file of the publish. A loss of power
/// cannot be made in a test, so the test asks for the flushes themselves.
#[test]
fn an_upgrade_flushes_the_copied_packs_and_their_folder() {
    let _one = alone();
    for links in [true, false] {
        let mut p = Pair::new(&format!("flush-{links}"), false, true);
        fill(&mut p, 51);
        let files: Vec<String> = testing::packs(p.packed()).iter().map(|n| n.2.clone()).collect();
        assert_eq!(files.len(), 2);
        testing::UPGRADE_NO_LINKS.store(!links, Relaxed);
        testing::UPGRADE_FLUSHED.with_borrow_mut(|f| *f = Some(vec![]));
        let done = closed(&mut p, |dir, opts| rebuild_same(dir, opts));
        let flushed = testing::UPGRADE_FLUSHED.with_borrow_mut(|f| f.take().unwrap());
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        done.unwrap();
        // First the store folder, for the name of the new generation.
        let mut want = vec![name_of(&p.dirs[0])];
        if !links {
            want.extend(files);
        }
        want.push("packs".into());
        assert_eq!(flushed[..want.len().min(flushed.len())], want, "hard links {links}: all that was flushed: {flushed:?}");
        assert!(flushed[want.len()..].contains(&"upgrade.json".to_string()), "hard links {links}: {flushed:?}");
    }
}

/// The room of the copies, to the byte: an upgrade whose volume makes no hard link needs the length of the packs
/// more than the same upgrade with links. With one byte less it is refused before the first copy, says so, and
/// changes nothing.
#[test]
fn an_upgrade_asks_for_the_room_of_the_packs_that_it_copies() {
    let _one = alone();
    let mut p = Pair::with("room", Options { min_free_bytes: Some(0), ..options(false) }, None, true);
    fill(&mut p, 51);
    let packs: u64 = testing::packs(p.packed()).iter().map(|n| n.3).sum();
    assert!(packs > 0);
    close(&mut p);
    let (dir, opts) = (p.dirs[0].clone(), p.opts[0].clone());
    let up = |free: u64, links: bool| {
        testing::UPGRADE_NO_LINKS.store(!links, Relaxed);
        testing::FREE_BYTES.set(Some(free));
        let done = rebuild_same(&dir, &opts);
        testing::FREE_BYTES.set(None);
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        done
    };
    // The need with links: 2 times the files of the source (the closed store has no tail and keeps no reserve).
    let report = up(1 << 40, true).unwrap();
    undo(&dir, false).unwrap();
    assert_eq!(report.tail_bytes, 0, "{report:?}");
    let need = 2 * report.source_bytes;
    let before = hashes(&dir);
    let refused = |free: u64, links: bool, words: &str| {
        let e = up(free, links).map(|r| r.steps).unwrap_err().to_string();
        assert!(e.contains("DISK_FULL") && e.contains(words), "{free} bytes free, hard links {links}: {e}");
        same_files("a refused upgrade", &hashes(&dir), &before);
        assert!(names(&dir).iter().all(|n| !n.starts_with("gen-")), "{:?}", names(&dir));
    };
    refused(need - 1, true, "on the volume of the store");
    refused(need, false, "the volume makes no hard link");
    refused(need + packs - 1, false, "the volume makes no hard link");
    up(need, true).unwrap();
    undo(&dir, false).unwrap();
    up(need + packs, false).unwrap();
    assert_eq!(testing::UPGRADE_PACKS[1].load(Relaxed), 2, "both packs were copied");
    open(&mut p);
    p.same("after the upgrade with copies");
}

/// One carried span goes over with another kept OUTPUT than its trace has: `verify` compares both kept texts.
#[test]
fn an_upgrade_refuses_a_wrong_kept_output() {
    let _one = alone();
    let mut p = Pair::new("wrong-output", true, true);
    fill(&mut p, 91);
    close(&mut p);
    let before = hashes(&p.dirs[0]);
    testing::UPGRADE_CHANGE.set(4);
    let done = rebuild_same(&p.dirs[0], &p.opts[0]);
    testing::UPGRADE_CHANGE.set(0);
    let e = done.map(|r| r.steps).unwrap_err().to_string();
    assert!(e.contains("does not keep the first characters") && e.contains("their texts differ"), "{e}");
    same_files("a refused upgrade", &hashes(&p.dirs[0]), &before);
    open(&mut p);
    p.same("after the refused upgrade");
}

/// A carried file of the right length whose footer is damaged stops the upgrade in its FIRST step: nothing else of
/// an upgrade reads a carried file, so without that look the new generation would name a pack that no reader opens.
#[test]
fn an_upgrade_stops_at_a_damaged_footer_before_it_writes() {
    let _one = alone();
    let mut p = Pair::new("footer", true, true);
    fill(&mut p, 95);
    let named = testing::packs(p.packed());
    close(&mut p);
    for (n, back) in [(0, 1), (0, 12), (1, 20), (1, 40)] {
        let file = p.dirs[0].join("packs").join(&named[n].2);
        let good = std::fs::read(&file).unwrap();
        let mut bad = good.clone();
        let at = bad.len() - back;
        bad[at] ^= 0x41;
        std::fs::write(&file, &bad).unwrap();
        let before = hashes(&p.dirs[0]);
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let done = rebuild_same(&p.dirs[0], &p.opts[0]);
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        let e = done.map(|r| r.steps).unwrap_err().to_string();
        assert!(e.contains(&named[n].2), "byte {back} from the end of pack {n}: the error names the file: {e}");
        assert_eq!(steps, ["inspect"], "byte {back} from the end of pack {n}: {e}");
        same_files("a refused upgrade", &hashes(&p.dirs[0]), &before);
        std::fs::write(&file, &good).unwrap();
    }
    rebuild_same(&p.dirs[0], &p.opts[0]).unwrap();
    open(&mut p);
    p.same("with the files as they were");
}

/// What a backup flushes of the packs, in order: each file, then the folder `packs/` of the copy, before the folder
/// of the copy itself.
#[test]
fn a_backup_flushes_the_packs_and_their_folder() {
    let _one = alone();
    let mut p = Pair::new("backup-flush", false, true);
    fill(&mut p, 31);
    let files: Vec<String> = testing::packs(p.packed()).iter().map(|n| n.2.clone()).collect();
    let to = p._dir.join("copy");
    testing::BACKUP_FLUSHED.with_borrow_mut(|f| *f = Some(vec![]));
    let done = p.packed().backup(&to);
    let flushed = testing::BACKUP_FLUSHED.with_borrow_mut(|f| f.take().unwrap());
    done.unwrap();
    let at = |name: &str| flushed.iter().position(|f| f == name).unwrap_or_else(|| panic!("{name} was not flushed: {flushed:?}"));
    let folder = at("packs");
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| at(f) < folder), "{flushed:?}");
    assert!(flushed[folder..].contains(&"copy".to_string()), "{flushed:?}");
}

/// A pack file that is there and cannot be opened (here: a link that names itself, which stops root too) ends the
/// backup before its first copy, with the name of the file. Only a file that is GONE means "read `meta.json` again".
#[cfg(unix)]
#[test]
fn a_backup_stops_at_a_pack_that_it_cannot_open() {
    let _one = alone();
    let mut p = Pair::new("backup-loop", false, true);
    fill(&mut p, 31);
    let named = testing::packs(p.packed());
    close(&mut p);
    let (file, aside) = (p.dirs[0].join("packs").join(&named[1].2), p._dir.join("aside"));
    std::fs::rename(&file, &aside).unwrap();
    std::os::unix::fs::symlink(&file, &file).unwrap();
    let to = p._dir.join("copy");
    testing::BACKUP_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
    let done = magpiedb::backup(&p.dirs[0], &to);
    let steps = testing::BACKUP_STEPS.with_borrow_mut(|s| s.take().unwrap());
    let e = done.map(|r| r.spans).unwrap_err().to_string();
    assert!(e.contains(&file.display().to_string()), "the error names the file of the store: {e}");
    assert!(!steps.iter().any(|s| s == "file"), "the backup copied files: {steps:?}");
    assert!(!to.exists(), "a part of a copy is left: {:?}", names(&to));
    std::fs::remove_file(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    magpiedb::backup(&p.dirs[0], &to).unwrap();
    open(&mut p);
    let copy = Store::open(&to, p.opts[0].clone()).unwrap();
    same_reads("the copy with the file back", &reads(&copy, &p.model), &reads(p.control(), &p.model));
}

// ------------------------------------------------------------------------------- 5. a payload that cannot be read

/// A commit whose payload cannot be read is an error of `files` and of `packs`: a list with no pack would be a copy
/// that lacks them, with no word of it.
#[test]
fn a_commit_whose_payload_cannot_be_read_gives_no_list() {
    let _one = alone();
    let mut p = Pair::new("payload", false, true);
    let last: std::sync::Arc<std::sync::Mutex<Option<CommitPoint>>> = Default::default();
    let keep = last.clone();
    p.packed().on_commit(move |cp| *keep.lock().unwrap() = Some(cp.clone())).unwrap();
    traffic(&mut p, &mut Rng(11), "a", 4);
    p.publish(&p.model.traces());
    p.packed().commit().unwrap();
    let cp = last.lock().unwrap().clone().expect("a commit");
    assert_eq!((cp.packs().unwrap().len(), cp.files().unwrap().iter().filter(|f| f.starts_with("packs")).count()), (1, 1));
    let meta: serde_json::Value = serde_json::from_slice(&cp.spans_meta).unwrap();
    let payload = meta["payload"].as_str().unwrap().to_string();
    assert!(payload.contains("\"packs\""), "{payload}");
    for bad in [payload[..payload.len() - 1].to_string(), payload.replace("\"packs\":[", "\"packs\":[7,"), "not a payload".into(), "{}".into()] {
        let mut meta = meta.clone();
        meta["payload"] = bad.clone().into();
        let wrong = CommitPoint { spans_meta: serde_json::to_vec(&meta).unwrap(), ..cp.clone() };
        assert!(wrong.packs().is_err() && wrong.files().is_err(), "the payload {bad:?} gave {:?}", wrong.packs());
    }
}
