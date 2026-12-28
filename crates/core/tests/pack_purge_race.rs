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
        "PURGE RACES: {looks} looks at {} stores, {purges} purges next to the jobs; jobs published {}, cancelled {}; packs made again by the thread {}, let go {}; pack files read by the last looks {found_before}",
        seeds().count(),
        total.jobs_done,
        total.jobs_cancelled,
        total.packs_again,
        total.packs_let_go
    );
    if std::env::var_os("PACK_RACE_SEEDS").is_none() {
        assert!(total.jobs_done >= 50, "too few jobs were published: {}", total.jobs_done);
        assert!(total.packs_again >= 10, "the thread made too few packs again: {}", total.packs_again);
        assert!(found_before >= 12, "the last looks read too few pack files: {found_before}");
    }
}
