//! The tight pack, gate 9a: backups of a store WHILE publishes of packs, rounds of packs made again and purges run
//! (ANU-157; docs/pack-design.md section 10; docs/agent-pack-copies.md). Only in a build with the test format.
//!
//! One thread works on the store: it writes runs, publishes packs of them, deletes traces, makes packs again and
//! purges, one step after the other. The test thread makes backups all the while, by the call of the store and by
//! the call on the folder.
//!
//! THE RULE for each copy: it opens; it is ONE state of the store (the writes and deletes up to some step, and no
//! other); every read of it is the read of the control at that step (the same writes into a store with no packs);
//! rule I4 holds; `packs/` of the copy has the files that its commit names and no other.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of the support files: each test file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackWhich};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_copies_support/common.rs");

#[derive(Clone, Debug)]
enum Op {
    Write(Vec<Span>),
    Delete(String),
    /// These change no answer: a publish of these traces, a round of packs made again, a purge.
    Publish(Vec<String>),
    Round,
    Purge,
}

/// The steps of one store. Each write is a new trace and each delete takes one for good: no state comes twice.
fn ops(seed: u64, n: usize) -> Vec<Op> {
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    let mut live: Vec<String> = Vec::new();
    let mut fresh: Vec<String> = Vec::new();
    for i in 0..n {
        let trace = format!("t{i:03}");
        let steps = 2 + rng.below(6);
        out.push(Op::Write(run(&mut rng, &trace, steps, (i as i64 % 5) * HOUR + i as i64 * 1_000)));
        live.push(trace.clone());
        fresh.push(trace);
        if i % 3 == 2 {
            out.push(Op::Publish(std::mem::take(&mut fresh)));
        }
        if i % 4 == 3 {
            let gone = live.remove(rng.below(live.len()));
            fresh.retain(|t| *t != gone);
            out.push(Op::Delete(gone));
        }
        if i % 5 == 4 {
            out.push(Op::Round);
        }
        if i % 7 == 6 {
            out.push(Op::Purge);
        }
    }
    out
}

/// What tells one state of the store from every other: its traces and the count of its spans.
fn print_of(st: &Store) -> (Vec<String>, u64) {
    let mut ids: Vec<String> = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort();
    (ids, st.count(&Filter::default()).unwrap())
}

fn print_of_model(m: &Model) -> (Vec<String>, u64) {
    (m.traces(), m.spans.values().map(|c| c.len() as u64).sum())
}

#[test]
fn backups_while_publishes_rounds_of_packs_made_again_and_purges_run() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    let (mut copies_all, mut with_packs, mut with_again, mut states, mut did) = (0, 0, 0, BTreeSet::new(), [0u64; 4]);
    for (seed, pieces) in [(5u64, true), (6, false), (7, true)] {
        let dir = Dir::new(&format!("copies-race-{seed}"));
        testing::CUT_ALL.set(true);
        let opts = options(pieces);
        let st = Store::open(dir.join("store"), opts.clone()).unwrap();
        let list = ops(seed, 30);
        let done = AtomicBool::new(false);
        let counts: [AtomicU64; 4] = Default::default();
        let mut copies: Vec<PathBuf> = Vec::new();
        std::thread::scope(|s| {
            // The worker: every step of the list, in order.
            s.spawn(|| {
                testing::CUT_ALL.set(true);
                for op in &list {
                    match op {
                        Op::Write(spans) => drop(st.write(spans.clone()).unwrap()),
                        Op::Delete(t) => drop(st.delete_trace(t).unwrap()),
                        Op::Publish(traces) => {
                            let done = testing::publish_packs(&st, traces, Some(small_shape())).unwrap();
                            counts[0].fetch_add(u64::from(!done.traces.is_empty()), Relaxed);
                        }
                        Op::Round => {
                            st.commit().unwrap();
                            let again = testing::pack_again(&st, PackWhich::EveryDead, Some(small_shape())).unwrap();
                            counts[1].fetch_add((again.again.len() + again.let_go.len()) as u64, Relaxed);
                        }
                        Op::Purge => {
                            st.commit().unwrap();
                            let report = st.purge_deleted().unwrap();
                            counts[2].fetch_add(1, Relaxed);
                            counts[3].fetch_add(report.packs_made_again, Relaxed);
                        }
                    }
                }
                st.commit().unwrap();
                done.store(true, Relaxed);
            });
            // The backups, all the while: by the store (it commits first) and on the folder (the last commit).
            let mut k = 0;
            loop {
                let last = done.load(Relaxed);
                let to = dir.join(&format!("copy-{k}"));
                let res = if k % 2 == 0 { st.backup(&to) } else { magpiedb::backup(dir.join("store"), &to) };
                match res {
                    Ok(_) => copies.push(to),
                    // Before the first commit of the store there is nothing to copy.
                    Err(e) if e.to_string().contains("no commit yet") => {}
                    Err(e) => panic!("seed {seed}: backup {k} failed: {e}"),
                }
                k += 1;
                if last {
                    break;
                }
                if copies.len() >= 14 {
                    // Enough copies from the middle: wait for the end, and make the last one.
                    while !done.load(Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                }
            }
        });
        for (i, n) in counts.iter().enumerate() {
            did[i] += n.load(Relaxed);
        }
        // Each copy: what state is it?
        let mut prints: Vec<((Vec<String>, u64), usize)> = Vec::new();
        for (i, to) in copies.iter().enumerate() {
            let copy = Store::open(to, Options { read_only: true, ..Default::default() }).unwrap_or_else(|e| panic!("seed {seed}: copy {i} does not open: {e}"));
            prints.push((print_of(&copy), i));
        }
        // The control: the same steps, one by one. A copy whose print is the print of the model now is compared.
        let control = Store::open(dir.join("control"), opts.clone()).unwrap();
        let mut model = Model::default();
        // (A copy from before the first write is the empty store.)
        let mut matched: Vec<bool> = prints.iter().map(|(p, _)| *p == (Vec::new(), 0)).collect();
        for (at, op) in list.iter().enumerate() {
            match op {
                Op::Write(spans) => {
                    control.write(spans.clone()).unwrap();
                    for s in spans {
                        model.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push(s.clone());
                    }
                }
                Op::Delete(t) => {
                    control.delete_trace(t).unwrap();
                    model.spans.retain(|k, _| k.0 != *t);
                }
                _ => continue,
            }
            let now = print_of_model(&model);
            let here: Vec<usize> = prints.iter().filter(|(p, _)| *p == now).map(|(_, i)| *i).collect();
            if here.is_empty() {
                continue;
            }
            control.commit().unwrap();
            let want = reads(&control, &model);
            for i in here {
                let ctx = format!("seed {seed}, pieces {pieces}, copy {i}, the state after step {at}");
                // A RESTORE: the copy opens for writing.
                let copy = Store::open(&copies[i], opts.clone()).unwrap_or_else(|e| panic!("{ctx}: the copy does not open: {e}"));
                let rule = testing::pack_rule(&copy).unwrap_or_else(|e| panic!("{ctx}: {e}"));
                let named = testing::packs(&copy);
                assert_eq!(names(&copies[i].join("packs")), {
                    let mut files: Vec<String> = named.iter().map(|n| n.2.clone()).collect();
                    files.sort();
                    files
                }, "{ctx}: the files of packs/ in the copy");
                same_reads(&ctx, &reads(&copy, &model), &want);
                as_written(&ctx, &copy, &model);
                with_packs += usize::from(rule.packed > 0);
                with_again += usize::from(named.iter().any(|n| n.1 > 0));
                states.insert((seed, at));
                matched[i] = true;
            }
        }
        let lost: Vec<usize> = (0..copies.len()).filter(|i| !matched[*i]).collect();
        assert!(lost.is_empty(), "seed {seed}: the copies {lost:?} are no state of the store: {:?}", lost.iter().map(|i| &prints[*i].0).collect::<Vec<_>>());
        copies_all += copies.len();
    }
    println!(
        "pack_copies_race: {copies_all} copies of 3 stores, each one state of its store ({} different states); {with_packs} copies with packed spans, {with_again} with a pack of a later generation; the stores made {} publishes, {} packs made again or let go by a round, {} purges which made {} packs again",
        states.len(),
        did[0],
        did[1],
        did[2],
        did[3]
    );
    assert!(copies_all >= 12 && with_packs >= 6 && with_again >= 1 && states.len() >= 4, "the backups did not meet the work");
}
