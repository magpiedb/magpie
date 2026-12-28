//! The tight pack, gate 5: writes, replaces and deletes that race with the thread of the pack jobs (ANU-157;
//! docs/pack-design.md 5.2 and 5.4; docs/agent-pack-job.md). Only in a build with the test format.
//!
//! The store with packs has `Options::pack_after`: its own thread starts a job every few milliseconds, with no
//! quiet time, and closes a pack after a few kilobytes. The test writes, replaces, deletes, drops and purges at the
//! same time, in the store and in a control with no pack. THE RULE: at every look, every read of a text is the read
//! of the control; no job fails; jobs are published and jobs are cancelled.
//!
//! The switches of the thread are for the whole process: this file has no other test of packs.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

include!("pack_job_support/common.rs");

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_RACE_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_RACE_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..12,
    }
}

#[test]
fn writes_replaces_and_deletes_race_with_the_thread_of_the_jobs() {
    // A job every 2 ms; no quiet time; a pack of any size, closed at 6,000 bytes of new text; small frames.
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let mut total = testing::PackStatus::default();
    let (mut packs, mut dead, mut looks) = (0, 0, 0);
    for seed in seeds() {
        let (pieces, cut_all, log) = (seed % 2 == 0, seed % 4 < 2, seed % 3 == 0);
        let base = Options { durability: if log { Durability::Os } else { Durability::None }, ..options(pieces) };
        // The commit timer of the store with packs runs too, for half of the seeds: commits come at any moment.
        let packed = Options { pack_after: Some(Duration::ZERO), commit_interval: (seed % 2 == 1).then(|| Duration::from_millis(3)), ..base.clone() };
        let mut p = Pair::with(&format!("race-{seed}"), base, Some(packed), cut_all);
        let mut rng = Rng(1000 + seed);
        let add = |total: &mut testing::PackStatus, p: &Pair| {
            let st = testing::pack_status(p.packed()).unwrap();
            assert_eq!(st.jobs_failed, 0, "seed {seed}: a job failed: {:?}", st.last_error);
            total.jobs_done += st.jobs_done;
            total.jobs_cancelled += st.jobs_cancelled;
            total.jobs_nothing += st.jobs_nothing;
        };
        for round in 0..6 {
            // Runs, replaced spans, second copies, deleted traces, commits between (the traffic of gate 3), while
            // the thread packs what is committed.
            traffic(&mut p, &mut rng, &format!("r{round}"), 6);
            // Writes to traces that may be packed now, or are candidates of a job that runs.
            let known: Vec<(String, String)> = p.model.spans.keys().cloned().collect();
            for _ in 0..8 {
                let (t, s) = known[rng.below(known.len())].clone();
                let Some(copies) = p.model.spans.get(&(t.clone(), s.clone())) else { continue };
                let mut span = copies[0].clone();
                match rng.below(6) {
                    0 => {
                        span.span_id = format!("{s}-late{round}-{}", rng.below(1000));
                        span.started_at += 2;
                        span.ended_at = span.ended_at.map(|e| e + 2);
                        p.write(vec![span], false);
                    }
                    1 => {
                        span.output = words(&mut rng, "new", 12);
                        p.write(vec![span], true);
                    }
                    2 => p.delete(&t),
                    3 => {
                        for st in p.stores.as_ref().unwrap() {
                            st.delete_traces(&DeleteTraces::TraceIds(vec![t.clone()])).unwrap();
                        }
                        p.model.spans.retain(|k, _| k.0 != t);
                    }
                    4 if rng.one_in(3) => {
                        for st in p.stores.as_ref().unwrap() {
                            st.purge_deleted().unwrap();
                        }
                    }
                    _ => std::thread::sleep(Duration::from_millis(rng.below(4) as u64)),
                }
                if rng.one_in(3) {
                    p.commit();
                }
            }
            p.commit();
            // A look while the thread goes on: a publish can come between two reads, and both give the same text.
            let rule = p.same(&format!("seed {seed}, round {round}"));
            looks += 1;
            if round == 5 {
                (packs, dead) = (packs + rule.packs, dead + rule.dead_rows);
            }
            if round % 3 == 1 {
                add(&mut total, &p);
                p.reopen(); // a close while a job may run
                p.same(&format!("seed {seed}, round {round}, after a reopen"));
            }
        }
        // The thread packs the rest: every span that is live is packed some time after the last write.
        let all = p.model.spans.values().map(Vec::len).sum::<usize>() as u64;
        let mut rule = testing::pack_rule(p.packed()).unwrap();
        for _ in 0..2000 {
            if rule.packed == all {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            rule = testing::pack_rule(p.packed()).unwrap();
        }
        assert_eq!((rule.packed, rule.documents), (all, all), "seed {seed}: the thread did not pack every span of a store with no traffic");
        p.same(&format!("seed {seed}, at the end"));
        add(&mut total, &p);
        let files = std::fs::read_dir(magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")).unwrap().count();
        p.reopen();
        p.same(&format!("seed {seed}, after the last reopen"));
        let _ = files;
    }
    println!("RACES: {looks} looks at {} stores; jobs published {}, cancelled {}, with nothing to pack {}; at the last look of each store: {packs} packs, {dead} dead rows", seeds().count(), total.jobs_done, total.jobs_cancelled, total.jobs_nothing);
    if std::env::var_os("PACK_RACE_SEEDS").is_none() {
        assert!(total.jobs_done >= 50, "too few jobs were published: {}", total.jobs_done);
        assert!(total.jobs_cancelled >= 5, "too few jobs were cancelled by a touch: {}", total.jobs_cancelled);
    }
}
