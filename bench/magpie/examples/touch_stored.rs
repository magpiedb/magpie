//! What a commit costs when it touches traces that are stored already (F187). Three cases, on made-up spans:
//!
//! - `append`: 20,000 stored traces of 10 spans; 10 commits, each with one new span on 2,000 of them.
//! - `live`: as `append`, by the writer that loaded the traces: its cache has their facts.
//! - `again`: 200,000 stored spans written again by `upsert`, 4 writers, one commit (an import that runs twice).
//!
//! In `append` and `again` the store is opened again before the timed part: the writer's cache of facts is empty, as after a restart, or for
//! a trace that fell out of the cache. Prints the times and the parts of the commits; checks the count of the spans.
//!
//!     cargo run --release -p magpie-bench --example touch_stored -- append|live|again [scratch folder]

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::{testing, Durability, Options, Span, Store};

const TRACES: usize = 20_000;
const SPANS: usize = 10;

fn span(trace: usize, i: usize) -> Span {
    // Span ids in no order, as OpenTelemetry makes them.
    let id = (trace as u64 * 1_000 + i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut s = Span::new(format!("trace-{trace:08}"), format!("{id:016x}"), ["tool_call", "model_generation"][i % 2], 1_760_000_000_000 + (trace * 100 + i) as i64);
    s.input = format!("question {trace} step {i} word{}", (trace * 31 + i * 7) % 5_000);
    s.output = format!("answer {i} of {trace}");
    s.name = format!("step {}", i % 10);
    s.model = (i % 2 == 1).then(|| "model-a".to_string());
    s.user_id = Some(format!("user-{}", trace % 997));
    s.session_id = Some(format!("session-{}", trace / 5));
    (s.service, s.environment, s.tags) = (Some("api".into()), Some("prod".into()), vec!["a".into(), "b".into()]);
    s.ended_at = Some(s.started_at + 5);
    s
}

fn traces(from: usize, n: usize) -> Vec<Span> {
    (from..from + n).flat_map(|t| (0..SPANS).map(move |i| span(t, i))).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let case = args.first().map(String::as_str).unwrap_or_default();
    assert!(matches!(case, "append" | "live" | "again"), "usage: touch_stored append|live|again [scratch folder]");
    let root = args.get(1).map_or_else(std::env::temp_dir, Into::into);
    let dir = root.join(format!("magpie-touch-stored-{}", std::process::id()));
    let open = || Store::open(&dir, Options { durability: Durability::None, commit_interval: None, pieces: false, ..Default::default() }).unwrap();
    let mut st = open();
    for from in (0..TRACES).step_by(500) {
        st.write(traces(from, 500)).unwrap();
    }
    st.commit().unwrap();
    if case != "live" {
        st.close().unwrap();
        st = open();
    }
    std::thread::sleep(Duration::from_secs(3)); // the merges of the load
    let before = testing::commit_times();
    let mut commits = Vec::new();
    let all = Instant::now();
    if case != "again" {
        for c in 0..10 {
            st.write((c..TRACES).step_by(10).map(|t| span(t, SPANS)).collect::<Vec<_>>()).unwrap();
            let t = Instant::now();
            st.commit().unwrap();
            commits.push(t.elapsed().as_millis());
        }
    } else {
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| loop {
                    let from = next.fetch_add(100, Relaxed);
                    if from >= TRACES {
                        break;
                    }
                    st.upsert(traces(from, 100)).unwrap();
                });
            }
        });
        let t = Instant::now();
        st.commit().unwrap();
        commits.push(t.elapsed().as_millis());
    }
    let all = all.elapsed().as_millis();
    let after = testing::commit_times();
    let want = TRACES * SPANS + if case != "again" { TRACES } else { 0 };
    assert_eq!(st.span_count() as usize, want, "a wrong count of spans");
    commits.sort_unstable();
    println!("{case}: {all} ms in all; the commits, sorted: {commits:?} ms");
    for (i, name) in testing::COMMIT_TIME_NAMES.iter().enumerate().take(17).skip(1) {
        let ms = (after[i] - before[i]) / 1_000_000;
        if ms >= 20 {
            println!("{ms:>8} ms  {name}");
        }
    }
    st.close().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
