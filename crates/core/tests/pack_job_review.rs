//! The tests of the review of gate 5 (the job and the publish) that hold: a stop of the process between the two
//! commits after a publish, small pages over packed and live traces, a load with groups and a drop next to the thread
//! of the jobs. From `review/pack-gate5-probes.patch` of `claude/review-pack-gate5`.
//!
//! The probes of that patch that show an open finding (F1, F2, F5, F7 of `review/pack-gate5.md`) are not here:
//! `review/pack-int2.md` names them.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

include!("pack_job_support/common.rs");

fn six(tag: &str) -> Pair {
    let mut p = Pair::new(tag, false, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    p
}

// ---------------------------------------------------------------------------------------------------------------
// Stops of the process AFTER a publish: between the two commits of the next commit, of a delete and of a drop.
// ---------------------------------------------------------------------------------------------------------------

fn crash_opts() -> Options {
    Options { durability: Durability::Os, ..options(true) }
}

fn crash_base() -> Vec<Vec<Span>> {
    let mut rng = Rng(77);
    (0..6).map(|t| run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2)).collect()
}

/// The writes after the publish of all six traces: a late span of t2, a replaced packed span of t3, a delete of t1.
fn crash_late() -> (Span, Span) {
    let base = crash_base();
    let mut late = base[2][3].clone();
    late.span_id = "t2-late".into();
    late.output = "a late output".into();
    let mut replaced = base[3][4].clone();
    replaced.output = "the new output of a packed span".into();
    (late, replaced)
}

#[test]
fn review_crash_child() {
    let Ok(dir) = std::env::var("MAGPIE_REVIEW_DIR") else { return };
    let kind = std::env::var("MAGPIE_REVIEW_KIND").unwrap();
    testing::CUT_ALL.set(true);
    let st = Store::open(&dir, crash_opts()).unwrap();
    for spans in crash_base() {
        st.write(spans).unwrap();
        st.commit().unwrap();
    }
    let plan = PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) };
    match testing::pack_now(&st, &plan, None).unwrap() {
        PackOutcome::Done(m) => assert_eq!(m.rows, 48),
        o => panic!("{o:?}"),
    }
    let (late, replaced) = crash_late();
    match kind.as_str() {
        "commit" => {
            st.write(vec![late]).unwrap();
            st.upsert(vec![replaced]).unwrap();
            st.delete_trace("t1").unwrap();
            testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
            let _ = st.commit();
        }
        "delete" => {
            testing::ABORT_IN_DELETE.store(true, Relaxed);
            let _ = st.delete_traces(&DeleteTraces::TraceIds(vec!["t1".into(), "t4".into()]));
        }
        "drop" => {
            testing::ABORT_IN_DROP.store(true, Relaxed);
            let _ = st.drop_before(HOUR);
        }
        _ => unreachable!(),
    }
    println!("the child did not stop");
}

#[test]
fn review_a_stop_between_the_two_commits_after_a_publish() {
    for kind in ["commit", "delete", "drop"] {
        let dir = Dir::new(&format!("review-crash-{kind}"));
        testing::CUT_ALL.set(true);
        let control = Store::open(dir.join("control"), crash_opts()).unwrap();
        let mut model = Model::default();
        for spans in crash_base() {
            control.write(spans.clone()).unwrap();
            for s in spans {
                model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
            }
        }
        control.commit().unwrap();
        let (late, replaced) = crash_late();
        match kind {
            "commit" => {
                control.write(vec![late.clone()]).unwrap();
                control.upsert(vec![replaced.clone()]).unwrap();
                control.delete_trace("t1").unwrap();
                model.spans.insert((late.trace_id.clone(), late.span_id.clone()), vec![late]);
                model.spans.insert((replaced.trace_id.clone(), replaced.span_id.clone()), vec![replaced]);
                model.spans.retain(|k, _| k.0 != "t1");
            }
            "delete" => {
                control.delete_traces(&DeleteTraces::TraceIds(vec!["t1".into(), "t4".into()])).unwrap();
                model.spans.retain(|k, _| k.0 != "t1" && k.0 != "t4");
            }
            _ => {
                control.drop_before(HOUR).unwrap();
                for copies in model.spans.values_mut() {
                    copies.retain(|c| c.started_at >= HOUR);
                }
                model.spans.retain(|_, c| !c.is_empty());
            }
        }
        control.commit().unwrap();
        let store = dir.join("stopped");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["review_crash_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_REVIEW_DIR", &store)
            .env("MAGPIE_REVIEW_KIND", kind)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{kind}: the child did not stop: {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let st = Store::open(&store, crash_opts()).unwrap_or_else(|e| panic!("{kind}: the store does not open: {e}"));
        let rule = testing::pack_rule(&st).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let spans = model.spans.values().map(Vec::len).sum::<usize>() as u64;
        println!("{kind}: after the open: {rule:?}; the model has {spans} spans; count {}", st.count(&Filter::default()).unwrap());
        assert_eq!(st.count(&Filter::default()).unwrap(), spans, "{kind}: every span once");
        same_reads(kind, &reads(&st, &model), &reads(&control, &model));
        as_written(kind, &st, &model);
        // The store goes on: a job, a reopen.
        let plan = PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) };
        let next = testing::pack_now(&st, &plan, None).unwrap();
        assert!(!matches!(next, PackOutcome::Failed(_)), "{kind}: {next:?}");
        same_reads(&format!("{kind}, after the next job"), &reads(&st, &model), &reads(&control, &model));
        st.close().unwrap();
        let st = Store::open(&store, crash_opts()).unwrap();
        testing::pack_rule(&st).unwrap();
        same_reads(&format!("{kind}, after a reopen"), &reads(&st, &model), &reads(&control, &model));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Small pages over the whole store (a list that stops early), sums and counts, after publishes that leave a mix of
// packed and live traces in many segments.
// ---------------------------------------------------------------------------------------------------------------

fn pages(st: &Store) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for sort in [Sort::Oldest, Sort::Newest] {
        for (name, filter) in [("all", Filter::default()), ("model", Filter { kind: Some("model_generation".into()), ..Default::default() }), ("from", Filter { from: Some(HOUR), to: Some(3 * HOUR), ..Default::default() })] {
            for limit in [1, 3, 5] {
                let (mut cursor, mut page) = (None, 0);
                loop {
                    let list = st.search_query(&SearchQuery { filter: filter.clone(), sort, limit, cursor: cursor.take(), preview_chars: Some(20) }).unwrap();
                    out.push((format!("search {name} {sort:?} limit {limit} page {page}"), format!("{:?}", list.spans)));
                    match list.next_cursor {
                        Some(c) => (cursor, page) = (Some(c), page + 1),
                        None => break,
                    }
                }
            }
            out.push((format!("count {name}"), st.count(&filter).unwrap().to_string()));
        }
        for limit in [1, 2, 5] {
            let (mut cursor, mut page) = (None, 0);
            loop {
                let list = st.find_traces(&TraceQuery { limit, sort, cursor: cursor.take(), ..Default::default() }).unwrap();
                let next = list.next_cursor.clone();
                out.push((format!("find_traces {sort:?} limit {limit} page {page}"), format!("{list:?}")));
                match next {
                    Some(c) => (cursor, page) = (Some(c), page + 1),
                    None => break,
                }
            }
        }
    }
    out
}

#[test]
fn review_small_pages_over_a_store_with_packed_and_live_traces() {
    let mut p = Pair::new("review-pages", true, true);
    let mut rng = Rng(5);
    let base = PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) };
    for round in 0..5 {
        traffic(&mut p, &mut rng, &format!("r{round}"), 8);
        p.commit();
        same_reads(&format!("round {round}, before the job"), &pages(p.packed()), &pages(p.control()));
        // The older half, then one more pack of one trace.
        for plan in [PackPlan { cutoff: 2 * HOUR, ..base.clone() }, PackPlan { close_at: 1, ..base.clone() }] {
            let out = testing::pack_now(p.packed(), &plan, None).unwrap();
            assert!(!matches!(out, PackOutcome::Failed(_) | PackOutcome::Cancelled(_)), "{out:?}");
            let rule = p.same(&format!("round {round}"));
            println!("round {round}: {rule:?}");
            same_reads(&format!("round {round}, after a job"), &pages(p.packed()), &pages(p.control()));
        }
    }
    p.reopen();
    same_reads("after a reopen", &pages(p.packed()), &pages(p.control()));
}

// ---------------------------------------------------------------------------------------------------------------
// A load with groups (bulk.rs) next to the thread of the jobs, and drops by time next to it.
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn review_a_load_with_groups_and_drops_next_to_the_thread_of_the_jobs() {
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let mut done = 0;
    for seed in 0..8u64 {
        let pieces = seed % 2 == 0;
        let dir = Dir::new(&format!("review-load-{seed}"));
        let dirs = [dir.join("packed"), dir.join("control")];
        testing::CUT_ALL.set(seed % 4 < 2);
        let base = options(pieces);
        let packed = Options { pack_after: Some(Duration::ZERO), ..base.clone() };
        // Many small groups, every third one slow: later groups are ready before earlier ones.
        testing::BULK.set(Some(testing::BulkLimits { workers: 3, text_bytes: 3_000, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 2, fail_group: 0 }));
        let a = Store::open(&dirs[0], packed.clone()).unwrap();
        testing::BULK.set(None);
        let b = Store::open(&dirs[1], base.clone()).unwrap();
        let mut p = Pair { stores: Some([a, b]), dirs, opts: [packed, base], model: Model::default(), _dir: dir };
        let mut rng = Rng(4000 + seed);
        for round in 0..5 {
            traffic(&mut p, &mut rng, &format!("r{round}"), 8);
            if round == 3 {
                // A drop of the first hour in both stores, while the thread packs.
                for st in p.stores.as_ref().unwrap() {
                    st.drop_before(HOUR).unwrap();
                }
                for copies in p.model.spans.values_mut() {
                    copies.retain(|c| c.started_at >= HOUR);
                }
                p.model.spans.retain(|_, c| !c.is_empty());
            }
            p.commit();
            p.same(&format!("seed {seed}, round {round}"));
        }
        let all = p.model.spans.values().map(Vec::len).sum::<usize>() as u64;
        let mut rule = testing::pack_rule(p.packed()).unwrap();
        for _ in 0..2000 {
            if rule.packed == all {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            rule = testing::pack_rule(p.packed()).unwrap();
        }
        let st = testing::pack_status(p.packed()).unwrap();
        println!("seed {seed}: {rule:?}; jobs done {}, cancelled {}, failed {}, nothing {}; groups {:?}", st.jobs_done, st.jobs_cancelled, st.jobs_failed, st.jobs_nothing, testing::bulk_counts(p.packed()));
        assert_eq!(st.jobs_failed, 0, "seed {seed}: {:?}", st.last_error);
        assert_eq!((rule.packed, rule.documents), (all, all), "seed {seed}");
        p.same(&format!("seed {seed}, at the end"));
        done += st.jobs_done;
    }
    assert!(done > 20, "too few jobs: {done}");
}
