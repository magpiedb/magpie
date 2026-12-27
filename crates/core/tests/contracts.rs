//! Executable trace contracts: a JSON rule, checked on the committed traces, answers PASS, FAIL or UNKNOWN.
//!
//! Each test is one rule of the design. The data is made so that only that rule gives the answer.
//!
//! Run: `cargo test --release -p magpiedb --test contracts`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

use magpiedb::*;
use serde_json::{json, Value};

fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-contracts-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&d).expect("a new folder");
    d
}

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

struct Fixture {
    st: Store,
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str, spans: Vec<Span>) -> Fixture {
        let dir = dir(tag);
        let st = Store::open(&dir, opts()).unwrap();
        st.write(spans).unwrap();
        st.commit().unwrap();
        Fixture { st, dir }
    }

    fn check(&self, c: Value) -> CheckReport {
        let c: Contract = read_contract(c.to_string().as_bytes()).expect("a contract");
        self.st.check_contract(&c).unwrap()
    }

    fn err(&self, c: Value) -> String {
        match read_contract(c.to_string().as_bytes()) {
            Err(e) => e.to_string(),
            Ok(c) => self.st.check_contract(&c).unwrap_err().to_string(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn span(trace: &str, id: &str, kind: &str, name: &str, start: i64, end: Option<i64>) -> Span {
    let mut s = Span::new(trace, id, kind, start);
    s.name = name.to_string();
    s.ended_at = end;
    s
}

fn tool(trace: &str, id: &str, name: &str, start: i64, end: i64) -> Span {
    span(trace, id, "tool_call", name, start, Some(end))
}

fn refund_contract() -> Value {
    json!({
        "version": 1,
        "scope": {},
        "minTraces": 1,
        "mode": "require",
        "forEach": {"as": "refund", "span": {"kind": "tool_call", "name": "issue_refund"}},
        "predicate": {"steps": [{
            "span": {"kind": "tool_call", "name": "check_eligibility", "hasError": false, "attributes": {"passed": true}},
            "completedBefore": "refund",
            "same": ["attributes.order_id"]
        }]}
    })
}

fn eligibility(trace: &str, id: &str, order: &str, start: i64, end: i64, passed: bool) -> Span {
    let mut s = tool(trace, id, "check_eligibility", start, end);
    s.attributes = Some(json!({"order_id": order, "passed": passed}));
    s
}

fn refund(trace: &str, id: &str, order: Option<&str>, start: i64, end: i64) -> Span {
    let mut s = tool(trace, id, "issue_refund", start, end);
    if let Some(order) = order {
        s.attributes = Some(json!({"order_id": order}));
    }
    s
}

/// One approved refund does not approve another refund of the same trace.
#[test]
fn two_refunds_need_their_own_prerequisite() {
    let f = Fixture::new(
        "refunds",
        vec![
            eligibility("refund-run", "c1", "order_1", 10, 15, true),
            refund("refund-run", "f1", Some("order_1"), 20, 25),
            refund("refund-run", "f2", Some("order_2"), 30, 35),
        ],
    );
    let r = f.check(refund_contract());
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!((r.scoped_traces, r.checked_traces, r.passed_traces, r.failed_traces, r.unknown_traces), (1, 1, 0, 1, 0));
    assert_eq!(r.failures.len(), 1);
    assert_eq!(r.failures[0].anchor_span_id.as_deref(), Some("f2"));
    assert_eq!(r.failures[0].code, EvidenceCode::RequirementMissing);
    assert!(r.failures[0].step_spans.is_empty());

    let f = Fixture::new(
        "refunds-ok",
        vec![
            eligibility("refund-run", "c1", "order_1", 10, 15, true),
            refund("refund-run", "f1", Some("order_1"), 20, 25),
            eligibility("refund-run", "c2", "order_2", 26, 30, true),
            refund("refund-run", "f2", Some("order_2"), 30, 35),
        ],
    );
    let r = f.check(refund_contract());
    assert_eq!(r.verdict, Verdict::Pass, "{r:?}");

    let f = Fixture::new(
        "refunds-missing",
        vec![
            eligibility("refund-run", "c1", "order_1", 10, 15, true),
            refund("refund-run", "f1", Some("order_1"), 20, 25),
            refund("refund-run", "f2", None, 30, 35),
        ],
    );
    let r = f.check(refund_contract());
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.unknowns[0].anchor_span_id.as_deref(), Some("f2"));
    assert_eq!(r.unknowns[0].code, EvidenceCode::MissingScalar);
}

/// A forbid matches a failed tool call. The shared example store has that call only on t1.
#[test]
fn forbid_failed_tool_and_verify() {
    let mut failed = tool("t1", "tl1", "lookup", 1700, 1900);
    failed.status = Status::Error;
    let f = Fixture::new(
        "forbid",
        vec![
            span("t1", "r1", "agent_run", "chat", 1000, Some(5000)),
            failed,
            span("t2", "r2", "agent_run", "chat", 2000, Some(3000)),
            tool("t3", "tl3", "lookup", 3100, 3200),
        ],
    );
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "forbid",
        "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}
    }));
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!((r.scoped_traces, r.passed_traces, r.failed_traces, r.unknown_traces), (3, 2, 1, 0));
    assert_eq!(r.failures[0].trace_id, "t1");
    assert_eq!(r.failures[0].step_spans, vec![vec!["tl1".to_string()]]);

    let q: VerifyQuery = read_verify(
        json!({
            "contract": {
                "version": 1,
                "scope": {},
                "mode": "forbid",
                "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}
            },
            "knownFailures": ["t1"],
            "knownSuccesses": ["t2", "t3"]
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let v = f.st.verify_contract(&q).unwrap();
    assert_eq!(v.verdict, Verdict::Pass, "{v:?}");
    assert_eq!(v.caught, vec!["t1".to_string()]);
    assert_eq!(v.true_negatives, vec!["t2".to_string(), "t3".to_string()]);
    assert_eq!(v.recall, Some(Recall { numerator: 1, denominator: 1 }));
    assert_eq!(v.false_positive_count, 0);
    assert_eq!(v.check.verdict, Verdict::Fail);
}

/// Completion is the end, not the start. Equal end and start hold. Overlap does not.
#[test]
fn completed_before_uses_the_end() {
    let mut a = tool("tie", "a", "check", 10, 20);
    a.ended_at = Some(20);
    let b = tool("tie", "b", "refund", 20, 30);
    let mut overlap = tool("over", "a", "check", 10, 21);
    overlap.ended_at = Some(21);
    let c = tool("over", "b", "refund", 20, 30);
    let f = Fixture::new("complete", vec![a, b, overlap, c]);
    let q = |trace: &str| {
        json!({
            "version": 1,
            "scope": {"traceId": trace},
            "mode": "require",
            "predicate": {"steps": [
                {"as": "check", "span": {"name": "check"}},
                {"span": {"name": "refund"}, "completedAfter": "check"}
            ]}
        })
    };
    assert_eq!(f.check(q("tie")).verdict, Verdict::Pass);
    assert_eq!(f.check(q("over")).verdict, Verdict::Fail);
    // `completedBefore` keeps its rows by start, so the end is the decision. A start order would pass the overlap.
    let before = |trace: &str| {
        json!({
            "version": 1,
            "scope": {"traceId": trace},
            "mode": "require",
            "predicate": {"steps": [
                {"as": "refund", "span": {"name": "refund"}},
                {"span": {"name": "check"}, "completedBefore": "refund"}
            ]}
        })
    };
    assert_eq!(f.check(before("tie")).verdict, Verdict::Pass);
    assert_eq!(f.check(before("over")).verdict, Verdict::Fail);

    let found = f
        .st
        .find_traces(&serde_json::from_value(json!({
            "filter": {"traceId": "tie"},
            "steps": [
                {"as": "check", "span": {"name": "check"}},
                {"span": {"name": "refund"}, "completedAfter": "check"}
            ],
            "limit": 10
        }))
        .unwrap())
        .unwrap();
    assert_eq!(found.count, 1);
    assert_eq!(found.traces[0].step_spans.as_ref().unwrap(), &vec![vec!["a".to_string()], vec!["b".to_string()]]);
}

/// A missing end is no match for an ordinary query, and UNKNOWN for a contract.
#[test]
fn missing_end_is_unknown_only_for_a_contract() {
    let a = tool("run", "a", "check", 10, 20);
    let mut a = a;
    a.ended_at = None;
    let b = tool("run", "b", "refund", 30, 40);
    let f = Fixture::new("open", vec![a, b]);
    let found = f
        .st
        .find_traces(&serde_json::from_value(json!({
            "steps": [
                {"as": "check", "span": {"name": "check"}},
                {"span": {"name": "refund"}, "completedAfter": "check"}
            ],
            "limit": 10
        }))
        .unwrap())
        .unwrap();
    assert_eq!(found.count, 0);
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "require",
        "predicate": {"steps": [
            {"as": "check", "span": {"name": "check"}},
            {"span": {"name": "refund"}, "completedAfter": "check"}
        ]}
    }));
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.unknowns[0].code, EvidenceCode::MissingEnd);
}

/// The first branch that holds is the answer. Both branches matching still names branch 0.
#[test]
fn any_of_keeps_the_first_branch() {
    let f = Fixture::new("or", vec![tool("run", "a", "lookup", 10, 20), tool("run", "b", "retry_payment", 30, 40)]);
    let found = f
        .st
        .find_traces(&serde_json::from_value(json!({
            "anyOf": [
                [{"span": {"name": "lookup"}}],
                [{"span": {"name": "retry_payment"}}]
            ],
            "limit": 10
        }))
        .unwrap())
        .unwrap();
    assert_eq!(found.count, 1);
    assert_eq!(found.traces[0].step_branch, Some(0));
    assert_eq!(found.traces[0].step_spans.as_ref().unwrap(), &vec![vec!["a".to_string()]]);

    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "forbid",
        "predicate": {"anyOf": [
            [{"span": {"name": "lookup"}, "count": {"min": 5}}],
            [{"span": {"name": "retry_payment"}}]
        ]}
    }));
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!(r.failures[0].branch, Some(1));
}

/// Cost equal to the budget passes. One nano above fails. A missing cost is unknown. No row is unknown.
#[test]
fn cost_is_strict_and_missing_is_unknown() {
    let mut under = span("under", "m", "model_generation", "gen", 10, Some(20));
    under.cost = Some(1.0);
    let mut over = span("over", "m", "model_generation", "gen", 10, Some(20));
    over.cost = Some(1.000000001);
    let missing = span("missing", "m", "model_generation", "gen", 10, Some(20));
    let other = span("none", "r", "agent_run", "run", 10, Some(20));
    let f = Fixture::new("cost", vec![under, over, missing, other]);
    let check = |trace: &str| {
        f.check(json!({
            "version": 1,
            "scope": {"traceId": trace},
            "mode": "forbid",
            "predicate": {"costAbove": {"span": {"kind": "model_generation"}, "nanos": 1000000000u64}}
        }))
    };
    assert_eq!(check("under").verdict, Verdict::Pass);
    assert_eq!(check("over").verdict, Verdict::Fail);
    assert_eq!(check("missing").verdict, Verdict::Unknown);
    assert_eq!(check("missing").unknowns[0].code, EvidenceCode::MissingCost);
    assert_eq!(check("none").verdict, Verdict::Unknown);
    assert_eq!(check("none").unknowns[0].code, EvidenceCode::NoCostRows);
}

/// No trace in scope is UNKNOWN, not a pass. A count under the minimum is UNKNOWN and keeps known failures.
#[test]
fn empty_scope_and_minimum_are_unknown() {
    let mut failed = tool("t1", "tl1", "lookup", 10, 20);
    failed.status = Status::Error;
    let f = Fixture::new("empty", vec![failed]);
    let r = f.check(json!({
        "version": 1,
        "scope": {"traceId": "no-such"},
        "mode": "forbid",
        "predicate": {"steps": [{"span": {"hasError": true}}]}
    }));
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.scoped_traces, 0);
    assert!(r.below_minimum);

    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "minTraces": 2,
        "mode": "forbid",
        "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}
    }));
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert!(r.below_minimum);
    assert_eq!(r.failed_traces, 1);
    assert_eq!(r.failures[0].trace_id, "t1");
}

/// A later branch is checked even when the first branch already matches.
#[test]
fn invalid_later_branch_is_refused() {
    let f = Fixture::new("bad", vec![tool("run", "a", "lookup", 10, 20)]);
    let e = f.err(json!({
        "version": 1,
        "scope": {},
        "mode": "forbid",
        "predicate": {"anyOf": [
            [{"span": {"name": "lookup"}}],
            []
        ]}
    }));
    assert!(e.contains("branch"), "{e}");
}

/// Version, unknown fields and a list of fields are refused.
#[test]
fn bad_contracts_are_refused() {
    let f = Fixture::new("refuse", vec![tool("run", "a", "lookup", 10, 20)]);
    let e = f.err(json!({"version": 2, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {}}]}}));
    assert!(e.contains("version must be 1"), "{e}");
    let e = read_contract(br#"{"version":1,"scope":{},"mode":"forbid","predicate":{"steps":[{"span":{}}]},"extra":1}"#).unwrap_err().to_string();
    assert!(e.contains("extra") || e.contains("unknown"), "{e}");
    let e = read_contract(br#"[1,{},1,"forbid",null,{"steps":[{"span":{}}]}]"#).unwrap_err().to_string();
    assert!(e.contains("object") || e.contains("list"), "{e}");
}

/// A commit after the snapshot does not change the check that already started.
#[test]
fn check_keeps_the_snapshot() {
    let dir = dir("snap");
    let st = Arc::new(Store::open(&dir, opts()).unwrap());
    let mut failed = tool("t1", "tl1", "lookup", 10, 20);
    failed.status = Status::Error;
    st.write(vec![failed]).unwrap();
    st.commit().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel();
    let reader = st.clone();
    let handle = thread::spawn(move || {
        testing::on_contract_snapshot(move || {
            started_tx.send(()).unwrap();
            go_rx.recv().unwrap();
        });
        let c: Contract = read_contract(
            br#"{"version":1,"scope":{},"mode":"forbid","predicate":{"steps":[{"span":{"kind":"tool_call","hasError":true}}]}}"#,
        )
        .unwrap();
        reader.check_contract(&c).unwrap()
    });
    started_rx.recv().unwrap();
    let mut ok = tool("t1", "tl1", "lookup", 10, 20);
    ok.status = Status::Ok;
    st.upsert(vec![ok]).unwrap();
    st.commit().unwrap();
    go_tx.send(()).unwrap();
    let during = handle.join().unwrap();
    assert_eq!(during.verdict, Verdict::Fail, "{during:?}");
    let c: Contract = read_contract(
        br#"{"version":1,"scope":{},"mode":"forbid","predicate":{"steps":[{"span":{"kind":"tool_call","hasError":true}}]}}"#,
    )
    .unwrap();
    let after = st.check_contract(&c).unwrap();
    assert_eq!(after.verdict, Verdict::Pass, "{after:?}");
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Both sides missing the compared attribute is UNKNOWN. Missing is not equal to missing.
#[test]
fn missing_on_both_sides_is_unknown() {
    let mut check = tool("run", "c1", "check_eligibility", 10, 15);
    check.attributes = Some(json!({"passed": true}));
    let f = Fixture::new("both-missing", vec![check, tool("run", "f1", "issue_refund", 20, 25)]);
    let r = f.check(refund_contract());
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.unknowns[0].code, EvidenceCode::MissingScalar);
}

/// A trace with the refund and no eligibility check stays in scope and fails. The predicate does not shrink the scope.
#[test]
fn a_missing_prerequisite_stays_in_scope() {
    let f = Fixture::new("no-check", vec![refund("run", "f1", Some("order_1"), 20, 25)]);
    let r = f.check(refund_contract());
    assert_eq!(r.scoped_traces, 1, "{r:?}");
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!(r.failures[0].anchor_span_id.as_deref(), Some("f1"));
}

/// The witness of `anyOf` is the first branch that holds, and only the spans of that branch.
#[test]
fn any_of_witness_stays_in_one_branch() {
    let f = Fixture::new("witness", vec![tool("run", "a", "lookup", 10, 20), tool("run", "b", "retry_payment", 30, 40)]);
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "forbid",
        "predicate": {"anyOf": [
            [{"span": {"name": "lookup"}}],
            [{"span": {"name": "retry_payment"}}]
        ]}
    }));
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!(r.failures[0].branch, Some(0));
    assert_eq!(r.failures[0].step_spans, vec![vec!["a".to_string()]]);
}

/// Two copies of one span id are one span. A count of 2 does not hold.
#[test]
fn copies_of_one_span_count_once() {
    let a = tool("run", "a", "search", 10, 20);
    let f = Fixture::new("copies", vec![a.clone(), a]);
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "require",
        "predicate": {"steps": [{"span": {"name": "search"}, "count": {"min": 2}}]}
    }));
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
}

/// A `none` step cannot pass when the span that could match has no value the step tests.
#[test]
fn a_missing_value_cannot_prove_absence() {
    let f = Fixture::new("none", vec![tool("run", "a", "lookup", 10, 20)]);
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "require",
        "predicate": {"steps": [{"span": {"kind": "tool_call", "attributes": {"passed": true}}, "none": true}]}
    }));
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.unknowns[0].code, EvidenceCode::MissingScalar);
}

/// Work is one budget for the whole trace. A limit that finishes one anchor does not finish two.
#[test]
fn work_is_shared_by_the_anchors() {
    let one = Fixture::new(
        "work-one",
        vec![
            eligibility("run", "c1", "order_1", 10, 15, true),
            refund("run", "f1", Some("order_1"), 20, 25),
        ],
    );
    let two = Fixture::new(
        "work-two",
        vec![
            eligibility("run", "c1", "order_1", 10, 15, true),
            refund("run", "f1", Some("order_1"), 20, 25),
            eligibility("run", "c2", "order_2", 26, 30, true),
            refund("run", "f2", Some("order_2"), 40, 45),
        ],
    );
    let c: Contract = read_contract(refund_contract().to_string().as_bytes()).unwrap();
    let finishes = |st: &Store, work: u64| {
        let mut lim = ContractLimits::DEFAULT;
        lim.work = work;
        internals::with_contract_limits(lim, || {
            let r = st.check_contract(&c).unwrap();
            !r.truncated && r.verdict == Verdict::Pass
        })
    };
    let mut work = 1u64;
    while work < 100_000 && !finishes(&one.st, work) {
        work += 1;
    }
    assert!(finishes(&one.st, work), "one anchor never finished under 100000 work");
    assert!(!finishes(&two.st, work), "two anchors finished on the work of one: the budget was reset");
}

/// An extra span that could take the step, and lacks a value the step needs, is UNKNOWN even when another span matches.
#[test]
fn an_incomplete_candidate_is_unknown_even_beside_a_match() {
    let mut gold = tool("run", "a", "lookup", 10, 20);
    gold.status = Status::Error;
    gold.attributes = Some(json!({"tier": "gold"}));
    let mut bare = tool("run", "b", "lookup", 30, 40);
    bare.status = Status::Error;
    let f = Fixture::new("incomplete", vec![gold, bare]);
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "mode": "forbid",
        "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true, "attributes": {"tier": "gold"}}}]}
    }));
    assert_eq!(r.verdict, Verdict::Unknown, "{r:?}");
    assert_eq!(r.unknowns[0].code, EvidenceCode::MissingScalar);
    assert_eq!(r.unknowns[0].missing_span_id.as_deref(), Some("b"));
}

/// A trace id longer than an index term is found by the column. The scan keeps only the ids asked for, and a bound stops it.
#[test]
fn a_long_verify_id_is_found_and_a_small_bound_stops_the_scan() {
    let long = "L".repeat(65_531);
    testing::OLD_IDS.set(true); // a store of an older build can have it
    let mut failed = tool(&long, "tl", "lookup", 10, 20);
    failed.status = Status::Error;
    let f = Fixture::new("long-id", vec![failed, tool("short", "s", "lookup", 30, 40)]);
    let query = |id: &str| {
        read_verify(
            json!({
                "contract": {"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}},
                "knownFailures": [id],
                "knownSuccesses": []
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    };
    let found = f.st.verify_contract(&query(&long)).unwrap();
    assert_eq!(found.verdict, Verdict::Pass);
    assert!(found.caught == [long.clone()]);

    let mut lim = ContractLimits::DEFAULT;
    lim.stored_bytes = 16;
    let stopped = internals::with_contract_limits(lim, || f.st.verify_contract(&query(&long)).unwrap());
    assert_eq!(stopped.verdict, Verdict::Unknown);
    assert!(stopped.check.truncated);
    assert_eq!(stopped.check.limit_hit, Some(LimitHit::StoredBytes));
    assert!(stopped.missing.is_empty());
}

/// A failed choice of one anchor is not a failed choice of the next.
/// Require stops at the first miss, so the case that shows a shared memo is forbid:
/// the first refund has no flag, the second does, and the trace must fail on the second.
#[test]
fn a_failed_anchor_does_not_poison_the_next() {
    let f = Fixture::new(
        "memo",
        vec![
            eligibility("run", "c1", "order_1", 10, 15, true),
            refund("run", "f1", Some("order_1"), 20, 25),
            eligibility("run", "c2", "order_2", 26, 30, true),
            refund("run", "f2", Some("order_2"), 40, 45),
        ],
    );
    let r = f.check(refund_contract());
    assert_eq!(r.verdict, Verdict::Pass, "{r:?}");

    let mut flag = tool("run", "b2", "flag", 26, 30);
    flag.attributes = Some(json!({"order_id": "order_2", "bad": true}));
    let f = Fixture::new(
        "memo-alt",
        vec![
            refund("run", "f1", Some("order_1"), 20, 25),
            flag,
            refund("run", "f2", Some("order_2"), 40, 45),
        ],
    );
    let r = f.check(json!({
        "version": 1,
        "scope": {},
        "minTraces": 1,
        "mode": "forbid",
        "forEach": {"as": "refund", "span": {"kind": "tool_call", "name": "issue_refund"}},
        "predicate": {"steps": [{
            "span": {"kind": "tool_call", "name": "flag", "attributes": {"bad": true}},
            "completedBefore": "refund",
            "same": ["attributes.order_id"]
        }]}
    }));
    assert_eq!(r.verdict, Verdict::Fail, "{r:?}");
    assert_eq!(r.failures[0].anchor_span_id.as_deref(), Some("f2"));
}
