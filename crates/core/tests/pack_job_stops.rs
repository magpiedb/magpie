//! The tight pack, gate 5: a stop of the process at each step of a job and of its publish, then an open
//! (ANU-157; docs/pack-design.md 5.4 and 5.5; docs/agent-pack-job.md). Only in a build with the test format.
//!
//! A child process makes a store, starts one pack job, and ends itself (`abort`) when the job or the writer comes
//! to a step (`testing::PACK_STEPS`, `testing::PACK_ABORT_AT`). The parent opens the folder that it left. THE RULE:
//! no lost text, no half state, and a leftover file is removed. A control store with the same writes and no pack
//! gives the answers.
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

fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn log(pieces: bool) -> Options {
    Options { durability: Durability::Os, ..options(pieces) }
}

/// The writes of the case, the same in the child and in the parent: six runs that a commit holds, a replaced span
/// in a later commit, and a run of another trace that waits for a commit when the publish comes.
fn committed() -> Vec<Vec<Span>> {
    let mut rng = Rng(77);
    (0..6).map(|t| run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2)).collect()
}

fn replaced() -> Span {
    let mut x = committed()[3][4].clone();
    x.output = "the new output of a replaced span".into();
    x
}

fn waiting() -> Vec<Span> {
    run(&mut Rng(9), "other", 5, 20 * HOUR)
}

/// The child: it runs only with its folder in the environment, and it ends by `abort` at the step.
#[test]
fn a_stop_at_a_step_child() {
    let Ok(dir) = std::env::var("MAGPIE_PACK_STOP_DIR") else { return };
    let step: u64 = std::env::var("MAGPIE_PACK_STOP_STEP").unwrap().parse().unwrap();
    let pieces = std::env::var("MAGPIE_PACK_STOP_PIECES").unwrap() == "true";
    testing::CUT_ALL.set(true);
    let st = Store::open(&dir, log(pieces)).unwrap();
    for spans in committed() {
        st.write(spans).unwrap();
        st.commit().unwrap();
    }
    st.upsert(vec![replaced()]).unwrap();
    st.commit().unwrap();
    testing::PACK_ABORT_AT.store(step, Relaxed);
    let mut write = |at: u64| {
        if at == 2 {
            st.write(waiting()).unwrap(); // in the log, in no commit: the publish commits it first (5.4, step 1)
        }
    };
    let out = testing::pack_now(&st, &plan(), Some(&mut write));
    // Not reached: the parent sees a child that ended well, and fails.
    println!("the job ended with {out:?} and the process did not stop at step {step}");
}

fn names(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).map_or(Vec::new(), |d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect());
    names.sort();
    names
}

/// A stop at each step of 5.4 and of the job before it, with pieces and without: then an open.
#[test]
fn a_stop_of_the_process_at_each_step_of_a_job_and_of_its_publish() {
    let steps: Vec<u64> = testing::PACK_STEPS.iter().map(|s| s.0).collect();
    assert_eq!(steps, [11, 10, 1, 2, 12, 3, 4, 5, 6, 7, 8, 9]);
    for pieces in [true, false] {
        // The control: the same writes, no pack. The run that waited is in it from step 2 on.
        let dir = Dir::new(&format!("stops-{pieces}"));
        testing::CUT_ALL.set(true);
        let control = Store::open(dir.join("control"), log(pieces)).unwrap();
        let mut model = Model::default();
        for spans in committed() {
            control.write(spans.clone()).unwrap();
            for s in spans {
                model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
            }
        }
        control.upsert(vec![replaced()]).unwrap();
        model.spans.insert(("t3".into(), replaced().span_id), vec![replaced()]);
        control.commit().unwrap();
        let mut with_other = false;
        for (i, step) in steps.iter().copied().enumerate() {
            let what = testing::PACK_STEPS[i].1;
            let ctx = format!("pieces {pieces}, a stop at step {step} ({what})");
            let store = dir.join(&format!("stopped-{step}"));
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["a_stop_at_a_step_child", "--exact", "--test-threads=1", "--nocapture"])
                .env("MAGPIE_PACK_STOP_DIR", &store)
                .env("MAGPIE_PACK_STOP_STEP", step.to_string())
                .env("MAGPIE_PACK_STOP_PIECES", pieces.to_string())
                .output()
                .unwrap();
            assert!(!out.status.success(), "{ctx}: the child did not stop: {}", String::from_utf8_lossy(&out.stdout));
            // The run that waited is in the log from the step 2 of the job on.
            if step == 2 && !with_other {
                control.write(waiting()).unwrap();
                control.commit().unwrap();
                for s in waiting() {
                    model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
                }
                with_other = true;
            }
            let packs = magpiedb::internals::live_folder(&store).unwrap().join("packs");
            let left = names(&packs);
            // From the file on, a stop leaves the file of the pack in the folder.
            assert_eq!(left.iter().any(|n| n.ends_with(".pack")), step < 10 || step == 12, "{ctx}: the files that the stop left: {left:?}");
            let st = Store::open(&store, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the store does not open: {e}"));
            // The commit of the swap is whole or not there: never a part.
            let published = step == 8 || step == 9;
            let named: Vec<String> = testing::packs(&st).into_iter().map(|n| n.2).collect();
            assert_eq!(named.len(), usize::from(published), "{ctx}: the packs of the commit");
            assert_eq!(names(&packs), named, "{ctx}: a file of packs/ that no commit names is left after the open");
            let rule = testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            let spans = model.spans.len() as u64;
            assert_eq!((rule.documents, rule.packed, rule.dead_rows), (spans, if published { 48 } else { 0 }, 0), "{ctx}");
            assert_eq!(st.count(&Filter::default()).unwrap(), spans, "{ctx}: every span once");
            same_reads(&ctx, &reads(&st, &model), &reads(&control, &model));
            as_written(&ctx, &st, &model);
            // The store goes on: a job packs what is live, and every text is still right.
            match testing::pack_now(&st, &plan(), None).unwrap() {
                PackOutcome::Done(made) => assert_eq!(made.rows as u64, spans - rule.packed, "{ctx}: the next job"),
                PackOutcome::Nothing(..) if spans == rule.packed => {}
                other => panic!("{ctx}: the next job: {other:?}"),
            }
            let rule = testing::pack_rule(&st).unwrap();
            assert_eq!((rule.documents, rule.packed), (spans, spans), "{ctx}: after the next job");
            same_reads(&format!("{ctx}, after the next job"), &reads(&st, &model), &reads(&control, &model));
            st.close().unwrap();
            let st = Store::open(&store, log(pieces)).unwrap();
            same_reads(&format!("{ctx}, after a reopen"), &reads(&st, &model), &reads(&control, &model));
        }
    }
}
