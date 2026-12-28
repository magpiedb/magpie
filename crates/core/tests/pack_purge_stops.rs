//! The tight pack, gate 8: a stop of the process between every two steps of a pack that is made again, of a purge
//! and of a drop that lets a pack go; then an open (ANU-157; docs/pack-design.md section 9;
//! docs/agent-pack-purge.md). Only in a build with the test format.
//!
//! A child process makes a store with two packs, deletes a planted trace and two more, leaves a write that waits
//! for a commit, starts the work and ends itself (`abort`) at a step (`testing::PACK_AGAIN_STEPS`,
//! `testing::PACK_ABORT_AT`). The parent opens the folder that it left. THE RULE: the open has every accepted
//! write once (the answers of a control store with the same writes and no pack), no file of `packs/` that no
//! commit names, and after the purge is done again no file has the deleted text.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan, PackWhich};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

fn log(pieces: bool) -> Options {
    Options { durability: Durability::Os, ..options(pieces) }
}

fn plan_of(traces: &[String]) -> PackPlan {
    PackPlan { traces: Some(traces.to_vec()), quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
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

/// The run with the planted words: in its first input (which every step sends again), in its outputs, in an
/// attribute and in an error.
fn secret() -> Vec<Span> {
    let mut spans = in_hour(99, "secret", 6);
    let [shared, o0, o1, fact, ..] = PLANTED;
    for (i, s) in spans.iter_mut().enumerate() {
        s.input = format!("the rules with {shared} in them. {}", "and a step more. ".repeat(i));
        s.output = format!("an answer with {} in it", if i % 2 == 0 { o0 } else { o1 });
    }
    spans[0].attributes = Some(serde_json::json!({ "note": format!("an attribute with {fact}") }));
    spans[0].error = Some(format!("failed: {fact}"));
    spans
}

const GONE: [&str; 4] = [PLANTED[0], PLANTED[1], PLANTED[2], PLANTED[3]];

/// The first pack: six runs in the hours 0 to 5 and the planted run. The second: three runs in the hours 20 to 22.
fn first() -> Vec<Vec<Span>> {
    let mut all: Vec<Vec<Span>> = (0..6).map(|t| in_hour(10 + t, &format!("a{t}"), t as i64)).collect();
    all.push(secret());
    all
}

fn second() -> Vec<Vec<Span>> {
    (0..3).map(|t| in_hour(30 + t, &format!("b{t}"), 20 + t as i64)).collect()
}

/// A run that waits for a commit when the work starts.
fn waiting() -> Vec<Span> {
    in_hour(50, "other", 30)
}

fn ids(runs: &[Vec<Span>]) -> Vec<String> {
    runs.iter().map(|r| r[0].trace_id.clone()).collect()
}

/// The writes and the deletes of the case, the same in the child, where `pack` makes the two packs, and in the
/// control. After it: 16 of the 42 rows of pack 0 are dead (more than a third), and a run waits for a commit.
fn make(st: &Store, pack: bool) {
    for (runs, packed) in [(first(), pack), (second(), pack)] {
        for spans in &runs {
            st.write(spans.clone()).unwrap();
        }
        st.commit().unwrap();
        if packed {
            match testing::pack_now(st, &plan_of(&ids(&runs)), None).unwrap() {
                PackOutcome::Done(_) => {}
                other => panic!("the job did not publish: {other:?}"),
            }
        }
    }
    st.delete_traces(&DeleteTraces::TraceIds(vec!["secret".into()])).unwrap();
    st.delete_traces(&DeleteTraces::TraceIds(vec!["a0".into(), "a1".into()])).unwrap();
    st.write(waiting()).unwrap();
}

/// The cutoff of the drop: it takes every run of the first pack.
const CUTOFF: i64 = 10 * HOUR;

/// The child: it runs only with its folder in the environment, and it ends by `abort` at the step.
#[test]
fn a_stop_at_a_step_child() {
    let Ok(dir) = std::env::var("MAGPIE_PACK_STOP_DIR") else { return };
    let step: u64 = std::env::var("MAGPIE_PACK_STOP_STEP").unwrap().parse().unwrap();
    let pieces = std::env::var("MAGPIE_PACK_STOP_PIECES").unwrap() == "true";
    testing::CUT_ALL.set(true);
    testing::PACK_THREAD[3].store(1, Relaxed);
    let st = Store::open(&dir, log(pieces)).unwrap();
    make(&st, true);
    testing::PACK_ABORT_AT.store(step, Relaxed);
    let out = match step {
        21..=30 => format!("{:?}", testing::pack_again(&st, PackWhich::Rule, Some(small_shape()))),
        31..=34 => format!("{:?}", st.purge_deleted()),
        _ => format!("{:?}", st.drop_before(CUTOFF)),
    };
    // Not reached: the parent sees a child that ended well, and fails.
    println!("the work ended with {out} and the process did not stop at step {step}");
}

fn names(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).map_or(Vec::new(), |d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect());
    names.sort();
    names
}

#[test]
fn a_stop_of_the_process_at_each_step_of_a_pack_made_again_of_a_purge_and_of_a_drop() {
    let steps: Vec<u64> = testing::PACK_AGAIN_STEPS.iter().map(|s| s.0).collect();
    assert_eq!(steps, [21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 41, 42, 43]);
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let dir = Dir::new(&format!("purge-stops-{pieces}"));
        testing::CUT_ALL.set(true);
        // Two controls: the same writes and no pack; one of them with the drop.
        let mut model = Model::default();
        for s in first().into_iter().chain(second()).flatten().chain(waiting()) {
            if !["secret", "a0", "a1"].contains(&s.trace_id.as_str()) {
                model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
            }
        }
        let mut dropped = model.clone();
        dropped.spans.retain(|_, copies| copies[0].started_at >= CUTOFF);
        let controls: Vec<Store> = [false, true]
            .iter()
            .map(|drop| {
                let c = Store::open(dir.join(&format!("control-{drop}")), log(pieces)).unwrap();
                make(&c, false);
                if *drop {
                    c.drop_before(CUTOFF).unwrap();
                }
                c.commit().unwrap();
                c.purge_deleted().unwrap();
                c
            })
            .collect();
        for (i, step) in steps.iter().copied().enumerate() {
            let what = testing::PACK_AGAIN_STEPS[i].1;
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
            let is_drop = step >= 41;
            let (model, control) = if is_drop { (&dropped, &controls[1]) } else { (&model, &controls[0]) };
            let packs = magpiedb::internals::live_folder(&store).unwrap().join("packs");
            let left = names(&packs);
            // What the stop left: a new file next to the old one from "written" to "the old files are removed".
            if (22..=29).contains(&step) {
                assert!(left.iter().filter(|n| n.starts_with("0-")).count() == 2, "{ctx}: both generations of pack 0 are there at the stop: {left:?}");
            }
            let st = Store::open(&store, log(pieces)).unwrap_or_else(|e| panic!("{ctx}: the store does not open: {e}"));
            // The commit of the new list is whole or not there.
            let named = testing::packs(&st);
            let want: Vec<(u64, u32)> = match step {
                28..=30 | 34 => vec![(0, 1), (1, 0)],
                41..=43 => vec![(1, 0)],
                _ => vec![(0, 0), (1, 0)],
            };
            assert_eq!(named.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), want, "{ctx}: the packs of the commit after the open");
            assert_eq!(names(&packs), named.iter().map(|n| n.2.clone()).collect::<Vec<_>>(), "{ctx}: a file of packs/ that no commit names is left after the open");
            testing::pack_rule(&st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            assert_eq!(st.count(&Filter::default()).unwrap(), model.spans.len() as u64, "{ctx}: every accepted write once");
            same_reads(&ctx, &reads(&st, model), &reads(control, model));
            as_written(&ctx, &st, model);
            // The purge is done again: no file has the deleted text.
            let report = st.purge_deleted().unwrap_or_else(|e| panic!("{ctx}: the purge after the open: {e}"));
            let (places, looked) = found(&store, &GONE);
            assert!(places.is_empty(), "{ctx}: the planted text is in a file after the purge was done again: {places:#?}");
            assert!(looked.packs >= 1 && looked.pack_rows >= 18, "{ctx}: {looked:?}");
            let after: Vec<(u64, u32)> = testing::packs(&st).iter().map(|n| (n.0, n.1)).collect();
            match step {
                28..=30 | 34 => assert_eq!((after, report.packs_made_again), (vec![(0, 1), (1, 0)], 0), "{ctx}: nothing was left to do for the packs"),
                41..=43 => assert_eq!(after, vec![(1, 0)], "{ctx}"),
                _ => assert_eq!((after, report.packs_made_again), (vec![(0, 1), (1, 0)], 1), "{ctx}: the purge makes pack 0 again"),
            }
            let status = testing::pack_status(&st).unwrap();
            assert_eq!(status.rows_dead, 0, "{ctx}: {status:?}");
            same_reads(&format!("{ctx}, purged"), &reads(&st, model), &reads(control, model));
            st.close().unwrap();
            let st = Store::open(&store, log(pieces)).unwrap();
            same_reads(&format!("{ctx}, purged and opened again"), &reads(&st, model), &reads(control, model));
            let (places, _) = found(&store, &GONE);
            assert!(places.is_empty(), "{ctx}: the planted text is in a file after a new open: {places:#?}");
            drop(st);
            let _ = std::fs::remove_dir_all(&store);
        }
    }
}
