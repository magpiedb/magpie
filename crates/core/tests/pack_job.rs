//! The tight pack, gate 5: the job and the publish (ANU-157; docs/pack-design.md sections 5, 6, 9, 11 and 13;
//! docs/agent-pack-job.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_job`
//!
//! THE RULE OF THESE TESTS: a control store gets the same writes and never a pack. After a pack JOB
//! (`testing::pack_now`: candidates, the watch of the writer, the file, the ready segment, the check, the swap) every
//! read that gives a text is the same in both, byte for byte. The stop rule of the gate is one lost text.
//!
//! One test for each step of the table of 6.2 (`step_01_` to `step_15_`), then the touched rule, the old delete of
//! 5.4, the clean-up at the open, the status. The stops of the process: `tests/pack_job_stops.rs`. The races with
//! the thread of the jobs: `tests/pack_job_race.rs`.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

include!("pack_job_support/common.rs");

/// The plan of a test: every trace is old enough, no quiet time, no least size, small frames.
fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn plan_of(traces: &[&str]) -> PackPlan {
    PackPlan { traces: Some(traces.iter().map(|t| t.to_string()).collect()), ..plan() }
}

/// One job on the store with packs. Everything is committed first in both stores.
fn pack(p: &Pair, plan: &PackPlan) -> PackOutcome {
    p.commit();
    testing::pack_now(p.packed(), plan, None).unwrap()
}

fn done(out: PackOutcome) -> testing::Published {
    match out {
        PackOutcome::Done(done) => done,
        other => panic!("the job did not publish: {other:?}"),
    }
}

fn pack_folder(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")
}

/// The names in `packs/`. No folder: none.
fn pack_files(p: &Pair) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(pack_folder(p)).map_or(Vec::new(), |d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect());
    names.sort();
    names
}

/// Only the files that the commit names are in `packs/`: no file of a job that did not publish, no temporary file.
fn only_named_files(when: &str, p: &Pair) {
    let mut named: Vec<String> = testing::packs(p.packed()).into_iter().map(|n| n.2).collect();
    named.sort();
    assert_eq!(pack_files(p), named, "{when}: the files of packs/ and the packs of the commit");
}

/// 6 runs of 8 steps with texts that grow, committed, not packed.
fn six(tag: &str, pieces: bool) -> Pair {
    let mut p = Pair::new(tag, pieces, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    p
}

/// The same, with all six traces in one pack.
fn six_packed(tag: &str, pieces: bool) -> (Pair, testing::Published) {
    let p = six(tag, pieces);
    let made = done(pack(&p, &plan()));
    assert_eq!(made.traces.len(), 6);
    (p, made)
}

/// What a drop by time leaves in the model: every copy of a span that started at the cutoff or later.
fn dropped(model: &mut Model, cutoff: i64) {
    for copies in model.spans.values_mut() {
        copies.retain(|c| c.started_at >= cutoff);
    }
    model.spans.retain(|_, copies| !copies.is_empty());
}

/// The traces of the model whose every span started before the cutoff, the oldest first.
fn old_traces(model: &Model, cutoff: i64) -> Vec<String> {
    let mut times: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for ((t, _), copies) in &model.spans {
        for c in copies {
            let e = times.entry(t.clone()).or_insert((i64::MAX, i64::MIN));
            *e = (e.0.min(c.started_at), e.1.max(c.started_at));
        }
    }
    let mut old: Vec<(i64, String)> = times.into_iter().filter(|(_, (_, last))| *last < cutoff).map(|(t, (first, _))| (first, t)).collect();
    old.sort();
    old.into_iter().map(|(_, t)| t).collect()
}

fn span_of(p: &Pair, t: &str, i: usize) -> Span {
    p.model.spans[&(t.to_string(), format!("{t}-s{i:02}"))][0].clone()
}

// ---------------------------------------------------------------------------------------------------------------
// The table of 6.2, one test for each step.
// ---------------------------------------------------------------------------------------------------------------

/// Step 1: the job reads ASSEMBLED texts. A store with pieces (every text cut, later spans hold pointers) and the
/// same store without: the two pack files have the same bytes, so the same bytes in their frames.
#[test]
fn step_01_a_store_with_pieces_and_one_without_make_the_same_pack() {
    let mut files = Vec::new();
    for pieces in [true, false] {
        let mut p = Pair::new(&format!("step01-{pieces}"), pieces, true);
        let mut rng = Rng(5);
        for t in 0..5 {
            // Each span has a start of its own: the order of the rows of a trace is then the same in both stores.
            let mut spans = run(&mut rng, &format!("t{t}"), 9, t as i64 * HOUR);
            for (i, s) in spans.iter_mut().enumerate() {
                s.started_at = t as i64 * HOUR + i as i64 * 10;
            }
            for s in spans {
                p.write(vec![s], false);
                p.commit(); // step by step: with pieces a later span points to the pieces of an earlier one
            }
        }
        if pieces {
            let pointers: usize = testing::pieces_of(p.packed()).unwrap().iter().map(|s| s.pointers.len()).sum();
            assert!(pointers > 50, "the store with pieces must have pointers for the job to follow: {pointers}");
        }
        let made = done(pack(&p, &plan()));
        assert_eq!(made.traces.len(), 5);
        p.same("after the job");
        files.push(std::fs::read(pack_folder(&p).join(&made.file)).unwrap());
    }
    // The name of a file is random, its bytes are not: the id and the generation are 0 in both.
    assert_eq!(files[0].len(), files[1].len(), "the two packs");
    assert!(files[0] == files[1], "a pack made from pieces and a pack made from whole texts differ in their bytes");
    let pack = magpiedb::internals::pack::read::Pack::open(Box::new(std::io::Cursor::new(files[0].clone()).into_inner()), 0, 0);
    assert!(pack.is_ok_and(|p| p.frames().len() > 5), "the pack has many frames");
}

/// Step 2: a piece with no live owner is an error of its trace. The trace stays live, the job goes on with the
/// others, the status shows the error. Never a shorter row.
#[test]
fn step_02_a_trace_with_a_piece_that_has_no_live_owner_stays_live() {
    let dir = Dir::new("step02");
    let st = Store::open(dir.join("s"), options(true)).unwrap();
    let mut rng = Rng(3);
    st.write(run(&mut rng, "good", 6, 0)).unwrap();
    // A span whose input is one pointer to a piece that no span owns: made by hand.
    let mut bad = Span::new("bad", "bad-s00", "model_generation", 5);
    (bad.input, bad.output) = ("these words are of a piece that nobody owns".into(), "an output".into());
    testing::BY_HAND.with_borrow_mut(|m| {
        m.entry(("bad".to_string(), "bad-s00".to_string())).or_default().push_back([Some(testing::HandText { first: 0, pieces: vec![testing::HandPiece::Pointer(900_000, bad.input.len())] }), None]);
    });
    let mut fine = Span::new("bad", "bad-s01", "tool_call", 6);
    (fine.input, fine.output) = ("a span of the same trace that reads well".into(), "ok".into());
    st.write(vec![bad, fine]).unwrap();
    st.commit().unwrap();
    let before = st.get_span("bad", "bad-s00").map(|_| ()).unwrap_err().to_string();
    assert!(before.contains("no live owner"), "the fault made by hand: {before}");

    let made = match testing::pack_now(&st, &plan(), None).unwrap() {
        PackOutcome::Done(made) => made,
        other => panic!("{other:?}"),
    };
    assert_eq!(made.traces, vec!["good".to_string()], "the job went on with the other trace");
    assert_eq!(made.unread.len(), 1);
    assert!(made.unread[0].0 == "bad" && made.unread[0].1.contains("no live owner"), "{:?}", made.unread);
    let rule = testing::pack_rule(&st).unwrap();
    assert_eq!((rule.packed, rule.documents), (6, 8), "no document of the trace with the fault is packed");
    let status = testing::pack_status(&st).unwrap();
    assert_eq!((status.traces_unread, status.jobs_done), (1, 1));
    assert!(status.last_error.as_ref().is_some_and(|e| e.contains("bad") && e.contains("no live owner")), "{:?}", status.last_error);
    // The read of the span is the error of before, and the span that reads well still does.
    assert_eq!(st.get_span("bad", "bad-s00").map(|_| ()).unwrap_err().to_string(), before);
    assert_eq!(st.get_span("bad", "bad-s01").unwrap().unwrap().input, "a span of the same trace that reads well");
    // The next job does not read the trace again while it has the same documents.
    match testing::pack_now(&st, &plan(), None).unwrap() {
        PackOutcome::Nothing(why, made) => assert!(why.contains("no trace is a candidate") && made.unread.is_empty(), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// Step 3: ALL live documents of a trace go in ONE commit, so each pointer goes together with its owner. After the
/// swap no document of a packed trace is live and not packed, and every text reads.
#[test]
fn step_03_every_document_of_a_trace_goes_in_one_commit() {
    for pieces in [true, false] {
        let p = six(&format!("step03-{pieces}"), pieces);
        let commits_before = testing::pack_swaps(p.packed());
        let made = done(pack(&p, &plan_of(&["t1", "t3", "t4"])));
        assert_eq!(made.traces, vec!["t1".to_string(), "t3".to_string(), "t4".to_string()]);
        assert_eq!(testing::pack_swaps(p.packed())[0], commits_before[0] + 1, "one publish");
        let rule = p.same("after the swap");
        assert_eq!((rule.packed, rule.documents, rule.dead_rows), (24, 48, 0));
        // Each document of a packed trace is packed; each live pointer of the other traces has its owner (the reads).
        let live: BTreeSet<String> = testing::pieces_of(p.packed()).unwrap().into_iter().filter(|s| !s.texts[0].values.is_empty() || !s.texts[1].values.is_empty() || !s.pointers.is_empty()).map(|s| s.trace_id).collect();
        for t in &made.traces {
            assert!(!live.contains(t), "trace {t} is packed and a document of it still has a text or a pointer");
        }
        only_named_files("after the swap", &p);
    }
}

/// Step 4: a write between the snapshot of the job and the swap. A new span can point to a piece of a candidate, and
/// after the swap that text would be gone. So the touch cancels the job, and all texts are right.
#[test]
fn step_04_a_write_after_the_snapshot_cancels_the_job() {
    for at_step in [10, 1, 2, 12] {
        let mut p = six(&format!("step04-{at_step}"), true);
        p.commit();
        // A span with the prompt of a span of t2, written while the job runs.
        let mut again = span_of(&p, "t2", 6);
        again.span_id = "t2-again".into();
        again.started_at += 1;
        let (packed, control) = (p.packed(), p.control());
        let mut write = |step: u64| {
            if step == at_step {
                for st in [packed, control] {
                    st.write(vec![again.clone()]).unwrap();
                }
            }
        };
        let out = testing::pack_now(packed, &plan(), Some(&mut write)).unwrap();
        match &out {
            PackOutcome::Cancelled(why) => assert!(why.contains("a write to trace \"t2\""), "step {at_step}: {why}"),
            other => panic!("step {at_step}: the job was not cancelled: {other:?}"),
        }
        p.model.spans.entry(("t2".into(), "t2-again".into())).or_default().push(again.clone());
        p.commit();
        let rule = p.same("after the cancelled job");
        assert_eq!((rule.packed, rule.packs), (0, 0), "step {at_step}: nothing is packed");
        only_named_files("after the cancelled job", &p);
        let status = testing::pack_status(p.packed()).unwrap();
        assert_eq!((status.jobs_cancelled, status.jobs_done), (1, 0));
        // The next job packs the trace with its new span.
        let made = done(pack(&p, &plan()));
        assert_eq!(made.rows, 49);
        p.same("after the next job");
    }
}

/// Step 5: right after the swap the writer knows nothing of the packed traces. A span with the old prompt, written
/// at once with no commit and no reopen between, owns its text: a pointer into a pack would be a lost text.
#[test]
fn step_05_a_span_with_the_old_prompt_right_after_the_swap_owns_its_text() {
    let (mut p, _) = six_packed("step05", true);
    let highest = |p: &Pair| testing::pieces_of(p.packed()).unwrap().iter().flat_map(|s| s.texts.iter().flat_map(|t| t.own.clone())).max();
    assert_eq!(highest(&p), None, "no document owns a piece after the swap of every trace");
    for t in ["t0", "t4"] {
        let mut again = span_of(&p, t, 6);
        again.span_id = format!("{t}-again");
        again.started_at += 1;
        p.write(vec![again], false);
    }
    p.commit();
    let pieces = testing::pieces_of(p.packed()).unwrap();
    for t in ["t0", "t4"] {
        let again = pieces.iter().find(|s| s.span_id == format!("{t}-again")).unwrap();
        assert!(again.pointers.is_empty() && !again.texts[0].own.is_empty(), "the span with the old prompt of {t} must own every piece of its text: {again:?}");
    }
    p.same("spans with the old prompt right after the swap");
    p.reopen();
    p.same("the same after a reopen");
}

/// Step 6: a late span of a packed trace, with a new process between. The writer loads the table of the trace from
/// the last commit, and a packed document adds nothing to it: the late span owns all its pieces, with new numbers.
/// A second late span points to the first late one, never to a number of before the swap.
#[test]
fn step_06_a_late_span_after_a_reopen_owns_its_pieces_and_the_next_one_points_to_it() {
    let mut p = six("step06", true);
    p.commit();
    let before: u64 = testing::pieces_of(p.packed()).unwrap().iter().flat_map(|s| s.texts.iter().flat_map(|t| t.own.clone())).max().expect("the store has pieces");
    done(pack(&p, &plan()));
    p.reopen();
    let mut first = span_of(&p, "t3", 7);
    first.span_id = "t3-late1".into();
    first.started_at += 1;
    p.write(vec![first.clone()], false);
    p.commit();
    let mut second = first;
    second.span_id = "t3-late2".into();
    second.started_at += 1;
    p.write(vec![second], false);
    p.commit();
    let pieces = testing::pieces_of(p.packed()).unwrap();
    let of = |id: &str| pieces.iter().find(|s| s.span_id == id).unwrap();
    let (one, two) = (of("t3-late1"), of("t3-late2"));
    let own: BTreeSet<u64> = one.texts.iter().flat_map(|t| t.own.clone()).collect();
    assert!(one.pointers.is_empty() && !own.is_empty(), "the first late span owns its pieces: {one:?}");
    assert!(own.iter().all(|n| *n > before), "its pieces have new numbers: {own:?}, and {before} was the highest before the swap");
    assert!(!two.pointers.is_empty(), "the second late span shares with the first: {two:?}");
    assert!(two.pointers.iter().all(|n| own.contains(n)), "the second late span points only to pieces of the first late one: {:?} of {own:?}", two.pointers);
    p.same("two late spans of a packed trace");
    p.reopen();
    p.same("the same after a reopen");
}

/// Step 7: `upsert` of a packed span, with the same text, with another text, with none. The old document is deleted,
/// the new one is live and owns its text, the old row is dead.
#[test]
fn step_07_a_packed_span_that_is_replaced() {
    for pieces in [true, false] {
        let (mut p, _) = six_packed(&format!("step07-{pieces}"), pieces);
        let same = span_of(&p, "t1", 4);
        let mut other = span_of(&p, "t2", 5);
        other.input = format!("{} and more words at its end", other.input);
        let mut none = span_of(&p, "t3", 6);
        (none.input, none.output) = (String::new(), String::new());
        p.write(vec![same, other, none], true);
        p.commit();
        let rule = p.same("after the replaced spans");
        assert_eq!((rule.dead_rows, rule.packed, rule.documents), (3, 45, 48));
        let status = testing::pack_status(p.packed()).unwrap();
        assert_eq!((status.rows, status.rows_live, status.rows_dead), (48, 45, 3));
        p.reopen();
        p.same("the replaced spans after a reopen");
        // The traces with a live span are candidates again, by the same rule: their live spans go into a later pack,
        // and the old rows stay dead in the old pack (5.1).
        let made = done(pack(&p, &plan()));
        assert_eq!((made.rows, made.traces.len()), (3, 3));
        let rule = p.same("after the second pack");
        assert_eq!((rule.dead_rows, rule.packed, rule.packs), (3, 48, 2));
    }
}

/// Step 8: an hour is written again (a rebuild) in an hour with packed and live spans. The packed documents are the
/// same as before.
#[test]
fn step_08_a_rebuild_of_an_hour_leaves_its_packed_spans() {
    let (mut p, _) = six_packed("step08", true);
    let before = testing::pack_rule(p.packed()).unwrap();
    let packed_before: Vec<_> = testing::documents(p.packed()).unwrap();
    testing::dirty(p.packed(), 1);
    let mut rng = Rng(11);
    for t in 0..6 {
        let late = run(&mut rng, &format!("t{t}"), 3, t as i64 * HOUR / 2 + 100).into_iter().map(|mut s| {
            s.span_id = format!("late-{}", s.span_id);
            s
        });
        p.write(late.collect(), false);
    }
    p.commit();
    assert!(testing::rebuild_counts(p.packed())[1] >= 6, "the test must rebuild hours: {:?}", testing::rebuild_counts(p.packed()));
    let after = p.same("after the rebuild of hours with packed spans");
    assert_eq!((after.packed, after.dead_rows, after.documents), (before.packed, 0, before.documents + 18));
    let now = testing::documents(p.packed()).unwrap();
    for d in &packed_before {
        assert!(now.contains(d), "the packed document of span {} changed in the rebuild", d.span_id);
    }
    testing::dirty(p.packed(), 0);
    p.reopen();
    p.same("the rebuilt hours after a reopen");
}

/// Step 9: the publish itself is no "an owner changed, write the hour again". It calls no `apply` and marks no
/// hour: the count of rebuilds over a publish is 0.
#[test]
fn step_09_a_publish_rebuilds_no_hour() {
    let mut p = six("step09", true);
    // With the hook on, every WRITE marks its hour: a publish that went through the write path would rebuild.
    testing::dirty(p.packed(), 1);
    let mut rng = Rng(2);
    let more = run(&mut rng, "t9", 5, 9 * HOUR);
    p.write(more, false);
    p.commit();
    let before = testing::rebuild_counts(p.packed());
    assert!(before[1] > 0, "the hook works: {before:?}");
    let made = done(pack(&p, &plan()));
    assert_eq!(made.traces.len(), 7);
    assert_eq!(testing::rebuild_counts(p.packed()), before, "a publish rebuilt an hour");
    testing::dirty(p.packed(), 0);
    p.same("after the publish");
}

/// Step 10: delete a trace, delete traces by a list and by a filter of facts, drop by time. Both kinds of documents
/// have the trace number and the time: the deletes of before find both.
#[test]
fn step_10_a_delete_and_a_drop_take_packed_and_live_documents() {
    let mut p = six("step10", true);
    done(pack(&p, &plan_of(&["t0", "t1", "t2", "t3"])));
    p.same("four of six traces packed");
    // One trace by its id.
    p.delete("t1");
    p.commit();
    let rule = p.same("after delete_trace of a packed trace");
    assert_eq!((rule.packed, rule.dead_rows), (24, 8));
    // A list with a packed and a live trace.
    for st in [p.packed(), p.control()] {
        let report = st.delete_traces(&DeleteTraces::TraceIds(vec!["t2".into(), "t5".into()])).unwrap();
        assert_eq!((report.traces_deleted, report.spans_deleted), (2, 16));
    }
    p.model.spans.retain(|k, _| k.0 != "t2" && k.0 != "t5");
    let rule = p.same("after delete_traces of a packed and a live trace");
    assert_eq!((rule.packed, rule.dead_rows, rule.documents), (16, 16, 24));
    // A drop by time: the spans of the first hour go, packed (t0) and live.
    let before: usize = p.model.spans.values().map(Vec::len).sum();
    dropped(&mut p.model, HOUR);
    let gone = before - p.model.spans.values().map(Vec::len).sum::<usize>();
    assert!(gone >= 8, "the drop takes the packed trace t0 at least");
    for st in [p.packed(), p.control()] {
        assert_eq!(st.drop_before(HOUR).unwrap().spans_dropped as usize, gone);
    }
    let rule = p.same("after a drop by time");
    assert_eq!(rule.documents as usize, p.model.spans.values().map(Vec::len).sum::<usize>());
    assert!(rule.dead_rows >= 24 && rule.packed <= 8, "{rule:?}");
    p.reopen();
    p.same("the same after a reopen");
    only_named_files("after the deletes", &p);
}

/// Step 11, the part of gate 5: a text is packed, its trace is deleted, the store is purged. The live copy that the
/// swap left behind in a segment is gone: no segment has a dead document. And a purge cancels a job that runs.
/// NOT here (gate 8): the dead row is still in the pack file. This test holds that state for gate 8 to change.
#[test]
fn step_11_a_purge_removes_the_copies_that_a_swap_left_in_the_segments() {
    // One commit, so one segment: six runs that are packed, and one long trace that stays live. Under a third of the
    // segment is dead after the swap, so the merge rule leaves it (a segment with no live document goes at once).
    let mut p = Pair::new("step11", false, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
    }
    let keep: Vec<Span> = (0..150).map(|i| {
        let mut s = Span::new("keep", format!("keep-s{i:03}"), "tool_call", 40 * HOUR + i);
        (s.input, s.output) = (format!("the call {i} of a long trace"), format!("its answer {i}"));
        s
    }).collect();
    p.write(keep, false);
    p.commit();
    let dead = |p: &Pair| p.packed().segments().unwrap().iter().filter(|s| s.index == "spans").map(|s| s.deleted_docs as u64).sum::<u64>();
    done(pack(&p, &plan_of(&["t0", "t1", "t2", "t3", "t4", "t5"])));
    assert_eq!(dead(&p), 48, "the swap leaves the old documents dead in their segments, with their texts");
    let left = testing::pack_text_left(p.packed()).unwrap();
    assert!(left[0] == 48 && left[1] > 10_000, "the dead documents still hold their texts: {left:?}");
    p.delete("t2");
    p.commit();
    // A purge while a job runs: the job is cancelled.
    let late = run(&mut Rng(4), "t7", 4, 7 * HOUR);
    p.write(late, false);
    p.commit();
    let packed = p.packed();
    let mut purge = |step: u64| {
        if step == 2 {
            packed.purge_deleted().unwrap();
        }
    };
    match testing::pack_now(packed, &plan(), Some(&mut purge)).unwrap() {
        PackOutcome::Cancelled(why) => assert!(why.contains("a purge"), "{why}"),
        other => panic!("a purge did not cancel the job: {other:?}"),
    }
    p.control().purge_deleted().unwrap();
    assert_eq!(dead(&p), 0, "after the purge no segment has a dead document");
    let left = testing::pack_text_left(p.packed()).unwrap();
    assert_eq!((left[0], left[1]), (0, 0), "no text of a dead document is left in the index: {left:?}");
    let rule = p.same("after the purge");
    assert_eq!((rule.packed, rule.dead_rows, rule.packs), (40, 8, 1), "the rows of the deleted trace keep their numbers, with no document");
    // Gate 8: the purge made the pack again, and its dead rows are empty (`tests/pack_purge.rs` reads every file).
    let status = testing::pack_status(p.packed()).unwrap();
    assert_eq!((status.rows_dead, status.rows_emptied), (0, 8), "{status:?}");
    assert_eq!(testing::packs(p.packed())[0].1, 1, "the pack has its next generation");
    only_named_files("after the purge", &p);
}

/// Step 12: a text condition reads the packed spans too (gate 6b, `src/packs/ask.rs`). Each kind of text condition,
/// inside `not` too, gives the count of the control. (Gate 5 alone held the state before: a text condition found the
/// live spans only. The join with gate 6b changed this test, as its first form asked.) A condition on the facts of
/// a span finds packed and live spans, inside `not` too.
#[test]
fn step_12_a_text_condition_reads_a_packed_span() {
    let mut p = six("step12", true);
    done(pack(&p, &plan_of(&["t0", "t1", "t2"])));
    let mut late = span_of(&p, "t1", 5);
    late.span_id = "t1-late".into();
    late.started_at += 1;
    p.write(vec![late], false);
    p.commit();
    p.same("three packed traces, a late span, three live traces");
    let packed: BTreeSet<&str> = ["t0", "t1", "t2"].into();
    let is_live = |s: &Span| !packed.contains(s.trace_id.as_str()) || s.span_id == "t1-late";
    let all: Vec<&Span> = p.model.spans.values().flatten().collect();
    // A word of the system prompt of each run is in most of its spans.
    let mut asked = 0;
    for t in ["t1", "t4"] {
        let word = span_of(&p, t, 0).input.split(' ').find(|w| w.starts_with("sysw")).unwrap().to_string();
        for text in [Text::Words(word.clone()), Text::Phrase(word.clone()), Text::Contains(word[1..].to_string())] {
            let has = Filter { text: Some(text.clone()), ..Default::default() };
            let not = Filter { not: Some(Box::new(has.clone())), ..Default::default() };
            let (with, without) = (p.control().count(&has).unwrap(), p.control().count(&not).unwrap());
            assert_eq!(with + without, all.len() as u64);
            let live_with = p.control().search_query(&SearchQuery { filter: has.clone(), limit: 1000, ..Default::default() }).unwrap().spans.iter().filter(|g| all.iter().any(|s| s.span_id == g.span_id && is_live(s))).count() as u64;
            assert_eq!(p.packed().count(&has).unwrap(), with, "{text:?}: a text condition finds the packed spans and the live ones");
            assert_eq!(p.packed().count(&not).unwrap(), without, "{text:?}: inside `not`, a packed span with the text is left out");
            asked += u64::from(with > live_with);
        }
    }
    assert!(asked >= 3, "the test must ask for words that packed spans have: {asked}");
    // The facts: the same counts as the control, inside `not` too.
    for kind in ["model_generation", "tool_call"] {
        let is = Filter { kind: Some(kind.into()), ..Default::default() };
        let not = Filter { not: Some(Box::new(is.clone())), ..Default::default() };
        for f in [is, not] {
            assert_eq!(p.packed().count(&f).unwrap(), p.control().count(&f).unwrap(), "{f:?}");
        }
    }
}

/// Step 13: a commit that touches a packed trace can need an old preview again. A late span that starts before
/// every other span of its trace changes which span gives the preview: the summary is the summary of the control.
#[test]
fn step_13_a_late_span_that_changes_which_span_gives_the_preview() {
    let (mut p, _) = six_packed("step13", true);
    let frames = testing::pack_counts(p.packed())[1];
    for t in ["t1", "t4"] {
        // A new root before the old one, with no text: the preview of the trace is still the text of a packed span.
        let mut early = Span::new(t, format!("{t}-early"), "tool_call", span_of(&p, t, 0).started_at - 500);
        early.ended_at = Some(early.started_at + 1);
        p.write(vec![early], false);
        // And a span after all others, with a text of its own.
        let mut last = span_of(&p, t, 7);
        last.span_id = format!("{t}-last");
        last.started_at += 50_000;
        last.ended_at = Some(last.started_at + 1);
        last.output = "the last word of the trace".into();
        p.write(vec![last], false);
    }
    p.commit();
    assert!(testing::pack_counts(p.packed())[1] > frames, "the commit read the old previews from the pack");
    p.same("late spans that change the previews of packed traces");
    p.reopen();
    p.same("the same after a reopen");
}

/// A copy of a store folder as a stop of the process leaves it: the log files the newest first (agent-storage.md).
fn crash_copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    let mut entries: Vec<_> = std::fs::read_dir(from).unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    for e in entries {
        let (path, target) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            crash_copy(&path, &target);
        } else if let Err(err) = std::fs::copy(&path, &target) {
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{}: {err}", path.display()); // a temporary file of Tantivy
        }
    }
}

/// Step 14: the replay of the log. Late spans of packed traces are in the log and in no commit when the process
/// stops. In a replay no table is loaded, so each text is whole, on top of the swap.
#[test]
fn step_14_a_stop_after_the_swap_with_late_spans_in_the_log() {
    let log = Options { durability: Durability::Os, ..options(true) };
    let mut p = Pair::with("step14", log.clone(), None, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
    }
    done(pack(&p, &plan()));
    for t in ["t0", "t5"] {
        let mut late = span_of(&p, t, 6);
        late.span_id = format!("{t}-late");
        late.started_at += 3;
        let mut replaced = span_of(&p, t, 2);
        replaced.output = "a new output of a packed span".into();
        p.write(vec![late], false);
        p.write(vec![replaced], true);
    }
    // The copies are what a stop of both processes leaves now: nothing of the late spans is committed.
    let copies = [p._dir.join("packed-copy"), p._dir.join("control-copy")];
    for (dir, copy) in p.dirs.iter().zip(&copies) {
        crash_copy(dir, copy);
    }
    let model = p.model.clone();
    let stores = copies.clone().map(|d| Store::open(d, log.clone()).unwrap());
    let rule = testing::pack_rule(&stores[0]).unwrap();
    assert_eq!((rule.packed, rule.dead_rows, rule.documents), (46, 2, 50));
    same_reads("after the replay", &reads(&stores[0], &model), &reads(&stores[1], &model));
    as_written("after the replay", &stores[0], &model);
}

/// Step 15: pieces off and on again between two opens. Packed documents have no field of pieces: nothing changes
/// for them.
#[test]
fn step_15_pieces_off_and_on_between_two_opens() {
    let (mut p, _) = six_packed("step15", true);
    let mut rng = Rng(8);
    for (round, pieces) in [false, true, false].into_iter().enumerate() {
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        p.opts = [options(pieces), options(pieces)];
        p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
        let rule = p.same(&format!("round {round}, pieces {pieces}: after the open"));
        assert_eq!(rule.packed, 48 + 6 * round as u64);
        // Late spans of packed traces, and a new trace; then all of it is packed too.
        let mut late = span_of(&p, "t2", 7);
        late.span_id = format!("t2-late{round}");
        late.started_at += 1 + round as i64;
        p.write(vec![late], false);
        let fresh = run(&mut rng, &format!("n{round}"), 5, (10 + round as i64) * HOUR);
        p.write(fresh, false);
        p.commit();
        p.same(&format!("round {round}: late spans"));
        done(pack(&p, &plan()));
        p.same(&format!("round {round}: all packed"));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The touched rule (5.2): what cancels a job, and what does not.
// ---------------------------------------------------------------------------------------------------------------

/// Each kind of touch of a candidate, at each step of the job: the job is cancelled, nothing is packed, no file is
/// left, and every text is right. Then the next job packs what is there.
#[test]
fn every_touch_of_a_candidate_cancels_the_job() {
    let kinds = ["write", "upsert", "delete_trace", "delete_traces", "drop", "purge", "rebuild"];
    for (k, kind) in kinds.iter().enumerate() {
        let at_step = [10, 1, 2, 12][k % 4];
        let mut p = six(&format!("touch-{kind}"), true);
        p.commit();
        let (packed, control) = (p.packed(), p.control());
        let mut model = p.model.clone();
        let mut touch = |step: u64| {
            if step != at_step {
                return;
            }
            for st in [packed, control] {
                match *kind {
                    "write" => {
                        let mut s = model.spans[&("t4".to_string(), "t4-s03".to_string())][0].clone();
                        s.span_id = "t4-more".into();
                        st.write(vec![s]).unwrap();
                    }
                    "upsert" => {
                        let mut s = model.spans[&("t4".to_string(), "t4-s03".to_string())][0].clone();
                        s.output = "another output".into();
                        st.upsert(vec![s]).unwrap();
                    }
                    "delete_trace" => st.delete_trace("t4").unwrap(),
                    "delete_traces" => drop(st.delete_traces(&DeleteTraces::TraceIds(vec!["t4".into()])).unwrap()),
                    "drop" => drop(st.drop_before(HOUR).unwrap()),
                    "purge" => drop(st.purge_deleted().unwrap()),
                    "rebuild" => {
                        // A write to a trace marks its hour dirty: the commit writes the hour again.
                        testing::dirty(st, 1);
                        let mut s = model.spans[&("t4".to_string(), "t4-s03".to_string())][0].clone();
                        s.span_id = "t4-more".into();
                        st.write(vec![s]).unwrap();
                        st.commit().unwrap();
                        testing::dirty(st, 0);
                    }
                    _ => unreachable!(),
                }
            }
        };
        let out = testing::pack_now(packed, &plan(), Some(&mut touch)).unwrap();
        assert!(matches!(out, PackOutcome::Cancelled(_)), "{kind} at step {at_step}: the job was not cancelled: {out:?}");
        // What the model knows of the touch.
        let pick = model.spans[&("t4".to_string(), "t4-s03".to_string())][0].clone();
        match *kind {
            "write" | "rebuild" => {
                let mut s = pick;
                s.span_id = "t4-more".into();
                model.spans.entry(("t4".into(), "t4-more".into())).or_default().push(s);
            }
            "upsert" => {
                let mut s = pick;
                s.output = "another output".into();
                model.spans.insert(("t4".into(), "t4-s03".into()), vec![s]);
            }
            "delete_trace" | "delete_traces" => model.spans.retain(|key, _| key.0 != "t4"),
            "drop" => dropped(&mut model, HOUR),
            _ => {}
        }
        p.model = model;
        p.commit();
        let rule = p.same(&format!("{kind}: after the cancelled job"));
        assert_eq!((rule.packed, rule.packs), (0, 0), "{kind}: nothing is packed");
        only_named_files(&format!("{kind}: after the cancelled job"), &p);
        let made = done(pack(&p, &plan()));
        assert_eq!(made.rows as usize, p.model.spans.values().map(Vec::len).sum::<usize>(), "{kind}: the next job packs every span");
        p.same(&format!("{kind}: after the next job"));
    }
}

/// A commit between the snapshot of the job and the watch of the writer: a span of a candidate is in a commit that
/// the job did not read. The writer sees that the job read another snapshot, and the job takes the new one. Without
/// that, the swap would delete the new span with the others: a lost text.
#[test]
fn a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again() {
    for upsert in [false, true] {
        let mut p = six(&format!("stale-{upsert}"), true);
        p.commit();
        let mut new = span_of(&p, "t2", 6);
        if upsert {
            new.output = "a new output, committed before the watch".into();
        } else {
            new.span_id = "t2-new".into();
            new.started_at += 1;
        }
        let (packed, control) = (p.packed(), p.control());
        let mut first = true;
        let mut write = |step: u64| {
            if step == 11 && std::mem::replace(&mut first, false) {
                for st in [packed, control] {
                    if upsert { st.upsert(vec![new.clone()]) } else { st.write(vec![new.clone()]) }.unwrap();
                    st.commit().unwrap();
                }
            }
        };
        let made = done(testing::pack_now(packed, &plan(), Some(&mut write)).unwrap());
        let copies = p.model.spans.entry(("t2".into(), new.span_id.clone())).or_default();
        if upsert {
            copies.clear();
        }
        copies.push(new.clone());
        assert_eq!(made.rows, if upsert { 48 } else { 49 }, "the job packed the documents of the commit that came between");
        let rule = p.same("after a job with a commit between its snapshot and its watch");
        assert_eq!((rule.packed, rule.dead_rows), (made.rows as u64, 0));
        p.reopen();
        p.same("the same after a reopen");
    }
}

/// A write to a trace that is no candidate cancels nothing: the job publishes, the write is in a commit of its own
/// BEFORE the swap (5.4, step 1), and after a stop of the process it is there once.
#[test]
fn a_write_to_another_trace_does_not_cancel_and_is_committed_before_the_swap() {
    let log = Options { durability: Durability::Os, ..options(true) };
    let mut p = Pair::with("other", log.clone(), None, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
    }
    p.commit();
    let other = run(&mut Rng(9), "other", 5, 20 * HOUR);
    let (packed, control) = (p.packed(), p.control());
    let before = testing::pack_swaps(packed);
    let mut write = |step: u64| {
        if step == 2 {
            for st in [packed, control] {
                st.write(other.clone()).unwrap(); // not committed when the publish comes
            }
        }
    };
    let made = done(testing::pack_now(packed, &plan(), Some(&mut write)).unwrap());
    assert_eq!(made.traces.len(), 6);
    let after = testing::pack_swaps(packed);
    assert_eq!((after[0] - before[0], after[1] - before[1]), (1, 1), "one publish, and one commit of what waited before it");
    for s in other.clone() {
        p.model.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push(s);
    }
    // A stop of the process right after the swap: the open applies the log again. The write is under the commit
    // that the publish made first, so it is not applied twice.
    let copies = [p._dir.join("packed-copy"), p._dir.join("control-copy")];
    for (dir, copy) in p.dirs.iter().zip(&copies) {
        crash_copy(dir, copy);
    }
    let stores = copies.clone().map(|d| Store::open(d, log.clone()).unwrap());
    assert_eq!(stores[0].count(&Filter::default()).unwrap(), 53);
    same_reads("after the stop", &reads(&stores[0], &p.model), &reads(&stores[1], &p.model));
    as_written("after the stop", &stores[0], &p.model);
    drop(stores);
    p.commit();
    let rule = p.same("after the job with a write to another trace");
    assert_eq!((rule.packed, rule.documents), (48, 53));
}

/// A candidate with a write that waits for a commit, or with a write in the quiet time, is no candidate (5.1). The
/// job packs the others.
#[test]
fn a_trace_with_a_write_that_waits_or_that_came_lately_is_no_candidate() {
    // (With no `pack_after` a store keeps no times of writes, but for a test.)
    testing::PACK_WRITE_TIMES.set(Some(Duration::from_secs(3600)));
    let mut p = six("quiet", true);
    p.commit();
    // A write that waits: t1 has a span in no commit.
    let mut more = span_of(&p, "t1", 3);
    more.span_id = "t1-more".into();
    p.write(vec![more], false);
    let made = done(testing::pack_now(p.packed(), &plan(), None).unwrap());
    assert_eq!(made.traces, ["t0", "t2", "t3", "t4", "t5"].map(String::from).to_vec(), "t1 has a write that waits");
    p.commit();
    p.same("five traces packed, one with a write that waited");
    // The quiet time: every trace was written in this process a moment ago.
    let quiet = PackPlan { quiet: Duration::from_secs(3600), ..plan() };
    match testing::pack_now(p.packed(), &quiet, None).unwrap() {
        PackOutcome::Nothing(why, _) => assert!(why.contains("came lately"), "{why}"),
        other => panic!("{other:?}"),
    }
    // A new process saw no write: the trace is a candidate, also with the quiet time of the product.
    p.reopen();
    testing::PACK_WRITE_TIMES.set(None);
    let made = done(testing::pack_now(p.packed(), &quiet, None).unwrap());
    assert_eq!((made.traces, made.rows), (vec!["t1".to_string()], 9));
    p.same("after the pack of the last trace");
}

/// The cutoff of 5.1: a trace is a candidate when EACH of its spans started before it. A trace with one later span
/// stays live whole, also when its older spans are packed already.
#[test]
fn only_a_trace_whose_every_span_is_old_is_a_candidate() {
    let mut p = six("cutoff", true);
    let cutoff = 2 * HOUR;
    let old = PackPlan { cutoff, ..plan() };
    let want = old_traces(&p.model, cutoff);
    assert!((2..6).contains(&want.len()), "the test needs old traces and traces that are not old: {want:?}");
    let made = done(pack(&p, &old));
    assert_eq!(made.traces, want, "the traces whose every span is old, the oldest first");
    p.same("after the pack of the old traces");
    // A late span of a packed trace that starts after the cutoff: the trace is no candidate with that cutoff, though
    // it has a live span that is not packed.
    let mut late = span_of(&p, &want[0], 3);
    late.span_id = format!("{}-late", want[0]);
    (late.started_at, late.ended_at) = (30 * HOUR, Some(30 * HOUR + 1));
    p.write(vec![late], false);
    match pack(&p, &old) {
        PackOutcome::Nothing(why, _) => assert!(why.contains("no trace is a candidate"), "{why}"),
        other => panic!("{other:?}"),
    }
    let made = done(pack(&p, &PackPlan { cutoff: 30 * HOUR + 1, ..plan() }));
    // The oldest first, by the first document that is not packed: the trace with the late span comes last.
    let mut rest: Vec<String> = old_traces(&p.model, i64::MAX).into_iter().filter(|t| !want.contains(t)).collect();
    rest.push(want[0].clone());
    assert_eq!(made.traces, rest);
    let rule = p.same("after the packs by the cutoff");
    assert_eq!((rule.packed, rule.dead_rows, rule.packs), (49, 0, 2));
}

/// The size rules of 5.1: no pack is made below the least new text, and a pack is closed at its size. The traces
/// after the close stay live and go into the next pack. The oldest come first.
#[test]
fn a_pack_has_a_least_size_and_is_closed_at_its_size() {
    let p = six("size", false);
    let small = PackPlan { min_new: 64 << 20, ..plan() };
    match pack(&p, &small) {
        PackOutcome::Nothing(why, made) => assert!(why.contains("a pack has at least") && made.traces.is_empty(), "{why}"),
        other => panic!("{other:?}"),
    }
    only_named_files("after a job with too little text", &p);
    assert_eq!(testing::pack_status(p.packed()).unwrap().jobs_nothing, 1);
    // Closed after the first trace that takes it over 1 byte: one trace in each pack, the oldest first.
    let one = PackPlan { close_at: 1, ..plan() };
    for t in 0..6 {
        let made = done(pack(&p, &one));
        assert_eq!(made.traces, vec![format!("t{t}")]);
        assert_eq!(made.pack, Some(t as u64), "the next pack gets the next id");
    }
    let rule = p.same("six packs of one trace");
    assert_eq!((rule.packs, rule.packed, rule.dead_rows), (6, 48, 0));
    only_named_files("six packs", &p);
}

/// A trace over a limit of a pack stays live, the status counts it, and the job goes on with the others. The next
/// job does not read it again.
#[test]
fn a_trace_over_a_limit_stays_live_and_is_counted() {
    let mut p = six("over", false);
    let mut big = Span::new("big", "big-s00", "model_generation", 5);
    (big.input, big.output) = ("word ".repeat(900_000), "ok".into()); // 4.5 MB: over the largest row of a frame
    p.write(vec![big], false);
    let made = done(pack(&p, &plan()));
    assert_eq!(made.traces.len(), 6);
    assert_eq!(made.over, vec![("big".to_string(), "Row".to_string())]);
    let status = testing::pack_status(p.packed()).unwrap();
    assert_eq!((status.traces_over_limit, status.packs, status.rows), (1, 1, 48));
    let reads_before = testing::pack_counts(p.packed());
    match pack(&p, &plan()) {
        PackOutcome::Nothing(why, made) => assert!(why.contains("no trace is a candidate") && made.over.is_empty(), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(testing::pack_counts(p.packed()), reads_before);
    assert_eq!(p.packed().get_span("big", "big-s00").unwrap().unwrap().input.len(), 4_500_000);
    assert_eq!(testing::pack_rule(p.packed()).unwrap().packed, 48);
}

// ---------------------------------------------------------------------------------------------------------------
// The old delete of 5.4, the check of the documents, the clean-up at the open, the status.
// ---------------------------------------------------------------------------------------------------------------

/// The test of the old delete (5.4, "a trap in steps 1 and 4"). An `upsert` of X pushed the delete "remove span X".
/// Tantivy can give a ready segment the deletes that were pushed before it: that delete would remove the packed new
/// copy of X. After the publish X is there, once, with its new text. With another segment change between the two
/// commits, and with none.
#[test]
fn the_old_delete_of_a_replaced_span_does_not_take_its_packed_copy() {
    for between in [false, true] {
        for pieces in [false, true] {
            let mut p = six(&format!("old-delete-{between}-{pieces}"), pieces);
            p.commit();
            let mut x = span_of(&p, "t3", 4);
            x.input = format!("{} with a new end", x.input);
            x.output = "the new output of X".into();
            p.write(vec![x.clone()], true);
            // Several replaced spans in one commit: several old deletes.
            for i in [1, 2, 6] {
                let mut y = span_of(&p, "t3", i);
                y.output = format!("the new output of {i}");
                p.write(vec![y], true);
            }
            p.commit();
            if between {
                let more = run(&mut Rng(6), "t8", 3, 8 * HOUR);
                p.write(more, false);
                p.commit();
            }
            let made = done(testing::pack_now(p.packed(), &plan_of(&["t3"]), None).unwrap());
            assert_eq!(made.rows, 8);
            let got = p.packed().get_trace("t3").unwrap();
            let copies: Vec<_> = got.iter().filter(|s| s.span_id == x.span_id).collect();
            assert_eq!(copies.len(), 1, "X is there once");
            assert_eq!((copies[0].input.as_str(), copies[0].output.as_str()), (x.input.as_str(), "the new output of X"));
            assert_eq!(got.len(), 8);
            let rule = p.same("after the publish of a trace with replaced spans");
            assert_eq!((rule.packed, rule.dead_rows), (8, 0));
            p.reopen();
            p.same("the same after a reopen");
        }
    }
}

/// The clean-up of `packs/` at the open (5.5): every file and folder there that the commit does not name goes, and a
/// file that it names stays. A reader that only reads removes nothing.
#[test]
fn an_open_removes_every_file_of_packs_that_the_commit_does_not_name() {
    let (mut p, made) = six_packed("cleanup", true);
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let folder = pack_folder(&p);
    // The pack of a job that did not publish, its temporary file, a temporary folder of the pack writer, and a file
    // of any other name.
    std::fs::copy(folder.join(&made.file), folder.join("1-0-00000000deadbeef.pack")).unwrap();
    std::fs::write(folder.join("1-0-00000000deadbeef.pack.source.tmp"), b"texts of a job").unwrap();
    std::fs::create_dir(folder.join("pack-1-2-3.tmp")).unwrap();
    std::fs::write(folder.join("pack-1-2-3.tmp").join("runs"), b"rows of a job").unwrap();
    std::fs::write(folder.join("notes.txt"), b"a file of somebody").unwrap();
    assert_eq!(pack_files(&p).len(), 5);
    // A read-only open changes nothing.
    let reader = Store::open(&p.dirs[0], Options { read_only: true, ..options(true) }).unwrap();
    assert_eq!(reader.count(&Filter::default()).unwrap(), 48);
    drop(reader);
    assert_eq!(pack_files(&p).len(), 5, "a read-only open removed a file");
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    assert_eq!(pack_files(&p), vec![made.file.clone()], "the open of a writer leaves the pack of the commit and nothing else");
    p.same("after the clean-up");
    // The next pack takes the id that the leftover had.
    let more = run(&mut Rng(1), "t7", 4, 7 * HOUR);
    p.write(more, false);
    assert_eq!(done(pack(&p, &plan())).pack, Some(1));
    p.same("after the next pack");
}

/// A store with no pack has no folder `packs/` after a job that found nothing, and an open of it makes none.
#[test]
fn a_job_with_nothing_to_pack_makes_no_file() {
    let mut p = Pair::new("nothing", true, true);
    match pack(&p, &plan()) {
        PackOutcome::Nothing(why, _) => assert!(why.contains("no trace is a candidate"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!pack_folder(&p).exists(), "a job with no candidate made the folder");
    p.reopen();
    assert!(!pack_folder(&p).exists());
    assert_eq!(testing::pack_status(p.packed()).unwrap(), testing::PackStatus::default());
}

/// The status (section 11): packs, their bytes, rows live and dead, jobs done, cancelled and with nothing, the time
/// of the last pack. The live rows follow the deletes.
#[test]
fn the_status_counts_packs_rows_and_jobs() {
    let mut p = six("status", true);
    assert_eq!(testing::pack_status(p.packed()).unwrap(), testing::PackStatus::default());
    let first = done(pack(&p, &plan_of(&["t0", "t1"])));
    let second = done(pack(&p, &plan_of(&["t2", "t3", "t4"])));
    let _ = pack(&p, &plan_of(&["none"]));
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!((st.packs, st.bytes), (2, first.bytes + second.bytes));
    assert_eq!((st.rows, st.rows_live, st.rows_dead, st.rows_emptied), (40, 40, 0, 0));
    assert_eq!((st.jobs_done, st.jobs_cancelled, st.jobs_failed, st.jobs_nothing), (2, 0, 0, 1));
    assert!(st.last_pack_ms.is_some() && st.last_error.is_none());
    let files: u64 = pack_files(&p).iter().map(|f| std::fs::metadata(pack_folder(&p).join(f)).unwrap().len()).sum();
    assert_eq!(st.bytes, files, "the bytes of the status are the bytes of the files");
    p.delete("t3");
    let mut replaced = span_of(&p, "t0", 1);
    replaced.output = "new".into();
    p.write(vec![replaced], true);
    p.commit();
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!((st.rows, st.rows_live, st.rows_dead), (40, 31, 9));
    assert_eq!(st.rows_dead, testing::pack_rule(p.packed()).unwrap().dead_rows, "the status and rule I4 count the same dead rows");
    // The counts of jobs are of the process: a new one starts at 0, the packs are those of the commit.
    p.reopen();
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!((st.packs, st.rows, st.rows_dead, st.jobs_done, st.last_pack_ms), (2, 40, 9, 0, None));
}

/// A job of a store with no room on its volume is not started: nothing changes, and the status says why.
#[test]
fn a_job_does_not_start_without_room_on_the_volume() {
    let p = six("room", true);
    p.commit();
    testing::free_bytes(p.packed(), Some(1));
    match testing::pack_now(p.packed(), &plan(), None).unwrap() {
        PackOutcome::Nothing(why, _) => assert!(why.contains("under the reserve"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!pack_folder(&p).exists());
    testing::free_bytes(p.packed(), None);
    done(pack(&p, &plan()));
    p.same("after the job with room");
}

/// What is left of the texts in the span index after a publish and after the merges, as a share of what was packed
/// (5.6; the stop rule of gate 5 names 10% as a proposal). A count on made-up runs, printed: no time.
#[test]
fn the_text_that_is_left_in_the_index_after_the_merges() {
    let mut p = Pair::new("left", true, false);
    let mut rng = Rng(21);
    let mut packed_text = 0u64;
    let mut lines = Vec::new();
    for round in 0..8 {
        for t in 0..12 {
            let spans = run(&mut rng, &format!("r{round}t{t:02}"), 6 + t % 5, (round * 12 + t) as i64 * HOUR / 4);
            for s in spans {
                p.write(vec![s], false);
            }
            if t % 3 == 2 {
                p.commit();
            }
        }
        p.commit();
        if round % 2 == 1 {
            // Everything but the newest round is old.
            let cutoff = ((round - 1) * 12 + 12) as i64 * HOUR / 4;
            let made = done(pack(&p, &PackPlan { cutoff, ..plan() }));
            packed_text += made.whole_text;
            let before = testing::pack_text_left(p.packed()).unwrap();
            // The merges that the rule starts by itself, and nothing more: a commit asks the rule.
            for _ in 0..3 {
                p.packed().commit().unwrap();
                std::thread::sleep(Duration::from_millis(150));
            }
            let mut late = span_of(&p, &format!("r{round}t00"), 0);
            late.span_id = format!("r{round}-tick");
            p.write(vec![late], false);
            p.commit();
            let after = testing::pack_text_left(p.packed()).unwrap();
            lines.push(format!("round {round}: packed so far {packed_text} bytes of whole text; dead documents {} with {} bytes of stored text right after the swap, {} with {} bytes after the commits that follow; segments {}", before[0], before[1], after[0], after[1], p.packed().segment_count()));
        }
    }
    p.same("after four packs");
    let left = testing::pack_text_left(p.packed()).unwrap();
    println!("TEXT LEFT (made-up runs, pieces on, 96 traces, 4 packs, one machine):");
    for l in &lines {
        println!("  {l}");
    }
    println!("  at the end: {} dead documents hold {} bytes of stored text; {} bytes of whole text were packed: {:.1}% (stored text of dead documents / whole text packed)", left[0], left[1], packed_text, 100.0 * left[1] as f64 / packed_text.max(1) as f64);
    println!("  live documents not packed: {} with {} bytes of stored text; live packed documents: {}", left[2], left[3], left[4]);
    // After a purge nothing is left: the texts of the dead documents are what a merge removes.
    p.packed().purge_deleted().unwrap();
    let purged = testing::pack_text_left(p.packed()).unwrap();
    assert_eq!((purged[0], purged[1]), (0, 0));
    p.control().purge_deleted().unwrap();
    p.same("after the purge");
}
