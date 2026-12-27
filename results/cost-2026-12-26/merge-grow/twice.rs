//! What the merges write when each span is written twice: at its start, and again with its answer when it ends. Copy this
//! file to crates/core/examples/twice.rs, then:
//! cargo run --release -p magpiedb --example twice -- <new folder> <spans per commit> <commits> <commits between start and end; 0: once>
//! A store with 20,000 spans in one segment, then small commits; one commit stands for the 0.5 s of a server.
use magpiedb::*;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize| a[i].parse::<i64>().unwrap();
    let (per, commits, later) = (n(2), n(3), n(4));
    let st = Store::open(&a[1], Options { commit_interval: None, durability: Durability::None, min_free_bytes: Some(0), ..Default::default() })?;
    let mut x = 88_172_645_463_325_252u64;
    let mut next = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let mut span = |i: i64, ended: bool| -> Span {
        let mut words = || (0..60).map(|_| format!("w{}", next(1000) * next(30) / 30)).collect::<Vec<_>>().join(" ");
        let mut s = serde_json::json!({"traceId": format!("t{}", i / 5), "spanId": format!("s{i}"), "name": "chat", "kind": "model_generation", "startedAt": i * 50, "input": words()});
        if ended {
            (s["endedAt"], s["output"]) = ((i * 50 + 9).into(), words().into());
        }
        serde_json::from_value(s).unwrap()
    };
    // The segments of the span index, from its `meta.json`.
    let ids = || {
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(format!("{}/meta.json", a[1])).unwrap()).unwrap();
        meta["segments"].as_array().unwrap().iter().map(|s| s["segment_id"].to_string()).collect::<std::collections::HashSet<String>>()
    };
    let wrote = || std::fs::read_to_string("/proc/self/io").unwrap().split_whitespace().nth(3).unwrap().parse::<u64>().unwrap() / 1_000_000;
    let mut at = 20_000i64;
    st.write((0..at).map(|i| span(i, true)).collect::<Vec<_>>())?;
    st.commit()?;
    std::thread::sleep(Duration::from_millis(500));
    let (first, start) = (wrote(), at);
    let (mut quarters, mut segments, mut most, mut old) = (vec![], 0, 0, 0);
    for c in 0..commits {
        let mut batch: Vec<Span> = (at..at + per).map(|i| span(i, later == 0)).collect();
        at += per;
        if later > 0 && c >= later {
            let from = start + (c - later) * per;
            batch.extend((from..from + per).map(|i| span(i, true)));
        }
        st.upsert(batch)?;
        let (before, was) = (testing::MERGES_STARTED.load(Relaxed), ids());
        st.commit()?;
        // The merges of the span index end before the next commit, as most do in the 0.5 s of a server.
        std::thread::sleep(Duration::from_millis(2));
        if testing::MERGES_STARTED.load(Relaxed) > before {
            let from = std::time::Instant::now();
            while was.is_subset(&ids()) && from.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let spans: Vec<u32> = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| s.deleted_docs).collect();
        (segments, most, old) = (segments + spans.len(), most.max(spans.len()), old.max(spans.iter().sum::<u32>()));
        if (c + 1) % (commits / 4) == 0 {
            quarters.push(wrote() - first);
        }
    }
    println!(
        "{}",
        serde_json::json!({"spans_per_s": per * 2, "stands_for_minutes": commits / 120, "seconds_from_start_to_end": later as f64 / 2.0, "written_mb": quarters.last(), "written_mb_after_each_quarter": quarters, "span_segments_avg": (segments as f64 / commits as f64 * 10.0).round() / 10.0, "span_segments_max": most, "most_old_versions_on_disk": old})
    );
    st.close()
}
