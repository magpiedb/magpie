//! The time of step search (ANU-109) on synthetic traces, with every answer checked. Ignored: a timed run needs a
//! quiet machine (root `AGENTS.md`, rule 2), so only the main session runs it, alone:
//!
//! `cargo test --release -p magpiedb --test steps_speed -- --ignored --nocapture`
//!
//! `STEPS_SPEED_TRACES` sets the number of traces (default 20,000; 5.375 spans each on average). Each trace is made by a
//! rule of its number `i`, so the answer of each query is known: a query whose count or step spans differ from the
//! rule fails the test, and its time is not printed. Limits: synthetic text, one machine, one size per run; the
//! bounds of `StepLimits::DEFAULT` (50,000 traces to check) refuse sizes above 62,500 traces for the count query
//! (80% of the traces have a call of `search`).

use std::time::Instant;

use magpiedb::*;
use serde_json::{json, Value};

const BASE: i64 = 1_700_000_000_000;

/// The spans of trace `i`: a root `run` (the word refund when `i % 3 == 0`), a child `plan`, `i % 5` calls of the
/// tool `search` under `plan`, a failed call of `book` when `i % 4 == 0` and its retry when `i % 8 == 0`, and a
/// model call under the root.
fn trace(i: u64) -> Vec<Span> {
    let (t, at) = (format!("t{i:07}"), BASE + i as i64 * 1000);
    let mk = |id: &str, parent: Option<&str>, kind: &str, name: &str, off: i64, input: &str| {
        let mut s = Span::new(t.as_str(), id, kind, at + off);
        s.parent_span_id = parent.map(str::to_string);
        s.name = name.to_string();
        s.ended_at = Some(at + off + 5);
        s.user_id = Some(format!("u{}", i % 50));
        s.input = input.to_string();
        s
    };
    let mut v = vec![
        mk("r", None, "agent_run", "run", 0, if i % 3 == 0 { "please refund my order" } else { "where is my order" }),
        mk("p", Some("r"), "agent_step", "plan", 10, "make a plan"),
    ];
    for j in 0..i % 5 {
        v.push(mk(&format!("s{j}"), Some("p"), "tool_call", "search", 20 + j as i64 * 10, "search the catalog"));
    }
    if i % 4 == 0 {
        let mut b = mk("b1", Some("p"), "tool_call", "book", 100, "book the flight");
        b.status = Status::Error;
        v.push(b);
        if i % 8 == 0 {
            v.push(mk("b2", Some("p"), "tool_call", "book", 110, "book the flight"));
        }
    }
    let mut m = mk("m", Some("r"), "model_generation", "", 200, "summarize");
    m.model = Some("gpt-x".into());
    v.push(m);
    v
}

/// A query, and for each trace number the step spans it must give (None: the trace must not match).
type Case = (&'static str, Value, fn(u64) -> Option<Vec<Vec<&'static str>>>);

fn cases() -> Vec<Case> {
    vec![
        ("order: refund, then a failed tool call", json!([{"span": {"text": {"words": "refund"}}}, {"span": {"kind": "tool_call", "hasError": true}}]), |i| {
            (i % 12 == 0).then(|| vec![vec!["r"], vec!["b1"]])
        }),
        ("tree: a failed tool call inside the step named run (2 levels)", json!([{"as": "run", "span": {"name": "run"}}, {"span": {"kind": "tool_call", "hasError": true}, "descendantOf": "run"}]), |i| {
            (i % 4 == 0).then(|| vec![vec!["r"], vec!["b1"]])
        }),
        ("count: the tool search 3 or more times", json!([{"span": {"name": "search"}, "count": {"min": 3}}]), |i| {
            (i % 5 >= 3).then(|| vec![["s0", "s1", "s2", "s3"][..(i % 5) as usize].to_vec()])
        }),
        ("none: a failed tool call with no retry of the same tool", json!([{"as": "fail", "span": {"kind": "tool_call", "hasError": true}}, {"span": {"kind": "tool_call"}, "after": "fail", "same": ["name"], "none": true}]), |i| {
            (i % 4 == 0 && i % 8 != 0).then(|| vec![vec!["b1"], vec![]])
        }),
    ]
}

#[test]
#[ignore]
fn step_search_speed() -> Result<()> {
    let n: u64 = std::env::var("STEPS_SPEED_TRACES").map_or(20_000, |v| v.parse().expect("a number of traces"));
    let dir = std::env::temp_dir().join(format!("magpie-steps-speed-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("a new folder");
    let st = Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() })?;
    let mut spans = 0;
    for chunk in (0..n).collect::<Vec<_>>().chunks(2_000) {
        let batch: Vec<Span> = chunk.iter().flat_map(|i| trace(*i)).collect();
        spans += batch.len();
        st.write(batch)?;
    }
    st.commit()?;
    println!("steps speed: {n} traces, {spans} spans");
    for (name, steps, want) in cases() {
        let q = |limit: usize| -> TraceQuery {
            serde_json::from_value(json!({"steps": steps, "sort": "oldest", "limit": limit})).expect("a trace query")
        };
        let expect: Vec<(String, Vec<Vec<String>>)> = (0..n)
            .filter_map(|i| want(i).map(|s| (format!("t{i:07}"), s.into_iter().map(|x| x.into_iter().map(String::from).collect()).collect())))
            .collect();
        // The whole answer once (every row), checked; then the timed runs of the first page (limit 50), each
        // checked too.
        let all = st.find_traces(&q(10_000.min(expect.len().max(1))))?;
        assert_eq!(all.count as usize, expect.len(), "{name}: count");
        let got: Vec<(String, Vec<Vec<String>>)> = all.traces.into_iter().map(|t| (t.trace_id, t.step_spans.expect("step spans"))).collect();
        assert_eq!(got[..], expect[..got.len()], "{name}: rows");
        let mut times = Vec::new();
        for _ in 0..6 {
            let t0 = Instant::now();
            let page = st.find_traces(&q(50))?;
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(page.count as usize, expect.len(), "{name}: count");
            let ids: Vec<&str> = page.traces.iter().map(|t| t.trace_id.as_str()).collect();
            let want_ids: Vec<&str> = expect.iter().take(50).map(|e| e.0.as_str()).collect();
            assert_eq!(ids, want_ids, "{name}: page");
        }
        times.remove(0);
        times.sort_by(f64::total_cmp);
        println!("steps speed: {name}: {} traces (checked); first page of 50, 5 runs after 1 warm-up: best {:.1} ms, median {:.1} ms", expect.len(), times[0], times[2]);
    }
    st.close()?;
    std::fs::remove_dir_all(&dir).ok();
    Ok(())
}
