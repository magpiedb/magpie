//! An independent check of contracts on small traces. It reads `Span` values only. It does not call the step walk,
//! the scalar helpers of the engine, or the verdict code of `contracts.rs`.
//!
//! Run: `cargo test --release -p magpiedb --test contracts_oracle`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use magpiedb::*;
use serde_json::json;

fn dir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-contracts-oracle-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&d).unwrap();
    d
}

fn open(spans: Vec<Span>) -> (Store, PathBuf) {
    let d = dir();
    let st = Store::open(&d, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    st.write(spans).unwrap();
    st.commit().unwrap();
    (st, d)
}

fn tool(trace: &str, id: &str, name: &str, start: i64, end: Option<i64>, err: bool, order: Option<&str>) -> Span {
    let mut s = Span::new(trace, id, "tool_call", start);
    s.name = name.into();
    s.ended_at = end;
    if err {
        s.status = Status::Error;
    }
    if let Some(order) = order {
        s.attributes = Some(json!({"order_id": order, "passed": true}));
    }
    s
}

/// Spans of one trace, copies kept.
fn of<'a>(spans: &'a [Span], trace: &str) -> Vec<&'a Span> {
    spans.iter().filter(|s| s.trace_id == trace).collect()
}

fn failed_tool(s: &Span) -> bool {
    s.kind == "tool_call" && s.status == Status::Error
}

/// Forbid a failed tool call: FAIL when any span of the trace is one, else PASS.
fn forbid_failed(rows: &[&Span]) -> &'static str {
    if rows.iter().any(|s| failed_tool(s)) { "FAIL" } else { "PASS" }
}

/// Require check completed before refund with the same order id. A missing order or end is UNKNOWN.
fn refund_ok(rows: &[&Span]) -> &'static str {
    let refunds: Vec<&&Span> = rows.iter().filter(|s| s.name == "issue_refund").collect();
    if refunds.is_empty() {
        return "FAIL";
    }
    let mut unknown = false;
    for refund in refunds {
        let Some(order) = refund.attributes.as_ref().and_then(|a| a.get("order_id")).and_then(|v| v.as_str()) else {
            unknown = true;
            continue;
        };
        let Some(refund_start) = Some(refund.started_at) else { unreachable!() };
        let hit = rows.iter().any(|s| {
            s.name == "check_eligibility"
                && s.status != Status::Error
                && s.span_id != refund.span_id
                && s.ended_at.is_some_and(|end| end <= refund_start)
                && s.attributes.as_ref().and_then(|a| a.get("order_id")).and_then(|v| v.as_str()) == Some(order)
                && s.attributes.as_ref().and_then(|a| a.get("passed")).and_then(|v| v.as_bool()) == Some(true)
        });
        if !hit {
            let missing = rows.iter().any(|s| s.name == "check_eligibility" && (s.ended_at.is_none() || s.attributes.as_ref().and_then(|a| a.get("order_id")).is_none()));
            if missing {
                unknown = true;
            } else {
                return "FAIL";
            }
        }
    }
    if unknown { "UNKNOWN" } else { "PASS" }
}

fn cost_verdict(rows: &[&Span], budget: u64) -> &'static str {
    let model: Vec<&&Span> = rows.iter().filter(|s| s.kind == "model_generation").collect();
    if model.is_empty() || model.iter().any(|s| s.cost.is_none()) {
        return "UNKNOWN";
    }
    let sum: u128 = model.iter().map(|s| (s.cost.unwrap() * 1_000_000_000.0).round() as u128).sum();
    if sum > u128::from(budget) { "FAIL" } else { "PASS" }
}

fn verdict(st: &Store, c: serde_json::Value) -> String {
    let c = read_contract(c.to_string().as_bytes()).unwrap();
    match st.check_contract(&c).unwrap().verdict {
        Verdict::Pass => "PASS".into(),
        Verdict::Fail => "FAIL".into(),
        Verdict::Unknown => "UNKNOWN".into(),
    }
}

#[test]
fn oracle_agrees_on_forbid_refunds_and_cost() {
    let mut spans = vec![
        tool("t1", "tl1", "lookup", 10, Some(20), true, None),
        tool("t2", "tl2", "lookup", 10, Some(20), false, None),
        tool("refund-run", "c1", "check_eligibility", 10, Some(15), false, Some("order_1")),
        tool("refund-run", "f1", "issue_refund", 20, Some(25), false, Some("order_1")),
        tool("refund-run", "f2", "issue_refund", 30, Some(35), false, Some("order_2")),
        tool("tie", "a", "check_eligibility", 10, Some(20), false, Some("order_1")),
        tool("tie", "b", "issue_refund", 20, Some(30), false, Some("order_1")),
        tool("over", "a", "check_eligibility", 10, Some(21), false, Some("order_1")),
        tool("over", "b", "issue_refund", 20, Some(30), false, Some("order_1")),
    ];
    let mut under = Span::new("under", "m", "model_generation", 10);
    under.ended_at = Some(20);
    under.cost = Some(1.0);
    let mut over_cost = Span::new("overc", "m", "model_generation", 10);
    over_cost.ended_at = Some(20);
    over_cost.cost = Some(1.000000001);
    let mut missing = Span::new("missing", "m", "model_generation", 10);
    missing.ended_at = Some(20);
    spans.extend([under, over_cost, missing]);

    let (st, d) = open(spans.clone());
    for trace in ["t1", "t2"] {
        let want = forbid_failed(&of(&spans, trace));
        let got = verdict(&st, json!({"version": 1, "scope": {"traceId": trace}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}}));
        assert_eq!(got, want, "{trace}");
    }
    let refund = json!({
        "version": 1, "scope": {}, "mode": "require",
        "forEach": {"as": "refund", "span": {"kind": "tool_call", "name": "issue_refund"}},
        "predicate": {"steps": [{"span": {"kind": "tool_call", "name": "check_eligibility", "hasError": false, "attributes": {"passed": true}}, "completedBefore": "refund", "same": ["attributes.order_id"]}]}
    });
    for trace in ["refund-run", "tie", "over"] {
        let mut c = refund.clone();
        c["scope"] = json!({"traceId": trace});
        assert_eq!(verdict(&st, c), refund_ok(&of(&spans, trace)), "{trace}");
    }
    for (trace, budget) in [("under", 1_000_000_000u64), ("overc", 1_000_000_000), ("missing", 1_000_000_000)] {
        let want = cost_verdict(&of(&spans, trace), budget);
        let got = verdict(&st, json!({"version": 1, "scope": {"traceId": trace}, "mode": "forbid", "predicate": {"costAbove": {"span": {"kind": "model_generation"}, "nanos": budget}}}));
        assert_eq!(got, want, "{trace}");
    }
    // A later branch is refused even when the first branch matches.
    let bad = read_contract(br#"{"version":1,"scope":{},"mode":"forbid","predicate":{"anyOf":[[{"span":{"name":"lookup"}}],[]]}}"#).unwrap();
    let e = st.check_contract(&bad).unwrap_err().to_string();
    assert!(e.contains("a branch needs 1 to 16 steps"), "{e}");
    drop(st);
    let _ = std::fs::remove_dir_all(d);
}

/// The planted-fault cases: a tie, an overlap, and the second refund.
#[test]
fn the_cases_that_catch_a_wrong_rule() {
    let spans = vec![
        tool("tie", "a", "check", 10, Some(20), false, None),
        tool("tie", "b", "refund", 20, Some(30), false, None),
        tool("over", "a", "check", 10, Some(21), false, None),
        tool("over", "b", "refund", 20, Some(30), false, None),
        tool("refund-run", "c1", "check_eligibility", 10, Some(15), false, Some("order_1")),
        tool("refund-run", "f1", "issue_refund", 20, Some(25), false, Some("order_1")),
        tool("refund-run", "f2", "issue_refund", 30, Some(35), false, Some("order_2")),
    ];
    let (st, d) = open(spans);
    let complete = |trace: &str| {
        verdict(&st, json!({"version": 1, "scope": {"traceId": trace}, "mode": "require", "predicate": {"steps": [{"as": "check", "span": {"name": "check"}}, {"span": {"name": "refund"}, "completedAfter": "check"}]}}))
    };
    assert_eq!(complete("tie"), "PASS");
    assert_eq!(complete("over"), "FAIL");
    let refund = read_contract(
        br#"{"version":1,"scope":{"traceId":"refund-run"},"mode":"require","forEach":{"as":"refund","span":{"kind":"tool_call","name":"issue_refund"}},"predicate":{"steps":[{"span":{"kind":"tool_call","name":"check_eligibility","hasError":false,"attributes":{"passed":true}},"completedBefore":"refund","same":["attributes.order_id"]}]}}"#,
    )
    .unwrap();
    let r = st.check_contract(&refund).unwrap();
    assert_eq!(r.verdict, Verdict::Fail);
    assert_eq!(r.failures[0].anchor_span_id.as_deref(), Some("f2"));
    drop(st);
    let _ = std::fs::remove_dir_all(d);
}
