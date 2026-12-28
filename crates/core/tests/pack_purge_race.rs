//! The tight pack, gate 8: purges, deletes and drops by time race with the thread of the jobs, which also makes
//! packs again (ANU-157; docs/pack-design.md section 9; docs/agent-pack-purge.md). Only in a build with the test
//! format. The switches of the thread are for the whole process: this test has a file of its own.
//!
//! The thread starts a job every 2 ms, and after each job it makes again the packs with more than a third of
//! their rows dead. Next to it: runs with planted words, replaced spans, deleted traces, `drop_before` with a
//! rising cutoff ("retention next to a job"), purges, a delete DURING a purge, reopens. THE RULES: every read and
//! every count of a word is the one of the control at each look; and after the last purge no file of the closed
//! store has a planted word.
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
include!("pack_purge_support/scan.rs");

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_RACE_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_RACE_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..12,
    }
}

/// A run with a planted word in its first input (every step sends it again) and in each output.
fn planted(trace: &str, hour: i64, word: &str, steps: usize) -> Vec<Span> {
    let mut history = format!("the rules of {trace} with {word} in them. ");
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("{trace}-s{i:02}"), "model_generation", hour * HOUR + i as i64 * 1000);
            s.ended_at = Some(s.started_at + 5);
            s.session_id = Some("s1".into());
            let said = format!("step {i} says {word} again. ");
            (s.input, s.output) = (history.clone(), said.clone());
            if i == 0 {
                s.attributes = Some(serde_json::json!({ "note": format!("with {word}") }));
            }
            history.push_str(&said);
            s
        })
        .collect()
}

fn delete_traces(p: &mut Pair, ids: &[String]) {
    for st in p.stores.as_ref().unwrap() {
        st.delete_traces(&DeleteTraces::TraceIds(ids.to_vec())).unwrap();
    }
    p.model.spans.retain(|k, _| !ids.contains(&k.0));
}

/// The count of the spans with a word, in both stores, inside `not` too.
fn same_count(p: &Pair, word: &str, when: &str) -> u64 {
    let has = Filter { text: Some(Text::Words(word.to_string())), ..Default::default() };
    let not = Filter { not: Some(Box::new(has.clone())), ..Default::default() };
    let want = p.control().count(&has).unwrap();
    assert_eq!(p.packed().count(&has).unwrap(), want, "{when}: the count of {word}");
    assert_eq!(p.packed().count(&not).unwrap(), p.control().count(&not).unwrap(), "{when}: the count of not {word}");
    want
}

#[test]
fn purges_deletes_and_drops_race_with_the_thread_of_the_jobs() {
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let mut total = testing::PackStatus::default();
    let (mut looks, mut purges, mut found_before) = (0, 0, 0);
    for seed in seeds() {
        let (pieces, cut_all) = (seed % 2 == 0, seed % 4 < 2);
        let base = Options { durability: if seed % 3 == 0 { Durability::Os } else { Durability::None }, ..options(pieces) };
        let packed = Options { pack_after: Some(Duration::ZERO), commit_interval: (seed % 2 == 1).then(|| Duration::from_millis(3)), ..base.clone() };
        let mut p = Pair::with(&format!("purge-race-{seed}"), base, Some(packed), cut_all);
        let mut rng = Rng(7000 + seed);
        let root = p.dirs[0].clone();
        let add = |total: &mut testing::PackStatus, p: &Pair| {
            let st = testing::pack_status(p.packed()).unwrap();
            assert_eq!((st.jobs_failed, st.again_failed), (0, 0), "seed {seed}: a job or a pack that is made again failed: {:?}", st.last_error);
            total.jobs_done += st.jobs_done;
            total.jobs_cancelled += st.jobs_cancelled;
            total.packs_again += st.packs_again;
            total.packs_again_rule += st.packs_again_rule;
            total.packs_let_go += st.packs_let_go;
        };
        // The planted runs that live now, each with its word.
        let mut secrets: Vec<(String, &str)> = Vec::new();
        let mut cutoff = 0;
        for round in 0..6 {
            traffic(&mut p, &mut rng, &format!("r{round}"), 5);
            // Two planted runs a round, in hours that a later drop takes or leaves.
            for k in 0..2 {
                let (trace, word) = (format!("sec{round}x{k}"), PLANTED[(round * 2 + k) % PLANTED.len()]);
                p.write(planted(&trace, (round as i64 + k as i64 * 3) % 7, word, 3 + rng.below(4)), false);
                secrets.push((trace, word));
            }
            p.commit();
            std::thread::sleep(Duration::from_millis(rng.below(12) as u64));
            let when = format!("seed {seed}, round {round}");
            // A delete of a planted run and of some other traces: the answers of the control at once.
            if secrets.len() > 2 {
                let (gone, _) = secrets.remove(rng.below(secrets.len()));
                let mut ids = vec![gone];
                let known = p.model.traces();
                ids.extend((0..rng.below(4)).map(|_| known[rng.below(known.len())].clone()));
                secrets.retain(|s| !ids.contains(&s.0));
                delete_traces(&mut p, &ids);
                p.same(&format!("{when}, right after a delete"));
            }
            // A drop by time with a rising cutoff, next to the jobs: whole packs go at its commit.
            if round % 2 == 1 {
                cutoff += HOUR;
                for st in p.stores.as_ref().unwrap() {
                    st.drop_before(cutoff).unwrap();
                }
                for copies in p.model.spans.values_mut() {
                    copies.retain(|c| c.started_at >= cutoff);
                }
                p.model.spans.retain(|_, copies| !copies.is_empty());
                let live = p.model.traces();
                secrets.retain(|s| live.contains(&s.0));
                p.same(&format!("{when}, right after a drop"));
            }
            // A purge next to the jobs; in some rounds a delete of a planted run DURING the purge.
            if rng.one_in(2) {
                let late = (secrets.len() > 1 && rng.one_in(2)).then(|| secrets.remove(0).0);
                let (st, wait) = (p.packed(), rng.below(3) as u64);
                std::thread::scope(|scope| {
                    let purge = scope.spawn(|| st.purge_deleted().unwrap());
                    if let Some(id) = &late {
                        std::thread::sleep(Duration::from_millis(wait));
                        st.delete_traces(&DeleteTraces::TraceIds(vec![id.clone()])).unwrap();
                    }
                    purge.join().unwrap();
                });
                if let Some(id) = late {
                    p.control().delete_traces(&DeleteTraces::TraceIds(vec![id.clone()])).unwrap();
                    p.model.spans.retain(|k, _| k.0 != id);
                }
                p.control().purge_deleted().unwrap();
                purges += 1;
            }
            p.commit();
            p.same(&when);
            for (_, word) in &secrets {
                same_count(&p, word, &when);
            }
            for word in PLANTED {
                same_count(&p, word, &when);
            }
            looks += 1;
            if round % 3 == 1 {
                add(&mut total, &p);
                p.reopen();
                p.same(&format!("{when}, after a reopen"));
            }
        }
        // The end: every planted run that is left is deleted; one of them while the purge runs. Then the purge again.
        let last = secrets.pop().map(|s| s.0);
        let ids: Vec<String> = secrets.drain(..).map(|s| s.0).collect();
        delete_traces(&mut p, &ids);
        {
            // Before the purge, the closed look is not possible; the count says that the words are found by no search.
            let st = p.packed();
            std::thread::scope(|scope| {
                let purge = scope.spawn(|| st.purge_deleted().unwrap());
                if let Some(id) = &last {
                    st.delete_traces(&DeleteTraces::TraceIds(vec![id.clone()])).unwrap();
                }
                purge.join().unwrap();
            });
        }
        if let Some(id) = last {
            p.control().delete_traces(&DeleteTraces::TraceIds(vec![id.clone()])).unwrap();
            p.model.spans.retain(|k, _| k.0 != id);
        }
        for word in PLANTED {
            assert_eq!(same_count(&p, word, "at the end"), 0, "seed {seed}: {word} is still found by a search");
        }
        p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        p.same(&format!("seed {seed}, after the last purge"));
        add(&mut total, &p);
        // The store is closed while its thread may run a job: the files that it leaves. No file has a planted word.
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        let (places, looked) = found(&root, &PLANTED);
        assert!(places.is_empty(), "seed {seed}: a planted word is in a file of the closed store after the last purge: {places:#?}");
        found_before += looked.packs;
        p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
        p.same(&format!("seed {seed}, after the last reopen"));
    }
    println!(
        "PURGE RACES: {looks} looks at {} stores, {purges} purges next to the jobs; jobs published {}, cancelled {}; packs made again {}, of them by a round of the rule (the thread) {}, let go {}; pack files read by the last looks {found_before}",
        seeds().count(),
        total.jobs_done,
        total.jobs_cancelled,
        total.packs_again,
        total.packs_again_rule,
        total.packs_let_go
    );
    if std::env::var_os("PACK_RACE_SEEDS").is_none() {
        assert!(total.jobs_done >= 50, "too few jobs were published: {}", total.jobs_done);
        assert!(total.packs_again_rule >= 10, "the thread made too few packs again: {}", total.packs_again_rule);
        assert!(found_before >= 12, "the last looks read too few pack files: {found_before}");
    }
}

/// Retention next to a job: the retention timer of the store (`Options::retention`, set while the store runs) drops
/// the old runs while the thread of the jobs packs and makes packs again. The answers are those of a control with
/// the same retention, the packs of the old runs go, and after a purge no file has their planted word.
#[test]
fn the_retention_timer_drops_packed_runs_next_to_the_thread_of_the_jobs() {
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    const DAY: i64 = 24 * HOUR;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    for pieces in [true, false] {
        let base = Options { durability: Durability::Os, ..options(pieces) };
        let packed = Options { pack_after: Some(Duration::ZERO), commit_interval: Some(Duration::from_millis(3)), ..base.clone() };
        let mut p = Pair::with(&format!("retention-{pieces}"), base, Some(packed), true);
        let mut rng = Rng(555);
        let root = p.dirs[0].clone();
        // Old runs (100 days), with a planted word; runs of 50 days; new runs.
        let [old_word, kept_word, ..] = PLANTED;
        for t in 0..6 {
            let spans = run(&mut rng, &format!("old{t}"), 5, now - 100 * DAY + t * HOUR);
            p.write(spans, false);
        }
        p.write(planted("oldsecret", 0, old_word, 5).into_iter().map(|mut s| { s.started_at += now - 100 * DAY; s.ended_at = Some(s.started_at + 5); s }).collect(), false);
        for t in 0..6 {
            let spans = run(&mut rng, &format!("mid{t}"), 5, now - 50 * DAY + t * HOUR);
            p.write(spans, false);
        }
        p.write(planted("midsecret", 0, kept_word, 5).into_iter().map(|mut s| { s.started_at += now - 50 * DAY; s.ended_at = Some(s.started_at + 5); s }).collect(), false);
        p.commit();
        // The thread packs them: wait for the first packs.
        let all = |p: &Pair| p.model.spans.values().map(Vec::len).sum::<usize>() as u64;
        let wait_packed = |p: &Pair, what: &str| {
            for _ in 0..4000 {
                let rule = testing::pack_rule(p.packed()).unwrap();
                if rule.packed == all(p) && rule.documents == all(p) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("pieces {pieces}: {what}: the thread did not pack every span");
        };
        wait_packed(&p, "before the retention");
        p.same("all packed");
        assert!(same_count(&p, old_word, "packed") >= 5);
        // The retention of 60 days, set in both stores: the timer looks at once and drops the runs of 100 days. New
        // runs come in while it does.
        for st in p.stores.as_ref().unwrap() {
            st.set_retention(Some(Duration::from_secs(60 * 24 * 3600))).unwrap();
        }
        for t in 0..4 {
            let spans = run(&mut rng, &format!("new{t}"), 4, now - DAY + t * HOUR);
            p.write(spans, false);
            p.commit();
        }
        p.model.spans.retain(|_, copies| copies[0].started_at >= now - 70 * DAY);
        let want = all(&p);
        for st in p.stores.as_ref().unwrap() {
            let mut n = st.count(&Filter::default()).unwrap();
            for _ in 0..4000 {
                if n == want {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
                n = st.count(&Filter::default()).unwrap();
            }
            assert_eq!(n, want, "pieces {pieces}: the retention timer did not drop the old runs");
        }
        p.same("after the drop of the timer");
        assert_eq!(same_count(&p, old_word, "dropped"), 0);
        assert!(same_count(&p, kept_word, "dropped") >= 5);
        wait_packed(&p, "after the retention");
        // Every pack that the commit names has a live row, some time after the drop: the drop commit lets a pack
        // with none go, and the thread lets go what an open finished.
        let mut status = testing::pack_status(p.packed()).unwrap();
        for _ in 0..4000 {
            if status.rows_dead * 3 <= status.rows {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            status = testing::pack_status(p.packed()).unwrap();
        }
        assert!(status.jobs_failed == 0 && status.again_failed == 0, "{status:?}");
        assert!(status.rows_dead * 3 <= status.rows, "pieces {pieces}: the packs of the dropped runs are still there: {status:?}");
        p.same("some time after the drop");
        // The purge, a close, and the look at every file.
        p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        p.same("purged");
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        let (places, looked) = found(&root, &[old_word]);
        assert!(places.is_empty(), "pieces {pieces}: the word of a dropped run is in a file after the purge: {places:#?}");
        assert!(looked.packs >= 1, "{looked:?}");
        let (places, _) = found(&root, &[kept_word]);
        assert!(places.iter().any(|x| x.starts_with("a row of a pack")), "the word of a run that stays is in its pack: {places:?}");
    }
}
