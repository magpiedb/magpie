//! How long deleted spans wait on the disk with no purge. Copy this file to crates/core/examples/deleted.rs, then:
//! cargo run --release -p magpiedb --example deleted -- <new folder> <spans per commit> <commits> [large]
//! A store with 20,000 spans in one segment, then small commits; one commit stands for the 0.5 s of a server. Every 10th
//! commit deletes one trace, chosen by chance from all of them. A deleted span leaves the disk when the segment that held
//! it goes. `large`: a delete of 40% of the first 20,000 spans comes first.
use magpiedb::*;
use std::time::{Duration, Instant};

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (dir, per, commits) = (&a[1], a[2].parse::<i64>().unwrap(), a[3].parse::<i64>().unwrap());
    let o = Options { commit_interval: None, durability: Durability::None, min_free_bytes: Some(0), ..Default::default() };
    let st = Store::open(dir, o)?;
    let mut x = 88_172_645_463_325_252u64;
    let mut next = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let span = |trace: i64, i: i64, next: &mut dyn FnMut(u64) -> u64| -> Span {
        let words: Vec<String> = (0..60).map(|_| format!("w{}", next(1000) * next(30) / 30)).collect();
        serde_json::from_value(serde_json::json!({"traceId": format!("t{trace}"), "spanId": format!("s{i}"), "name": "chat", "kind": "model_generation", "startedAt": i * 50, "endedAt": i * 50 + 9, "input": words.join(" ")})).unwrap()
    };
    // The merges of a commit have ended: each that started has taken a segment away, and nothing changed for 3 ms.
    // (From `meta.json`: an open store shows a merge at its next commit.)
    let ids = || {
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(format!("{dir}/meta.json")).unwrap()).unwrap();
        meta["segments"].as_array().unwrap().iter().map(|s| s["segment_id"].as_str().unwrap().replace('-', "")).collect::<std::collections::HashSet<String>>()
    };
    let known = std::cell::RefCell::new((0, std::collections::HashSet::<String>::new())); // merges that ended, segments now
    let settle = || {
        let mut known = known.borrow_mut();
        let mut same = Instant::now();
        while same.elapsed() < Duration::from_millis(3) {
            let started = testing::MERGES_STARTED.load(std::sync::atomic::Ordering::Relaxed);
            let (now, from) = (ids(), Instant::now());
            if started > known.0 {
                while ids().is_superset(&now) && known.1.is_subset(&now) && from.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_micros(300));
                }
            }
            if started > known.0 || now != known.1 {
                (*known, same) = ((started, ids()), Instant::now());
            }
            std::thread::sleep(Duration::from_micros(300));
        }
    };
    let mut n = 20_000i64; // spans; a trace has 5
    st.write((0..n).map(|i| span(i / 5, i, &mut next)).collect::<Vec<_>>())?;
    st.commit()?;
    settle();
    if a.get(4).is_some() {
        st.delete_traces(&serde_json::from_value(serde_json::json!({"traceIds": (0..1600).map(|t| format!("t{t}")).collect::<Vec<_>>()})).unwrap())?;
    }
    let mut wait: Vec<(i64, String)> = vec![]; // the commit of the delete, the segment that holds the spans
    let (mut waited, mut most, mut large) = (vec![], 0, None);
    let mut gone = std::collections::HashSet::new();
    let first: Vec<String> = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| s.id.clone()).collect();
    for c in 0..commits {
        st.write((n..n + per).map(|i| span(i / 5, i, &mut next)).collect::<Vec<_>>())?;
        n += per;
        let trace = (c % 10 == 0).then(|| next((n / 5 - 2) as u64) as i64).filter(|t| (a.get(4).is_none() || *t >= 1600) && gone.insert(*t));
        if let Some(t) = trace {
            st.delete_trace(&format!("t{t}"))?;
        }
        st.commit()?;
        let segs = st.segments()?;
        if let Some(at) = trace.map(|t| t * 250) {
            // (None: the merge of this very commit took the spans out before this look.)
            if let Some(s) = segs.iter().find(|s| s.index == "spans" && s.deleted_docs > 0 && s.from.unwrap() <= at && at <= s.to.unwrap()) {
                wait.push((c, s.id.clone()));
            }
        }
        settle();
        let now = ids();
        most = most.max(segs.iter().filter(|s| s.index == "spans").map(|s| s.deleted_docs).sum::<u32>());
        wait.retain(|(from, id)| {
            let there = now.contains(id);
            if !there {
                waited.push(c - from);
            }
            there
        });
        if large.is_none() && !first.iter().any(|id| now.contains(id)) {
            large = Some(c + 1);
        }
    }
    waited.sort();
    let left = wait.len();
    let q = |p: f64| waited.get(((waited.len() as f64 * p) as usize).min(waited.len().saturating_sub(1))).map(|c| *c as f64 / 2.0);
    println!(
        "{}",
        serde_json::json!({"spans_per_commit": per, "spans_per_s": per * 2, "commits": commits, "stands_for_minutes": commits / 120, "large_delete_first": a.get(4).is_some(), "deletes_that_left_the_disk": waited.len(), "deletes_that_wait_at_the_end": left, "longest_wait_at_the_end_s": wait.iter().map(|w| (commits - w.0) as f64 / 2.0).fold(0.0, f64::max),
            "wait_s_p50": q(0.5), "wait_s_p95": q(0.95), "wait_s_max": q(1.0), "most_deleted_spans_on_disk": most, "first_segment_written_again_after_s": large.map(|c| c as f64 / 2.0)})
    );
    st.close()
}
