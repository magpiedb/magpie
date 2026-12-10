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
        let dir = std::env::temp_dir().join(format!("magpie-server-natural-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
        let spans: Vec<Span> = serde_json::from_value(file["spans"].clone()).unwrap();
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
    assert!(e.contains("POST /v1/traces/find") && e.contains("curl -X POST") && e.contains("\"q\""), "{e}");
    // The example in the message works.
    let example = e.split("-d '").nth(1).unwrap().split('\'').next().unwrap();
    let from_now = s.ok("/v1/traces/find", example).await;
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
    let list = s.call("GET", "/v1/traces/t1/spans", None).await.2;
    assert!(list["spans"][0]["startedAtIso"].is_string(), "{list}");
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
