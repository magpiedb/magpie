//! The query API takes what a person types (ANU-100): times as ISO dates and as "1h", the short text form, the
//! search syntax of the viewer (`q`), conditions at the top of a body, a useful `GET /v1/traces`, and answers with
//! ISO times and dollars next to the raw numbers. On the sample data of testdata/query-examples.json.
//!
//! Each of these failed before ANU-100 (400 "expected i64", 400 "unknown variant", 405 with an empty body).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Sample {
    app: Router,
    store: Arc<Store>,
    dir: std::path::PathBuf,
}

impl Sample {
    fn new(tag: &str) -> Sample {
        let file: Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
        Sample::of(tag, serde_json::from_value(file["spans"].clone()).unwrap())
    }

    fn of(tag: &str, spans: Vec<Span>) -> Sample {
        let dir = std::env::temp_dir().join(format!("magpie-server-natural-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
        store.write(spans).unwrap();
        store.commit().unwrap();
        Sample { app: Server::new(store.clone(), 1 << 20).http(), store, dir }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&str>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
        let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, headers, if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() })
    }

    async fn ok(&self, path: &str, body: &str) -> Value {
        let (status, _, v) = self.call("POST", path, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{path} {body}: {v}");
        v
    }

    fn close(self) {
        drop(self.app);
        Arc::try_unwrap(self.store).ok().expect("one store handle").close().unwrap();
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

/// The trace ids of a trace list.
fn ids(v: &Value) -> Vec<String> {
    v["traces"].as_array().unwrap().iter().map(|t| t["traceId"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn times_as_a_person_writes_them() {
    let s = Sample::new("times");
    // The sample's spans start at 1000 to 9000 ms after 1970.
    for (from, to) in [("\"1970-01-01T00:00:02Z\"", "\"1970-01-01T00:00:06.500Z\""), ("\"1970-01-01T05:30:02+05:30\"", "\"6500\""), ("2000", "6500")] {
        let natural = s.ok("/v1/count", &format!(r#"{{"filter": {{"from": {from}, "to": {to}}}}}"#)).await;
        let ms = s.ok("/v1/count", r#"{"filter": {"from": 2000, "to": 6500}}"#).await;
        assert_eq!(natural, ms, "{from} {to}");
        assert!(ms["count"].as_u64().unwrap() > 0);
    }
    // Back from now: every span of 1970 is older than an hour, none is newer.
    assert_eq!(s.ok("/v1/count", r#"{"filter": {"from": "1h"}}"#).await, json!({"count": 0}));
    assert_eq!(s.ok("/v1/count", r#"{"filter": {"to": "1h"}}"#).await, s.ok("/v1/count", "{}").await);
    assert_eq!(s.ok("/v1/count", r#"{"filter": {"to": "now"}}"#).await, s.ok("/v1/count", "{}").await);
    // Traces, sessions, score filters and exports take them too.
    assert_eq!(ids(&s.ok("/v1/traces/find", r#"{"filter": {"from": "1970-01-01", "to": "7d"}}"#).await).len(), 3);
    assert_eq!(s.ok("/v1/sessions/find", r#"{"filter": {"from": "2w"}}"#).await["sessions"], json!([]));
    let (status, _, _) = s.call("POST", "/v1/export", Some(r#"{"filter": {"from": "2026-12-10T00:00:00Z"}}"#)).await;
    assert_eq!(status, StatusCode::OK);
    // Not a time: a 400 that says what to write, and never quotes the request (D262).
    let (status, _, v) = s.call("POST", "/v1/count", Some(r#"{"filter": {"from": "last tuesday"}}"#)).await;
    let e = v["error"].as_str().unwrap();
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(e.contains("from must be a time") && e.contains("2026-12-10T09:30:00Z") && e.contains("15m") && !e.contains("tuesday"), "{e}");
    s.close();
}

#[tokio::test]
async fn the_short_text_form_and_conditions_at_the_top() {
    let s = Sample::new("text");
    let words = s.ok("/v1/count", r#"{"filter": {"text": {"words": "refund"}}}"#).await;
    assert_eq!(s.ok("/v1/count", r#"{"filter": {"text": "refund"}}"#).await, words);
    assert_eq!(s.ok("/v1/count", r#"{"text": "refund"}"#).await, words, "a condition at the top goes into the filter");
    assert_eq!(s.ok("/v1/count", r#"{"filter": {"errorText": "timeout"}}"#).await, s.ok("/v1/count", r#"{"filter": {"errorText": {"words": "timeout"}}}"#).await);
    let search = s.ok("/v1/search", r#"{"text": "refund", "kind": "tool_call", "limit": 5}"#).await;
    assert_eq!(search["spans"], s.ok("/v1/search", r#"{"filter": {"text": {"words": "refund"}, "kind": "tool_call"}, "limit": 5}"#).await["spans"]);
    // On a trace list a condition of one span is an anySpan; one of the trace stays on the trace.
    let natural = s.ok("/v1/traces/find", r#"{"text": "refund", "model": "gpt-x", "userId": "u1"}"#).await;
    let strict = s.ok("/v1/traces/find", r#"{"filter": {"userId": "u1"}, "anySpan": [{"text": {"words": "refund"}, "model": "gpt-x"}]}"#).await;
    assert_eq!((ids(&natural), natural["count"].clone()), (ids(&strict), strict["count"].clone()));
    assert_eq!(ids(&natural), ["t1"]);
    // A field of neither: still a 400, with an example of the route.
    let (status, _, v) = s.call("POST", "/v1/count", Some(r#"{"txt": "refund"}"#)).await;
    let e = v["error"].as_str().unwrap();
    assert!(status == StatusCode::BAD_REQUEST && e.contains("an unknown field") && e.contains("For example: {\"q\": ") && !e.contains("txt"), "{e}");
    s.close();
}

/// A later prompt can quote a promise that the model never made (docs-site/queries/steps.mdx).
#[tokio::test]
async fn refund_promise_after_a_failed_call() {
    let promise = "Your refund is on its way";
    let mut spans = Vec::new();
    for id in ["promise", "quote", "retry"] {
        let mut fail = Span::new(id, "fail", "tool_call", 1000);
        fail.name = "issue_refund".into();
        fail.ended_at = Some(1100);
        fail.error = Some("timeout".into());
        spans.push(fail);
        if id == "retry" {
            let mut retry = Span::new(id, "retry", "tool_call", 1200);
            retry.name = "issue_refund".into();
            retry.ended_at = Some(1300);
            spans.push(retry);
        }
        let mut reply = Span::new(id, "reply", "model_generation", 1400);
        reply.ended_at = Some(1500);
        if id == "quote" {
            reply.input = promise.into();
            reply.output = "The refund failed".into();
        } else {
            reply.output = promise.into();
        }
        spans.push(reply);
    }
    let s = Sample::of("refund-promise", spans);
    for (field, want) in [("outputText", "promise"), ("inputText", "quote")] {
        let q = json!({"steps": [
            {"as": "fail", "span": {"kind": "tool_call", "name": "issue_refund", "hasError": true}},
            {"span": {"kind": "tool_call"}, "after": "fail", "same": ["name"], "none": true},
            {"completedAfter": "fail", "span": {"kind": "model_generation", (field): {"phrase": promise}}}
        ]});
        assert_eq!(ids(&s.ok("/v1/traces/find", &q.to_string()).await), [want]);
    }
    s.close();
}

/// One field of one span (ANU-162): four model calls, a: Hello -> I love you; b: I love you -> Thank you;
/// c: I love you -> I love you; d: I love -> you.
#[tokio::test]
async fn a_text_in_the_input_or_the_output_only() {
    let calls = [("a", "Hello", "I love you"), ("b", "I love you", "Thank you"), ("c", "I love you", "I love you"), ("d", "I love", "you")];
    let spans = calls.iter().enumerate().map(|(i, (id, input, output))| {
        let mut s = Span::new(*id, "m", "model_generation", 1000 * (i as i64 + 1));
        (s.input, s.output) = (input.to_string(), output.to_string());
        s
    });
    let s = Sample::of("field", spans.collect());
    let love = json!({"phrase": "I love you"});
    for (filter, want) in [
        (json!({"text": love}), vec!["c", "b", "a"]),
        (json!({"inputText": love}), vec!["c", "b"]),
        (json!({"outputText": love}), vec!["c", "a"]),
        (json!({"inputText": love, "outputText": love}), vec!["c"]),
        // The short form is `words`: of `text` each word may be in another field, of the other two not.
        (json!({"text": "I love you"}), vec!["d", "c", "b", "a"]),
        (json!({"inputText": "I love you"}), vec!["c", "b"]),
        (json!({"outputText": "I love you"}), vec!["c", "a"]),
        (json!({"inputText": "hello", "outputText": "love"}), vec!["a"]),
    ] {
        // In `filter` and at the top of the body: a list of spans, a count, a list of traces.
        let in_filter = json!({ "filter": filter }).to_string();
        let at_the_top = filter.to_string();
        for body in [&in_filter, &at_the_top] {
            assert_eq!(ids(&json!({"traces": s.ok("/v1/search", body).await["spans"]})), want, "{body}");
            assert_eq!(s.ok("/v1/count", body).await, json!({"count": want.len()}), "{body}");
        }
        let any_span = json!({"anySpan": [filter]}).to_string();
        for body in [&at_the_top, &any_span] {
            assert_eq!(ids(&s.ok("/v1/traces/find", body).await), want, "traces: {body}");
        }
    }
    s.close();
}

#[tokio::test]
async fn q_is_the_search_syntax_of_the_viewer() {
    let s = Sample::new("q");
    // As the viewer builds it (web/viewer/src/lib/search.ts `traceQuery`): words in one span, fields, is:error.
    for (q, viewer) in [
        ("refund", r#"{"anySpan": [{"text": {"prefix": "refund"}}]}"#),
        ("\"refund policy\" user:u1", r#"{"filter": {"userId": "u1"}, "anySpan": [{"text": {"phrase": "refund policy"}}]}"#),
        ("is:error", r#"{"filter": {"hasError": true}}"#),
        ("model:gpt-y", r#"{"anySpan": [{"model": "gpt-y"}]}"#),
        ("refund lookup kind:tool_call", r#"{"anySpan": [{"and": [{"text": {"words": "refund"}}, {"text": {"prefix": "lookup"}}]}, {"kind": "tool_call"}]}"#),
        ("*fund", r#"{"anySpan": [{"text": {"contains": "fund"}}]}"#),
    ] {
        let natural = s.ok("/v1/traces/find", &json!({ "q": q }).to_string()).await;
        assert_eq!((ids(&natural), &natural["count"]), (ids(&s.ok("/v1/traces/find", viewer).await), &s.ok("/v1/traces/find", viewer).await["count"]), "{q}");
    }
    assert_eq!(ids(&s.ok("/v1/traces/find", r#"{"q": "refund user:u1 is:error"}"#).await), ["t1"]);
    // On spans: every condition on the span itself; with other conditions of the body (and).
    let spans = s.ok("/v1/search", r#"{"q": "refund kind:tool_call", "from": "1970-01-01"}"#).await;
    assert_eq!(spans["spans"], s.ok("/v1/search", r#"{"filter": {"text": {"prefix": "refund"}, "kind": "tool_call"}}"#).await["spans"]);
    assert_eq!(s.ok("/v1/count", r#"{"q": "refund", "filter": {"kind": "agent_run"}}"#).await, s.ok("/v1/count", r#"{"filter": {"kind": "agent_run", "text": {"prefix": "refund"}}}"#).await);
    let (status, _, v) = s.call("POST", "/v1/sessions/find", Some(r#"{"q": "refund"}"#)).await;
    assert!(status == StatusCode::BAD_REQUEST && v["error"].as_str().unwrap().contains("q is taken by"), "{v}");
    s.close();
}

#[tokio::test]
async fn get_v1_traces_says_what_to_send() {
    let s = Sample::new("get");
    let (status, headers, v) = s.call("GET", "/v1/traces", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(headers["allow"], "POST");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("POST /v1/traces/find") && e.contains("content-type: application/json") && e.contains("\"q\""), "{e}");
    // The server does not know the address that the client asked (another port, TLS, a proxy): it names the route, never
    // a fixed address (F171: a server on another port sent people to 127.0.0.1:4318).
    assert!(!e.contains("http://") && !e.contains("127.0.0.1") && !e.contains("4318"), "{e}");
    // The example in the message works.
    let example = e.split("the body ").nth(1).unwrap().split("}").next().unwrap().to_string() + "}";
    let from_now = s.ok("/v1/traces/find", &example).await;
    assert_eq!(from_now["count"], 0, "the sample is from 1970, older than 24h");
    s.close();
}

#[tokio::test]
async fn answers_have_iso_times_and_dollars_next_to_the_raw_numbers() {
    let s = Sample::new("readable");
    let find = s.ok("/v1/traces/find", r#"{"filter": {"traceId": "t1"}}"#).await;
    let t1 = &find["traces"][0];
    // t1: 1000 to 5000 ms, 1,500,000 nano-dollars (the sample of the docs).
    assert_eq!((&t1["startedAt"], &t1["startedAtIso"], &t1["endedAt"], &t1["endedAtIso"]), (&json!(1000), &json!("1970-01-01T00:00:01.000Z"), &json!(5000), &json!("1970-01-01T00:00:05.000Z")));
    assert_eq!((&t1["costNanos"], &t1["costUsd"]), (&json!(1_500_000), &json!(0.0015)));
    // No cost: no costUsd (0 is "no cost known").
    let t2 = s.ok("/v1/traces/find", r#"{"filter": {"traceId": "t3"}}"#).await;
    assert_eq!((t2["traces"][0]["costNanos"].clone(), t2["traces"][0].get("costUsd")), (json!(0), None));
    let trace = s.call("GET", "/v1/traces/t1", None).await.2;
    for sp in trace["spans"].as_array().unwrap() {
        assert_eq!(sp["startedAtIso"].as_str().unwrap().len(), 24, "{sp}");
    }
    let one = s.call("GET", "/v1/traces/t1/spans/m1", None).await.2;
    assert_eq!((&one["startedAtIso"], &one["cost"]), (&json!("1970-01-01T00:00:01.100Z"), &json!(0.0015)));
    // The same names as in the lists, so one reader of a cost works on every answer (the README names both routes).
    let m1 = trace["spans"].as_array().unwrap().iter().find(|sp| sp["spanId"] == "m1").unwrap();
    for sp in [&one, m1] {
        for (raw, usd) in [("cost", "costUsd"), ("inputCost", "inputCostUsd"), ("outputCost", "outputCostUsd")] {
            assert_eq!(sp.get(raw).filter(|c| !c.is_null()), sp.get(usd), "{usd} of {sp}");
        }
        assert_eq!(sp["costUsd"], json!(0.0015), "{sp}");
    }
    let root = trace["spans"].as_array().unwrap().iter().find(|sp| sp["spanId"] != "m1" && sp["cost"].as_f64().unwrap_or(0.0) == 0.0).expect("a span with no cost");
    assert!(root.get("costUsd").is_none(), "no cost, no costUsd: {root}");
    let list = s.call("GET", "/v1/traces/t1/spans", None).await.2;
    assert!(list["spans"][0]["startedAtIso"].is_string(), "{list}");
    let m1 = list["spans"].as_array().unwrap().iter().find(|sp| sp["spanId"] == "m1").unwrap();
    assert_eq!((&m1["cost"], &m1["costUsd"]), (&json!(0.0015), &json!(0.0015)), "{list}");
    let search = s.ok("/v1/search", r#"{"filter": {"traceId": "t1"}}"#).await;
    assert!(search["spans"][0]["startedAtIso"].is_string(), "{search}");
    let sessions = s.ok("/v1/sessions/find", "{}").await;
    assert!(sessions["sessions"][0]["startedAtIso"].is_string(), "{sessions}");
    let session = s.call("GET", "/v1/sessions/s1", None).await.2;
    assert!(session["traces"][0]["startedAtIso"].is_string() && session["session"]["startedAtIso"].is_string(), "{session}");
    s.close();
}

/// The short forms keep the limit of 10,000 parts of a text (D271): `"text": "..."` and `q` become a `words` text,
/// which is counted after that (the review of 2026-12-10: before, they passed the limit).
#[tokio::test]
async fn the_short_forms_keep_the_word_limit() {
    let s = Sample::new("words");
    let many = vec!["w"; 10_001].join(" ");
    for (path, body) in [
        ("/v1/count", format!(r#"{{"filter": {{"text": "{many}"}}}}"#)),
        ("/v1/count", format!(r#"{{"text": "{many}"}}"#)),
        ("/v1/count", format!(r#"{{"q": "{many}"}}"#)),
        ("/v1/traces/find", format!(r#"{{"q": "{many}"}}"#)),
        ("/v1/search", format!(r#"{{"filter": {{"text": "{many}"}}}}"#)),
    ] {
        let (status, _, v) = s.call("POST", path, Some(&body)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path} {}: {v}", &body[..40]);
        assert!(v.to_string().contains("LIST_TOO_LONG"), "{path}: {v}");
    }
    // 10,000 parts are fine.
    let ok = vec!["w"; 10_000].join(" ");
    s.ok("/v1/count", &format!(r#"{{"q": "{ok}"}}"#)).await;
    s.close();
}

/// A `null` is a missing field (README "Query API"), also where a condition at the top of a body meets the same
/// condition in `filter` (F171): `{"userId": "alice", "filter": {"userId": null}}` gave the sessions of every user.
/// And two values that are not the same: both must hold, on every route.
#[tokio::test]
async fn a_null_never_widens_a_query() {
    let span = |trace: &str, user: &str, session: &str, at: i64| {
        let mut s = Span::new(trace, "r", "agent_run", at);
        (s.user_id, s.session_id, s.input) = (Some(user.into()), Some(session.into()), format!("{user} asks"));
        s
    };
    let s = Sample::of("null", vec![span("t1", "alice", "s1", 1_000), span("t2", "bob", "s2", 2_000), span("t3", "alice", "s3", 3_000)]);
    let count = |v: &Value| v["count"].as_u64().unwrap();
    // (route, body with a top-level condition) -> how many. The strict body of each is the first of its group.
    for (want, bodies) in [
        (2, &[
            r#"{"filter": {"userId": "alice"}}"#,
            r#"{"userId": "alice"}"#,
            r#"{"userId": "alice", "filter": null}"#,
            r#"{"userId": "alice", "filter": {}}"#,
            r#"{"userId": "alice", "filter": {"userId": null}}"#,
            r#"{"userId": null, "filter": {"userId": "alice"}}"#,
            r#"{"userId": "alice", "filter": {"userId": "alice"}}"#,
            r#"{"userId": "alice", "from": null, "to": null, "filter": {"from": null, "userId": null, "to": null}}"#,
            r#"{"q": null, "userId": "alice", "filter": {"userId": null}}"#,
        ][..]),
        (1, &[
            r#"{"filter": {"userId": "alice", "from": 2000}}"#,
            r#"{"userId": "alice", "from": 2000, "filter": {"from": null}}"#,
            r#"{"userId": "alice", "from": null, "filter": {"from": 2000}}"#,
            r#"{"userId": "alice", "from": 2000, "filter": {"from": 500}}"#,
            r#"{"userId": "alice", "from": 500, "filter": {"from": 2000}}"#,
            r#"{"userId": "alice", "from": "1970-01-01T00:00:02Z", "filter": {"from": "500"}}"#,
            r#"{"userId": "alice", "to": 2000, "filter": {"to": 9000}}"#,
            r#"{"userId": "alice", "to": 9000, "filter": {"to": 2000}}"#,
        ]),
        // Two users: no session, trace or span is of both.
        (0, &[
            r#"{"userId": "alice", "filter": {"userId": "bob"}}"#,
            r#"{"userId": "bob", "filter": {"userId": "alice"}}"#,
            r#"{"userId": "bob", "filter": {"userId": "alice", "from": 500, "to": 9000}}"#,
            r#"{"userId": "bob", "from": 500, "to": 9000, "filter": {"userId": "alice"}}"#,
            r#"{"userId": "", "filter": {"userId": "alice"}}"#,
            r#"{"userId": "alice", "filter": {"userId": ""}}"#,
            r#"{"from": 2500, "filter": {"to": 1500}}"#,
        ]),
        (3, &["{}", r#"{"userId": null}"#, r#"{"userId": null, "filter": {"userId": null}}"#, r#"{"filter": {"userId": null}, "q": null}"#]),
    ] {
        for path in ["/v1/sessions/find", "/v1/traces/find", "/v1/count"] {
            for body in bodies {
                let v = s.ok(path, body).await;
                assert_eq!(count(&v), want, "{path} {body}: {v}");
            }
        }
        for body in bodies {
            let spans = s.ok("/v1/search", body).await["spans"].as_array().unwrap().len() as u64;
            let rows = s.ok("/v1/aggregate", &format!(r#"{{"groupBy": {{"field": "userId"}}, {}"#, &body[1..]).replace(", }", "}")).await;
            let rows: u64 = rows["rows"].as_array().unwrap().iter().map(|r| r["count"].as_u64().unwrap()).sum();
            assert_eq!((spans, rows), (want, want), "{body}");
        }
    }
    // The groups of `why` take the same short forms.
    let why = |a: &str| format!(r#"{{"a": {a}, "b": {{"userId": "bob"}}}}"#);
    let strict = s.ok("/v1/traces/why", &why(r#"{"filter": {"userId": "alice"}}"#)).await;
    for a in [r#"{"userId": "alice", "filter": {"userId": null}}"#, r#"{"q": null, "userId": "alice"}"#] {
        assert_eq!(s.ok("/v1/traces/why", &why(a)).await["a"], strict["a"], "{a}");
    }
    // A wrong type is still an error, on either side.
    for body in [r#"{"userId": 5, "filter": {"userId": "alice"}}"#, r#"{"userId": "alice", "filter": {"userId": 5}}"#, r#"{"from": true, "filter": {"from": 5}}"#, r#"{"from": 5, "filter": {"from": [1]}}"#] {
        for path in ["/v1/sessions/find", "/v1/traces/find", "/v1/count"] {
            assert_eq!(s.call("POST", path, Some(body)).await.0, StatusCode::BAD_REQUEST, "{path} {body}");
        }
    }
    s.close();
}

/// "`null` is the same as a missing field" (README "Query API"): every field that the OpenAPI document gives a body, on
/// every route that reads one, alone and next to a short form (a body with one is read in another way, `src/input.rs`).
#[tokio::test]
async fn a_null_is_a_missing_field_on_every_route() {
    let s = Sample::new("null-field");
    let doc: Value = serde_json::from_str(magpie_server::openapi::DOCUMENT).unwrap();
    let (mut checked, mut wrong) = (0, Vec::new());
    for (path, base, short) in [
        ("/v1/search", json!({}), Some("q")),
        ("/v1/count", json!({}), Some("text")),
        ("/v1/traces/find", json!({}), Some("q")),
        ("/v1/traces/stats", json!({}), None),
        ("/v1/traces/diff", json!({"a": "t1", "b": "t2"}), None),
        ("/v1/traces/why", json!({"a": {"hasError": true}}), None),
        ("/v1/aggregate", json!({"groupBy": "all"}), Some("text")),
        ("/v1/scores/aggregate", json!({"score": {"name": "quality"}}), None),
        ("/v1/sessions/find", json!({}), Some("from")),
        ("/v1/export/scores", json!({}), None),
    ] {
        let mut schema = &doc["paths"][path]["post"]["requestBody"]["content"]["application/json"]["schema"];
        while let Some(r) = schema["$ref"].as_str() {
            schema = doc.pointer(&r[1..]).unwrap();
        }
        let fields: Vec<String> = schema["properties"].as_object().unwrap().keys().filter(|k| base.get(k.as_str()).is_none()).cloned().collect();
        let mut bases = vec![base.clone()];
        if let Some(k) = short {
            let mut b = base.clone();
            b[k] = if k == "from" { json!("1970-01-01") } else { json!("refund") };
            bases.push(b);
        }
        for base in bases {
            let send = async |v: &Value| {
                let req = Request::builder().method("POST").uri(path).header("content-type", "application/json").body(Body::from(v.to_string())).unwrap();
                let resp = s.app.clone().oneshot(req).await.unwrap();
                let (status, bytes) = (resp.status(), axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap());
                (status, String::from_utf8(bytes.to_vec()).unwrap())
            };
            let plain = send(&base).await;
            assert_eq!(plain.0, StatusCode::OK, "{path} {base}: {}", plain.1);
            for k in fields.iter().filter(|k| base.get(k.as_str()).is_none()) {
                let mut body = base.clone();
                body[k] = Value::Null;
                let with = send(&body).await;
                // `why` says how long it took.
                if with != plain && !(path == "/v1/traces/why" && with.0 == plain.0) {
                    wrong.push(format!("{path} {body}: {} {:.150}", with.0, with.1));
                }
                checked += 1;
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(checked > 150, "{checked}");
    s.close();
}

/// A wrong time gets the sentence about times AND an example of the route that works, as every other body that cannot
/// be read (README "Query API"). Also from the groups of `why`.
#[tokio::test]
async fn a_wrong_time_ends_with_an_example_that_works() {
    let s = Sample::new("example");
    for (path, body) in [
        ("/v1/count", r#"{"from": "yesterday"}"#),
        ("/v1/search", r#"{"filter": {"to": "last week"}}"#),
        ("/v1/traces/find", r#"{"from": "yesterday"}"#),
        ("/v1/traces/stats", r#"{"query": {"filter": {"from": "yesterday"}}}"#),
        ("/v1/traces/why", r#"{"a": {"from": "yesterday"}}"#),
        ("/v1/sessions/find", r#"{"from": "yesterday"}"#),
        ("/v1/aggregate", r#"{"groupBy": "all", "from": "yesterday"}"#),
        ("/v1/scores/aggregate", r#"{"score": {"name": "quality", "from": "yesterday"}}"#),
        ("/v1/export/scores", r#"{"from": "yesterday"}"#),
    ] {
        let (status, _, v) = s.call("POST", path, Some(body)).await;
        let e = v["error"].as_str().unwrap();
        assert!(status == StatusCode::BAD_REQUEST && e.contains("must be a time: ") && !e.contains("yesterday"), "{path}: {e}");
        let (_, example) = e.split_once(" For example: ").unwrap_or_else(|| panic!("{path}: no example: {e}"));
        let req = Request::builder().method("POST").uri(path).header("content-type", "application/json").body(Body::from(example.to_string())).unwrap();
        let status = s.app.clone().oneshot(req).await.unwrap().status();
        assert_eq!(status, StatusCode::OK, "{path}: the example {example}");
    }
    s.close();
}

/// A query that cannot be answered is the same 400 on an empty store as with data (F171): `POST /v1/traces/stats`
/// said 200 and zeros for a new store, so a wrong query looked like a store with nothing in it.
#[tokio::test]
async fn a_wrong_query_is_the_same_error_on_an_empty_store() {
    let (full, empty) = (Sample::new("full"), Sample::of("empty", vec![]));
    let deep = format!("{}{{}}{}", r#"{"not": "#.repeat(40), "}".repeat(40));
    let traces = [
        r#"{"steps": [{"after": "missing"}]}"#.to_string(),
        r#"{"steps": [{"name": "a"}, {"name": "a"}]}"#.into(),
        r#"{"anySpan": [{"text": {"words": "!!"}}]}"#.into(),
        r#"{"root": {"text": {"contains": ""}}}"#.into(),
        r#"{"filter": {"traceId": ""}}"#.into(),
        r#"{"anyScore": [{}]}"#.into(),
        format!(r#"{{"filter": {deep}}}"#),
    ];
    let mut cases: Vec<(&str, String)> = Vec::new();
    for t in &traces {
        cases.push(("/v1/traces/find", t.clone()));
        cases.push(("/v1/traces/stats", format!(r#"{{"query": {t}}}"#)));
        cases.push(("/v1/traces/why", format!(r#"{{"a": {t}}}"#)));
        // A window that no trace is in asks for no trace either.
        let window = format!(r#"{{"filter": {{"from": 1000000, "to": 2000000}}, {}"#, &t[1..]);
        if !t.contains("filter") {
            cases.push(("/v1/traces/find", window.clone()));
            cases.push(("/v1/traces/stats", format!(r#"{{"query": {window}}}"#)));
        }
    }
    for f in [r#"{"text": {"words": "!!"}}"#, r#"{"text": {"contains": ""}}"#, r#"{"text": {"prefix": " "}}"#, &deep] {
        for (path, rest) in [("/v1/search", ""), ("/v1/count", ""), ("/v1/aggregate", r#", "groupBy": "all""#), ("/v1/export", "")] {
            cases.push((path, format!(r#"{{"filter": {f}{rest}}}"#)));
        }
    }
    for (path, body) in [
        ("/v1/aggregate", r#"{"groupBy": {"field": "costNanos"}}"#),
        ("/v1/aggregate", r#"{"groupBy": "all", "percentiles": [{"metric": "durationMs", "p": 200}]}"#),
        ("/v1/aggregate", r#"{"groupBy": "all", "limit": 0}"#),
        ("/v1/scores/aggregate", r#"{"score": {}}"#),
        ("/v1/scores/aggregate", r#"{"score": {"name": ""}}"#),
        ("/v1/scores/aggregate", r#"{"score": {"name": "q"}, "percentiles": [200]}"#),
        ("/v1/sessions/find", r#"{"cursor": "x"}"#),
        ("/v1/traces/find", r#"{"cursor": "x"}"#),
        ("/v1/search", r#"{"cursor": "x"}"#),
        ("/v1/traces/diff", r#"{"a": "", "b": ""}"#),
    ] {
        cases.push((path, body.into()));
    }
    let mut refused = 0;
    for (path, body) in &cases {
        let ((a, _, x), (b, _, y)) = (full.call("POST", path, Some(body)).await, empty.call("POST", path, Some(body)).await);
        let short = &body[..body.len().min(90)];
        assert_eq!((a, &x["error"]), (b, &y["error"]), "{path} {short}");
        refused += (a == StatusCode::BAD_REQUEST) as usize;
    }
    assert!(refused * 10 >= cases.len() * 8, "the cases are wrong queries: {refused} of {} are", cases.len());
    full.close();
    empty.close();
}
