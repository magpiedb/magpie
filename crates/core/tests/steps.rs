//! Step search (ANU-109, D377 to D384): `TraceQuery::steps`. Each test here is one question of a
//! developer, with the traces that must match and the traces that must NOT (wrong order, wrong parent, a count too
//! low, a retry that does come after). The data of each test is made so that only the rule under test gives the
//! answer. `model_random_small_traces` checks the same rules against a reference (a brute force over every choice
//! of spans) on random small traces.
//!
//! Run: `cargo test --release -p magpiedb --test steps`. One seed of the model: `STEPS_SEED=17 cargo test ...`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use magpiedb::*;
use serde_json::{json, Value};

/// A new empty folder of this test process, made at once (never one that another run left).
fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-steps-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&d).expect("a new folder");
    d
}

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

/// A span: `parent` None is a root; `err` sets the status to error.
#[allow(clippy::too_many_arguments)]
fn sp(trace: &str, id: &str, parent: Option<&str>, kind: &str, name: &str, at: i64, err: bool, input: &str) -> Span {
    let mut s = Span::new(trace, id, kind, at);
    s.parent_span_id = parent.map(str::to_string);
    s.name = name.to_string();
    s.ended_at = Some(at + 5);
    if err {
        s.status = Status::Error;
    }
    s.input = input.to_string();
    s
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

    /// The trace ids of a query (oldest first) and the spans of each step of each, from the JSON of the query.
    fn find(&self, q: Value) -> Result<Vec<(String, Vec<Vec<String>>)>> {
        let mut q: TraceQuery = serde_json::from_value(q).expect("a trace query");
        (q.sort, q.limit) = (Sort::Oldest, 1000);
        let l = self.st.find_traces(&q)?;
        assert_eq!(l.count as usize, l.traces.len(), "count and rows");
        Ok(l.traces.into_iter().map(|t| (t.trace_id, t.step_spans.unwrap_or_default())).collect())
    }

    fn ids(&self, q: Value) -> Vec<String> {
        self.find(q).unwrap().into_iter().map(|t| t.0).collect()
    }

    fn err(&self, q: Value) -> String {
        match self.find(q) {
            Ok(v) => panic!("the query should fail, it gave {v:?}"),
            Err(e) => e.to_string(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// "Runs where the user said refund, then the agent called the tool issue_refund, and that call failed."
#[test]
fn steps_in_order() {
    let fx = Fixture::new(
        "order",
        vec![
            // Matches: refund (root, 1000), then the failed issue_refund (1200).
            sp("order", "r", None, "agent_run", "chat", 1000, false, "please refund my order"),
            sp("order", "m", Some("r"), "model_generation", "", 1100, false, "the user wants a refund"),
            sp("order", "t", Some("r"), "tool_call", "issue_refund", 1200, true, "order 17"),
            // Wrong order: the tool failed first, the word came later.
            sp("wrong", "r", None, "agent_run", "chat", 900, false, "hello"),
            sp("wrong", "t", Some("r"), "tool_call", "issue_refund", 1000, true, "order 18"),
            sp("wrong", "m", Some("r"), "model_generation", "", 1100, false, "a refund was asked"),
            // The call did not fail.
            sp("fine", "r", None, "agent_run", "chat", 1000, false, "refund please"),
            sp("fine", "t", Some("r"), "tool_call", "issue_refund", 1100, false, "order 19"),
            // One span meets both steps: two steps are two spans.
            sp("one", "t", None, "tool_call", "issue_refund", 1000, true, "refund order 20"),
        ],
    );
    let q = json!({"steps": [
        {"span": {"text": {"words": "refund"}}},
        {"span": {"kind": "tool_call", "name": "issue_refund", "hasError": true}}
    ]});
    let got = fx.find(q).unwrap();
    // The answer names the span of each step: the earliest match (the root has the word at 1000).
    assert_eq!(got, vec![("order".to_string(), vec![ids(&["r"]), ids(&["t"])])]);
    // anySpan has no order and lets one span meet both: it finds all four but "fine" (oldest first, then by id).
    let any = json!({"anySpan": [{"text": {"words": "refund"}}, {"kind": "tool_call", "name": "issue_refund", "hasError": true}]});
    assert_eq!(fx.ids(any), ids(&["wrong", "one", "order"]));
    // A step can name the step it is after: the failed call first, then a span with the word after it.
    let call = json!({"as": "call", "span": {"kind": "tool_call", "name": "issue_refund", "hasError": true}});
    assert_eq!(fx.ids(json!({"steps": [call, {"span": {"text": {"words": "refund"}}, "after": "call"}]})), ids(&["wrong"]));
    // `before`: the failed call first in the list, the word before it in time.
    assert_eq!(fx.ids(json!({"steps": [call, {"span": {"text": {"words": "refund"}}, "before": "call"}]})), ids(&["order"]));
}

/// Two spans with one start time: each counts as after the other (time is in ms; two steps in one ms cannot be
/// told apart). A step never takes the span of the step it names.
#[test]
fn same_start_counts_both_ways() {
    let fx = Fixture::new(
        "tie",
        vec![
            sp("tie", "a", None, "agent_run", "a", 1000, false, ""),
            sp("tie", "b", Some("a"), "tool_call", "b", 1000, false, ""),
            sp("solo", "a", None, "agent_run", "a", 1000, false, ""),
        ],
    );
    assert_eq!(fx.ids(json!({"steps": [{"span": {"name": "a"}}, {"span": {"name": "b"}}]})), ids(&["tie"]));
    assert_eq!(fx.ids(json!({"steps": [{"span": {"name": "b"}}, {"span": {"name": "a"}}]})), ids(&["tie"]));
    // "a, then a" needs two spans named a.
    assert!(fx.ids(json!({"steps": [{"span": {"name": "a"}}, {"span": {"name": "a"}}]})).is_empty());
}

/// "A tool call that failed inside the step named plan": as a child (`childOf`) and at any depth (`descendantOf`).
#[test]
fn inside_a_step() {
    let fx = Fixture::new(
        "inside",
        vec![
            // The failed call is a child of plan.
            sp("child", "root", None, "agent_run", "run", 0, false, ""),
            sp("child", "p", Some("root"), "agent_step", "plan", 10, false, ""),
            sp("child", "t", Some("p"), "tool_call", "search", 20, true, ""),
            // The failed call is a grandchild of plan.
            sp("deep", "root", None, "agent_run", "run", 0, false, ""),
            sp("deep", "p", Some("root"), "agent_step", "plan", 10, false, ""),
            sp("deep", "k", Some("p"), "agent_step", "think", 15, false, ""),
            sp("deep", "t", Some("k"), "tool_call", "search", 20, true, ""),
            // Wrong parent: the failed call is a sibling of plan (after it in time).
            sp("beside", "root", None, "agent_run", "run", 0, false, ""),
            sp("beside", "p", Some("root"), "agent_step", "plan", 10, false, ""),
            sp("beside", "t", Some("root"), "tool_call", "search", 20, true, ""),
            // Inside plan, but it did not fail.
            sp("ok", "root", None, "agent_run", "run", 0, false, ""),
            sp("ok", "p", Some("root"), "agent_step", "plan", 10, false, ""),
            sp("ok", "t", Some("p"), "tool_call", "search", 20, false, ""),
        ],
    );
    let plan = json!({"as": "plan", "span": {"name": "plan"}});
    let failed = json!({"kind": "tool_call", "hasError": true});
    let child = fx.find(json!({"steps": [plan, {"span": failed, "childOf": "plan"}]})).unwrap();
    assert_eq!(child, vec![("child".to_string(), vec![ids(&["p"]), ids(&["t"])])]);
    assert_eq!(fx.ids(json!({"steps": [plan, {"span": failed, "descendantOf": "plan"}]})), ids(&["child", "deep"]));
    // The other way around: the plan step that holds a failed call, named from the call.
    assert_eq!(fx.ids(json!({"steps": [{"as": "call", "span": failed}, {"span": {"name": "plan"}, "ancestorOf": "call"}]})), ids(&["child", "deep"]));
    assert_eq!(fx.ids(json!({"steps": [{"as": "call", "span": failed}, {"span": {"name": "plan"}, "parentOf": "call"}]})), ids(&["child"]));
    // Order alone does not look at the tree: "beside" has the failed call after plan. (Every trace starts at 0:
    // oldest first, then by trace id.)
    assert_eq!(fx.ids(json!({"steps": [plan, {"span": failed}]})), ids(&["beside", "child", "deep"]));
    // "A plan step with no failed call inside it."
    assert_eq!(fx.ids(json!({"steps": [plan, {"span": failed, "descendantOf": "plan", "none": true}]})), ids(&["beside", "ok"]));
}

/// "The tool search ran 3 or more times in one run" (a retry loop). A span written twice counts once.
#[test]
fn count_of_a_step() {
    let call = |t: &str, id: &str, at: i64| sp(t, id, None, "tool_call", "search", at, false, "");
    let fx = Fixture::new(
        "count",
        vec![
            call("three", "a", 10),
            call("three", "b", 20),
            call("three", "c", 30),
            call("two", "a", 10),
            call("two", "b", 20),
            sp("two", "x", None, "tool_call", "other", 30, false, ""),
            // Two spans, one of them written twice: two.
            call("copies", "a", 10),
            call("copies", "a", 10),
            call("copies", "b", 20),
        ],
    );
    let got = fx.find(json!({"steps": [{"span": {"kind": "tool_call", "name": "search"}, "count": {"min": 3}}]})).unwrap();
    // A count step names every span that it counted, by start.
    assert_eq!(got, vec![("three".to_string(), vec![ids(&["a", "b", "c"])])]);
    assert_eq!(fx.ids(json!({"steps": [{"span": {"name": "search"}, "count": {"min": 2, "max": 2}}]})), ids(&["copies", "two"]));
    // A count after a step counts the spans after it: "three" has two calls after its first one.
    let after = json!({"steps": [{"span": {"name": "search"}}, {"span": {"name": "search"}, "count": {"min": 2}}]});
    assert_eq!(fx.find(after).unwrap(), vec![("three".to_string(), vec![ids(&["a"]), ids(&["b", "c"])])]);
}

/// "A tool failed, and no retry (the same tool) came after it."
#[test]
fn none_after() {
    let tool = |t: &str, id: &str, name: &str, at: i64, err: bool| sp(t, id, None, "tool_call", name, at, err, "");
    let fx = Fixture::new(
        "none",
        vec![
            // Failed, then another tool: no retry.
            tool("noretry", "f", "lookup", 10, true),
            tool("noretry", "o", "other", 20, false),
            // Failed, then the same tool again.
            tool("retried", "f", "lookup", 10, true),
            tool("retried", "r", "lookup", 20, false),
            // The same tool ran before the failure, not after it.
            tool("before", "r", "lookup", 5, false),
            tool("before", "f", "lookup", 10, true),
            // Two failures: the first was retried (by the second), the second was not.
            tool("twice", "f1", "lookup", 10, true),
            tool("twice", "f2", "lookup", 20, true),
        ],
    );
    let q = json!({"steps": [
        {"span": {"kind": "tool_call", "hasError": true}},
        {"span": {"kind": "tool_call"}, "same": ["name"], "none": true}
    ]});
    let got = fx.find(q).unwrap();
    assert_eq!(
        got,
        vec![
            ("before".to_string(), vec![ids(&["f"]), vec![]]),
            ("noretry".to_string(), vec![ids(&["f"]), vec![]]),
            ("twice".to_string(), vec![ids(&["f2"]), vec![]]),
        ]
    );
    // `count: {"max": 0}` is the same as `none`.
    let max0 = json!({"steps": [{"span": {"hasError": true}}, {"span": {}, "same": ["name"], "count": {"max": 0}}]});
    assert_eq!(fx.ids(max0), ids(&["before", "noretry", "twice"]));
    // Without `same`, any later tool call is a "retry".
    let any = json!({"steps": [{"span": {"hasError": true}}, {"span": {"kind": "tool_call"}, "none": true}]});
    assert_eq!(fx.ids(any), ids(&["before", "twice"]));
}

/// `[A, {X, none}, B]` means "no X after A at all"; "no X between A and B" is a `none` step below both, with
/// `after` and `before` (the example of `docs-site/queries/steps.mdx`).
#[test]
fn none_between_two_steps() {
    let s = |t: &str, id: &str, name: &str, at: i64| sp(t, id, None, "tool_call", name, at, false, "");
    let fx = Fixture::new(
        "between",
        vec![
            s("clean", "a", "plan", 10),
            s("clean", "b", "answer", 30),
            s("xbetween", "a", "plan", 10),
            s("xbetween", "x", "lookup", 20),
            s("xbetween", "b", "answer", 30),
            s("xafter", "a", "plan", 10),
            s("xafter", "b", "answer", 20),
            s("xafter", "x", "lookup", 30),
            s("xbefore", "x", "lookup", 5),
            s("xbefore", "a", "plan", 10),
            s("xbefore", "b", "answer", 20),
        ],
    );
    let in_list = json!({"steps": [
        {"as": "a", "span": {"name": "plan"}},
        {"span": {"name": "lookup"}, "none": true},
        {"as": "b", "span": {"name": "answer"}}
    ]});
    let mut got = fx.ids(in_list);
    got.sort();
    assert_eq!(got, ids(&["clean", "xbefore"]));
    let between = json!({"steps": [
        {"as": "a", "span": {"name": "plan"}},
        {"as": "b", "span": {"name": "answer"}},
        {"span": {"name": "lookup"}, "none": true, "after": "a", "before": "b"}
    ]});
    let mut got = fx.ids(between);
    got.sort();
    assert_eq!(got, ids(&["clean", "xafter", "xbefore"]));
}

/// Steps mix with the other conditions of a trace query, and with a cursor.
#[test]
fn steps_with_other_conditions_and_pages() {
    let mut spans = Vec::new();
    for t in 0..5 {
        let id = format!("t{t}");
        let mut a = sp(&id, "a", None, "agent_run", "a", 1000 * t, false, "");
        a.user_id = Some(if t % 2 == 0 { "even".into() } else { "odd".into() });
        spans.push(a);
        spans.push(sp(&id, "b", Some("a"), "tool_call", "b", 1000 * t + 10, false, ""));
    }
    let fx = Fixture::new("mix", spans);
    let steps = json!([{"span": {"name": "a"}}, {"span": {"name": "b"}}]);
    assert_eq!(fx.ids(json!({"steps": steps, "filter": {"userId": "even"}})), ids(&["t0", "t2", "t4"]));
    assert_eq!(fx.ids(json!({"steps": steps, "anySpan": [{"userId": "odd"}]})), ids(&["t1", "t3"]));
    // Pages: the count is of all matches; each page has its step spans.
    let q: TraceQuery = serde_json::from_value(json!({"steps": steps, "limit": 2, "sort": "oldest"})).unwrap();
    let p1 = fx.st.find_traces(&q).unwrap();
    assert_eq!((p1.count, p1.traces.len()), (5, 2));
    let p2 = fx.st.find_traces(&TraceQuery { cursor: p1.next_cursor.clone(), ..q.clone() }).unwrap();
    assert_eq!(p2.traces.iter().map(|t| t.trace_id.as_str()).collect::<Vec<_>>(), ["t2", "t3"]);
    assert_eq!(p2.traces[0].step_spans, Some(vec![ids(&["a"]), ids(&["b"])]));
    // limit 0: only the count.
    let n = fx.st.find_traces(&TraceQuery { limit: 0, ..q }).unwrap();
    assert_eq!((n.count, n.traces.len()), (5, 0));
    // Without steps, the answer has no step spans.
    assert_eq!(fx.st.find_traces(&TraceQuery { limit: 1, ..Default::default() }).unwrap().traces[0].step_spans, None);
}

/// A deleted trace is not found; a span that arrives later can make a trace match, or stop matching (a "none").
#[test]
fn deleted_and_late_spans() {
    let fx = Fixture::new(
        "late",
        vec![sp("x", "f", None, "tool_call", "lookup", 10, true, ""), sp("y", "f", None, "tool_call", "lookup", 10, true, "")],
    );
    let q = json!({"steps": [{"span": {"hasError": true}}, {"span": {}, "same": ["name"], "none": true}]});
    assert_eq!(fx.ids(q.clone()), ids(&["x", "y"]));
    fx.st.delete_trace("y").unwrap();
    fx.st.write([sp("x", "r", None, "tool_call", "lookup", 20, false, "")]).unwrap();
    // Not committed yet: the answer is of the last commit.
    assert_eq!(fx.ids(q.clone()), ids(&["x", "y"]));
    fx.st.commit().unwrap();
    assert!(fx.ids(q).is_empty());
}

/// The answers when a query is wrong say what to write instead.
#[test]
fn wrong_steps_are_refused() {
    let fx = Fixture::new("wrong", vec![sp("t", "a", None, "agent_run", "a", 1, false, "")]);
    let cases = [
        (json!({"steps": [{"span": {}}, {"span": {}, "after": "nope"}]}), "names no step above it"),
        (json!({"steps": [{"span": {}, "after": "later"}, {"as": "later", "span": {}}]}), "names no step above it"),
        (json!({"steps": [{"as": "self", "span": {}, "after": "self"}]}), "names no step above it"),
        (json!({"steps": [{"as": "c", "span": {}, "count": {"min": 1}}, {"span": {}, "after": "c"}]}), "names a step with `count` or `none`"),
        (json!({"steps": [{"as": "n", "span": {}, "none": true}, {"span": {}, "childOf": "n"}]}), "names a step with `count` or `none`"),
        (json!({"steps": [{"span": {}, "none": true, "count": {"max": 0}}]}), "both `none` and `count`"),
        (json!({"steps": [{"span": {}, "same": ["name"]}]}), "`same` needs a step to compare with"),
        (json!({"steps": [{"as": "a", "span": {}}, {"as": "a", "span": {}}]}), "two steps have one name"),
        (json!({"steps": [{"as": "", "span": {}}]}), "a name (`as`) must not be empty"),
        (json!({"steps": vec![json!({"span": {}}); 17]}), "at most 16 steps"),
    ];
    for (q, want) in cases {
        let e = fx.err(q.clone());
        assert!(e.contains(want), "{q}: {e}");
    }
    // The JSON shape: unknown fields and names are refused by serde.
    for q in [json!({"steps": [{"span": {}, "afterr": "x"}]}), json!({"steps": [{"span": {}, "same": ["tool"]}]}), json!({"steps": [{"name": "x"}]})] {
        assert!(serde_json::from_value::<TraceQuery>(q.clone()).is_err(), "{q}");
    }
    // `null` is "not set", as everywhere.
    let q = json!({"steps": [{"as": null, "span": null, "after": null, "same": null, "count": null, "none": null}]});
    assert_eq!(fx.ids(q), ids(&["t"]));
    assert_eq!(fx.ids(json!({"steps": null})), ids(&["t"]));
    // A span filter of a step has the depth rule of `anySpan`: one level for the step.
    let mut deep = json!({"kind": "x"});
    for _ in 0..31 {
        deep = json!({"not": deep});
    }
    assert!(fx.find(json!({"steps": [{"span": deep}]})).is_ok());
    let deeper = json!({"steps": [{"span": {"not": deep}}]});
    assert!(fx.err(deeper).contains("nested deeper than 32 levels"));
}

/// Each bound has a clear error, never a short or wrong answer.
#[test]
fn bounds_give_an_error() {
    let mut spans = Vec::new();
    for t in 0..20 {
        let id = format!("t{t}");
        spans.push(sp(&id, "a", None, "agent_run", "a", t, false, ""));
        for c in 0..5 {
            spans.push(sp(&id, &format!("c{c}"), Some("a"), "tool_call", "b", t + c, false, ""));
        }
    }
    let fx = Fixture::new("bounds", spans);
    let q = json!({"steps": [{"as": "a", "span": {"name": "a"}}, {"span": {"name": "b"}, "childOf": "a"}]});
    assert_eq!(fx.ids(q.clone()).len(), 20);
    let lim = internals::StepLimits { traces: 19, ..internals::StepLimits::DEFAULT };
    let e = internals::with_step_limits(lim, || fx.find(q.clone())).unwrap_err().to_string();
    assert!(e.contains("more than 19 traces") && e.contains("(20)"), "{e}");
    let lim = internals::StepLimits { rows: 119, ..internals::StepLimits::DEFAULT };
    let e = internals::with_step_limits(lim, || fx.find(q.clone())).unwrap_err().to_string();
    assert!(e.contains("more than 119 spans"), "{e}");
    let lim = internals::StepLimits { tree_spans: 119, ..internals::StepLimits::DEFAULT };
    let e = internals::with_step_limits(lim, || fx.find(q.clone())).unwrap_err().to_string();
    assert!(e.contains("more than 119 spans") && e.contains("(120)"), "{e}");
    let lim = internals::StepLimits { work: 50, ..internals::StepLimits::DEFAULT };
    let e = internals::with_step_limits(lim, || fx.find(q.clone())).unwrap_err().to_string();
    assert!(e.contains("more than 50 steps of work"), "{e}");
    // At the bound itself: the answer.
    let lim = internals::StepLimits { traces: 20, rows: 120, tree_spans: 120, work: 10_000 };
    assert_eq!(internals::with_step_limits(lim, || fx.find(q.clone())).unwrap().len(), 20);
}

// ----- The model: a brute force over every choice of spans, on random small traces. -----

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03 | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len() as u64) as usize]
    }
}

const WORDS: [&str; 4] = ["refund", "order", "hello", "plan"];
const NAMES: [&str; 4] = ["", "a", "b", "c"];
const KINDS: [&str; 2] = ["tool_call", "llm"];
const MODELS: [Option<&str>; 3] = [None, Some("m1"), Some("m2")];

/// The reference of a span filter of the generator: kind, name, model, hasError, one word.
fn meets(f: &Value, s: &Span) -> bool {
    let get = |k: &str| f.get(k).filter(|v| !v.is_null());
    get("kind").is_none_or(|k| k.as_str() == Some(s.kind.as_str()))
        && get("name").is_none_or(|n| !s.name.is_empty() && n.as_str() == Some(s.name.as_str()))
        && get("model").is_none_or(|m| s.model.as_deref() == m.as_str())
        && get("hasError").is_none_or(|e| e.as_bool() == Some(s.has_error()))
        && get("text").is_none_or(|t| {
            let w = t["words"].as_str().unwrap();
            s.input.split(' ').chain(s.output.split(' ')).any(|x| x == w)
        })
}

/// The value of a `same` field of a span, as the index has it (an empty name is no name).
fn field(s: &Span, name: &str) -> Option<String> {
    match name {
        "name" => (!s.name.is_empty()).then(|| s.name.clone()),
        "kind" => Some(s.kind.clone()),
        "model" => s.model.clone(),
        _ => unreachable!(),
    }
}

/// One step of the reference, from the JSON of the generator: the relations as (relation, index).
struct RStep {
    span: Value,
    links: Vec<(String, usize)>,
    same: Vec<String>,
    /// None: a plain step (one span).
    range: Option<(u64, u64)>,
}

/// The reference answer for one trace: None if it does not match, else the spans of each step. Every choice of one
/// copy (row) for each plain step is tried; the least valid choice by (start, span id, values of the `same`
/// fields) of each step in order is the answer.
fn reference(steps: &[RStep], rows: &[&Span], fields: &[&str]) -> Option<Vec<Vec<String>>> {
    let key = |s: &Span| (s.started_at, s.span_id.clone(), fields.iter().map(|f| field(s, f)).collect::<Vec<_>>());
    let mut sorted: Vec<&Span> = rows.to_vec();
    sorted.sort_by_key(|s| key(s));
    // Parents: of every copy of a span id.
    let parents = |id: &str| -> BTreeSet<String> { rows.iter().filter(|s| s.span_id == id).filter_map(|s| s.parent_span_id.clone()).collect() };
    let reaches = |from: &str, to: &str| -> bool {
        let (mut todo, mut seen) = (vec![from.to_string()], BTreeSet::new());
        while let Some(x) = todo.pop() {
            for p in parents(&x) {
                if p == to {
                    return true;
                }
                if seen.insert(p.clone()) {
                    todo.push(p);
                }
            }
        }
        false
    };
    let holds = |st: &RStep, r: &Span, bound: &[Option<&Span>]| -> bool {
        st.links.iter().all(|(rel, k)| {
            let a = bound[*k].unwrap();
            r.span_id != a.span_id
                && match rel.as_str() {
                    "after" => r.started_at >= a.started_at,
                    "before" => r.started_at <= a.started_at,
                    "childOf" => parents(&r.span_id).contains(&a.span_id),
                    "parentOf" => parents(&a.span_id).contains(&r.span_id),
                    "descendantOf" => reaches(&r.span_id, &a.span_id),
                    "ancestorOf" => reaches(&a.span_id, &r.span_id),
                    "completedBefore" => r.ended_at.is_some_and(|end| end <= a.started_at),
                    "completedAfter" => a.ended_at.is_some_and(|end| end <= r.started_at),
                    _ => unreachable!(),
                }
                && st.same.iter().all(|f| field(r, f).is_some() && field(r, f) == field(a, f))
        })
    };
    // Every choice, in the order of the key: the first valid one is the least.
    fn walk<'a>(
        i: usize,
        steps: &[RStep],
        sorted: &[&'a Span],
        bound: &mut Vec<Option<&'a Span>>,
        holds: &dyn Fn(&RStep, &Span, &[Option<&Span>]) -> bool,
    ) -> Option<Vec<Vec<String>>> {
        if i == steps.len() {
            let mut out = Vec::new();
            for (j, st) in steps.iter().enumerate() {
                match st.range {
                    None => out.push(vec![bound[j].unwrap().span_id.clone()]),
                    Some((lo, hi)) => {
                        let mut ids: Vec<String> = Vec::new();
                        for r in sorted.iter().filter(|r| meets(&st.span, r) && holds(st, r, bound)) {
                            if !ids.contains(&r.span_id) {
                                ids.push(r.span_id.clone());
                            }
                        }
                        if (ids.len() as u64) < lo || ids.len() as u64 > hi {
                            return None;
                        }
                        out.push(ids);
                    }
                }
            }
            return Some(out);
        }
        if steps[i].range.is_some() {
            return walk(i + 1, steps, sorted, bound, holds);
        }
        for r in sorted {
            let taken = bound.iter().flatten().any(|b| b.span_id == r.span_id);
            if taken || !meets(&steps[i].span, r) || !holds(&steps[i], r, bound) {
                continue;
            }
            bound[i] = Some(r);
            if let Some(out) = walk(i + 1, steps, sorted, bound, holds) {
                return Some(out);
            }
            bound[i] = None;
        }
        None
    }
    walk(0, steps, &sorted, &mut vec![None; steps.len()], &holds)
}

struct Case {
    json: Value,
    steps: Vec<RStep>,
    fields: Vec<&'static str>,
}

fn random_filter(r: &mut Rng) -> Value {
    let mut f = serde_json::Map::new();
    if r.chance(40) {
        f.insert("kind".into(), json!(r.pick(&KINDS)));
    }
    if r.chance(35) {
        f.insert("name".into(), json!(r.pick(&NAMES[1..])));
    }
    if r.chance(15) {
        f.insert("model".into(), json!(r.pick(&MODELS[1..]).unwrap()));
    }
    if r.chance(25) {
        f.insert("hasError".into(), json!(r.chance(50)));
    }
    if r.chance(25) {
        f.insert("text".into(), json!({"words": r.pick(&WORDS)}));
    }
    Value::Object(f)
}

fn random_case(r: &mut Rng) -> Case {
    const RELS: [&str; 6] = ["after", "before", "childOf", "parentOf", "descendantOf", "ancestorOf"];
    let n = 1 + r.below(4) as usize;
    let (mut json_steps, mut steps, mut fields) = (Vec::new(), Vec::<RStep>::new(), BTreeSet::new());
    for i in 0..n {
        let span = random_filter(r);
        let mut step = json!({"as": format!("s{i}"), "span": span.clone()});
        let plain_above: Vec<usize> = (0..i).filter(|k| steps[*k].range.is_none()).collect();
        let mut links = Vec::new();
        if !plain_above.is_empty() && r.chance(55) {
            for _ in 0..1 + r.below(2) {
                let (rel, k) = (*r.pick(&RELS), *r.pick(&plain_above));
                if links.iter().any(|(x, _): &(String, usize)| x == rel) {
                    continue;
                }
                step[rel] = json!(format!("s{k}"));
                links.push((rel.to_string(), k));
            }
        } else if let Some(k) = plain_above.last() {
            links.push(("after".to_string(), *k)); // the default: after the last plain step above
        }
        let mut same = Vec::new();
        if !links.is_empty() && r.chance(25) {
            let fl = *r.pick(&["name", "kind", "model"]);
            same.push(fl.to_string());
            fields.insert(fl);
            step["same"] = json!([fl]);
        }
        let range = match r.below(100) {
            0..=14 => {
                step["none"] = json!(true);
                Some((0, 0))
            }
            15..=34 => {
                let lo = r.below(4);
                let hi = if r.chance(50) { lo + r.below(3) } else { u64::MAX };
                step["count"] = if hi == u64::MAX { json!({"min": lo}) } else { json!({"min": lo, "max": hi}) };
                Some((lo, hi))
            }
            _ => None,
        };
        json_steps.push(step);
        steps.push(RStep { span, links, same, range });
    }
    // Fields in the order of the store's key (`SameField`): name, kind, model.
    let order = ["name", "kind", "model"];
    let fields = order.into_iter().filter(|f| fields.contains(f)).collect();
    Case { json: json!({"steps": json_steps}), steps, fields }
}

/// Random small traces: ties of start times, parents among earlier spans (sometimes a missing one), copies of a
/// span id with another start, name or parent.
fn random_traces(r: &mut Rng, n: usize) -> Vec<Span> {
    let mut out = Vec::new();
    for t in 0..n {
        let tid = format!("t{t}");
        let count = 2 + r.below(6) as usize;
        for i in 0..count {
            let parent = match i {
                0 => None,
                _ if r.chance(8) => Some("ghost".to_string()),
                _ => Some(format!("s{}", r.below(i as u64))),
            };
            let at = 1000 * t as i64 + 10 * r.below(5) as i64;
            let words: Vec<&str> = (0..1 + r.below(2)).map(|_| *r.pick(&WORDS)).collect();
            let mut s = sp(&tid, &format!("s{i}"), parent.as_deref(), r.pick(&KINDS), r.pick(&NAMES), at, r.chance(30), &words.join(" "));
            s.model = r.pick(&MODELS).map(str::to_string);
            if r.chance(12) {
                let mut c = s.clone();
                match r.below(3) {
                    0 => c.started_at = 1000 * t as i64 + 10 * r.below(5) as i64,
                    1 => c.name = r.pick(&NAMES).to_string(),
                    _ => c.parent_span_id = (i > 0).then(|| format!("s{}", r.below(i as u64))),
                }
                c.ended_at = Some(c.started_at + 5);
                out.push(c);
            }
            out.push(s);
        }
    }
    out
}

#[test]
fn model_random_small_traces() {
    let seeds: Vec<u64> = match std::env::var("STEPS_SEED") {
        Ok(s) => vec![s.parse().unwrap()],
        Err(_) => (1..=24).collect(),
    };
    let (mut checked, mut matched, mut shapes) = (0u64, 0u64, [0u64; 4]);
    for seed in seeds {
        let mut r = Rng::new(seed);
        let spans = random_traces(&mut r, 6);
        let fx = Fixture::new("model", spans.clone());
        for q in 0..60 {
            let case = random_case(&mut r);
            let mut want = Vec::new();
            let traces: BTreeSet<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
            for t in traces {
                let rows: Vec<&Span> = spans.iter().filter(|s| s.trace_id == t).collect();
                if let Some(found) = reference(&case.steps, &rows, &case.fields) {
                    // Oldest first: by the start of the trace, then the trace id.
                    let start = rows.iter().map(|s| s.started_at).min().unwrap();
                    want.push((start, t.to_string(), found));
                }
            }
            want.sort();
            let want: Vec<(String, Vec<Vec<String>>)> = want.into_iter().map(|(_, t, f)| (t, f)).collect();
            let got = fx.find(case.json.clone()).unwrap_or_else(|e| panic!("seed {seed} query {q}: {e}\n{}", case.json));
            assert_eq!(got, want, "seed {seed} query {q}: {}", case.json);
            checked += 1;
            matched += u64::from(!want.is_empty());
            for st in &case.steps {
                let k = match (&st.range, st.links.iter().any(|(r, _)| r != "after" && r != "before")) {
                    (None, false) => 0,
                    (None, true) => 1,
                    (Some((0, 0)), _) => 2,
                    _ => 3,
                };
                shapes[k] += 1;
            }
        }
    }
    eprintln!("steps model: {checked} queries, {matched} with a match; steps: order {}, tree {}, none {}, count {}", shapes[0], shapes[1], shapes[2], shapes[3]);
    assert!(matched * 4 > checked, "too few queries match: the model checks little");
    assert!(shapes.iter().all(|n| *n * 20 > shapes.iter().sum::<u64>()), "a shape of step is made too rarely: {shapes:?}");
}

/// Completion uses the end. An end equal to the next start holds. An overlap does not. A missing end is no match.
#[test]
fn completed_after_uses_the_end() {
    let mut tie = sp("tie", "a", None, "tool_call", "check", 10, false, "");
    tie.ended_at = Some(20);
    let mut over = sp("over", "a", None, "tool_call", "check", 10, false, "");
    over.ended_at = Some(21);
    let mut open = sp("open", "a", None, "tool_call", "check", 10, false, "");
    open.ended_at = None;
    let fx = Fixture::new(
        "complete",
        vec![tie, sp("tie", "b", None, "tool_call", "refund", 20, false, ""), over, sp("over", "b", None, "tool_call", "refund", 20, false, ""), open, sp("open", "b", None, "tool_call", "refund", 30, false, "")],
    );
    let q = json!({"steps": [{"as": "check", "span": {"name": "check"}}, {"span": {"name": "refund"}, "completedAfter": "check"}]});
    assert_eq!(fx.ids(q), ["tie"]);
}

/// The first branch that holds is the answer. A trace that matches both branches appears once.
#[test]
fn any_of_keeps_the_first_branch() {
    let fx = Fixture::new("or", vec![sp("run", "a", None, "tool_call", "lookup", 10, false, ""), sp("run", "b", None, "tool_call", "retry_payment", 30, false, "")]);
    let l = fx
        .st
        .find_traces(&serde_json::from_value(json!({"anyOf": [[{"span": {"name": "lookup"}}], [{"span": {"name": "retry_payment"}}]], "limit": 10})).unwrap())
        .unwrap();
    assert_eq!(l.count, 1);
    assert_eq!(l.traces[0].step_branch, Some(0));
    assert_eq!(l.traces[0].step_spans.as_ref().unwrap(), &vec![vec!["a".to_string()]]);
    assert!(fx.err(json!({"steps": [{"span": {}}], "anyOf": [[{"span": {}}]]})).contains("not both"));
}
