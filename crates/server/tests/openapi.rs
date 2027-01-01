//! The OpenAPI document (`crates/server/openapi.json`, D418) against the code. The routes are checked in
//! `src/openapi.rs`; here the shapes:
//! - the file is valid OpenAPI 3.1 (the official schema of the OpenAPI Initiative, `tests/samples/`);
//! - every shared example (`testdata/query-examples.json`) is checked against the request schema of its route, both
//!   ways: a body the server answers must be valid, and a body the server refuses for its shape (`bad request body:
//!   ...`) must be invalid;
//! - every answer of a test server (the examples, and a walk over every route, the errors too) has a status that the
//!   document lists for the route, and a body valid for it.
//!
//! The answers are checked strictly: every object of the document that lists its fields and says nothing about
//! others gets `additionalProperties: false` here (`close`). The file leaves answers open (a later version may add a
//! field; a client must not break), but a field the server sends and the document does not name fails this test.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use jsonschema::Registry;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

const BASE: &str = "https://magpie.invalid/openapi.json";

struct Api {
    /// The document with every open object closed (`close`).
    strict: Value,
    registry: Registry<'static>,
}

/// `additionalProperties: false` on every schema object that has `properties` and no word about other fields.
fn close(v: &mut Value) {
    match v {
        Value::Object(m) => {
            if m.get("properties").is_some_and(Value::is_object) && !m.contains_key("additionalProperties") && !m.contains_key("unevaluatedProperties") {
                m.insert("additionalProperties".into(), Value::Bool(false));
            }
            for (_, x) in m.iter_mut() {
                close(x);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(close),
        _ => {}
    }
}

/// A `$ref` of the document (`#/...`) made absolute, so a schema taken out of it still finds its references.
fn absolute(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| match (k.as_str(), x) {
                    ("$ref", Value::String(r)) if r.starts_with("#/") => (k.clone(), Value::String(format!("{BASE}{r}"))),
                    _ => (k.clone(), absolute(x)),
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(absolute).collect()),
        x => x.clone(),
    }
}

impl Api {
    fn load() -> Api {
        let doc: Value = serde_json::from_str(magpie_server::openapi::DOCUMENT).unwrap();
        let mut strict = doc.clone();
        close(&mut strict);
        let registry = Registry::new().add(BASE, strict.clone()).unwrap().prepare().unwrap();
        Api { strict, registry }
    }

    /// The errors of `v` against `schema` (a schema object of the document).
    fn errors(&self, schema: &Value, v: &Value) -> Vec<String> {
        let mut s = absolute(schema);
        s["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
        let validator = jsonschema::options().with_registry(&self.registry).build(&s).unwrap_or_else(|e| panic!("schema {schema}: {e}"));
        validator.iter_errors(v).map(|e| format!("{e} (at {})", e.instance_path())).collect()
    }

    /// The path template and the operation of a request: the template with the most fixed parts that matches.
    fn op(&self, method: &str, path: &str) -> (String, &Value) {
        let path = path.split('?').next().unwrap();
        let parts: Vec<&str> = path.split('/').collect();
        let mut best: Option<(usize, &String, &Value)> = None;
        for (template, item) in self.strict["paths"].as_object().unwrap() {
            let t: Vec<&str> = template.split('/').collect();
            if t.len() != parts.len() || !t.iter().zip(&parts).all(|(a, b)| a == b || (a.starts_with('{') && !b.is_empty())) {
                continue;
            }
            let fixed = t.iter().filter(|a| !a.starts_with('{')).count();
            if let Some(op) = item.get(method.to_lowercase()) {
                if best.is_none_or(|(f, _, _)| fixed > f) {
                    best = Some((fixed, template, op));
                }
            }
        }
        let (_, t, op) = best.unwrap_or_else(|| panic!("{method} {path}: no operation in openapi.json"));
        (t.clone(), op)
    }

    /// `#/components/...` -> the object it names.
    fn deref<'a>(&'a self, v: &'a Value) -> &'a Value {
        match v.get("$ref").and_then(Value::as_str) {
            Some(r) => self.strict.pointer(r.trim_start_matches('#')).unwrap_or_else(|| panic!("{r} is not in openapi.json")),
            None => v,
        }
    }

    /// The errors of a JSON request body against the request schema of its route.
    fn request_errors(&self, method: &str, path: &str, body: &Value) -> Vec<String> {
        let (t, op) = self.op(method, path);
        let schema = op.pointer("/requestBody/content/application~1json/schema").unwrap_or_else(|| panic!("{method} {t}: no JSON request body in openapi.json"));
        self.errors(schema, body)
    }

    /// An answer against the document: its status is listed for the route, and its body fits the schema of its
    /// content type (JSON lines: each line fits `x-magpie-item-schema`).
    fn check_answer(&self, method: &str, path: &str, status: StatusCode, content_type: Option<&str>, body: &[u8]) {
        let (t, op) = self.op(method, path);
        let what = || format!("{method} {t} ({path}) answered {status}: {}", String::from_utf8_lossy(&body[..body.len().min(600)]));
        let resp = op["responses"].get(status.as_str()).unwrap_or_else(|| panic!("{}: the status is not in openapi.json", what()));
        let resp = self.deref(resp);
        let Some(content) = resp.get("content").and_then(Value::as_object) else {
            assert!(body.is_empty(), "{}: openapi.json says no body", what());
            return;
        };
        let ct = content_type.unwrap_or("").split(';').next().unwrap().trim().to_ascii_lowercase();
        let media = content.get(&ct).unwrap_or_else(|| panic!("{}: content type {ct:?} is not in openapi.json (it lists {:?})", what(), content.keys().collect::<Vec<_>>()));
        match ct.as_str() {
            "application/json" => {
                let v: Value = serde_json::from_slice(body).unwrap_or_else(|e| panic!("{}: not JSON: {e}", what()));
                let errors = self.errors(&media["schema"], &v);
                assert!(errors.is_empty(), "{}:\n{}", what(), errors.join("\n"));
            }
            "application/x-ndjson" => {
                let item = media.get("x-magpie-item-schema").unwrap_or_else(|| panic!("{}: no x-magpie-item-schema", what()));
                for line in std::str::from_utf8(body).unwrap().lines().filter(|l| !l.trim().is_empty()) {
                    let v: Value = serde_json::from_str(line).unwrap();
                    let errors = self.errors(item, &v);
                    assert!(errors.is_empty(), "{}: line {line}:\n{}", what(), errors.join("\n"));
                }
            }
            "text/plain" | "text/html" => assert!(std::str::from_utf8(body).is_ok(), "{}: not text", what()),
            _ => {} // protobuf: its bytes are checked by the OTLP tests
        }
    }
}

/// One answer: status, content type, body.
struct Answer {
    status: StatusCode,
    content_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn send(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Answer {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap()).await.unwrap();
    let status = resp.status();
    let content_type = resp.headers().get("content-type").map(|v| v.to_str().unwrap().to_string());
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec();
    Answer { status, content_type, body }
}

const JSON: (&str, &str) = ("content-type", "application/json");

/// Sends a request, checks its answer against the document, and returns it.
async fn checked(api: &Api, app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Answer {
    let a = send(app, method, path, headers, body).await;
    api.check_answer(method, path, a.status, a.content_type.as_deref(), &a.body);
    a
}

fn store(dir: &std::path::Path) -> Arc<Store> {
    Arc::new(Store::open(dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap())
}

#[test]
fn the_document_is_valid_openapi_3_1() {
    // The schema of OpenAPI 3.1.x documents (2025-09-15), from https://spec.openapis.org/oas/3.1/schema/2025-09-15.
    let oas: Value = serde_json::from_str(include_str!("samples/oas-3.1-schema-2025-09-15.json")).unwrap();
    let doc: Value = serde_json::from_str(magpie_server::openapi::DOCUMENT).unwrap();
    let validator = jsonschema::validator_for(&oas).unwrap();
    let errors: Vec<String> = validator.iter_errors(&doc).map(|e| format!("{e} (at {})", e.instance_path())).collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    // And every schema of the document is a valid JSON Schema 2020-12 (the OpenAPI schema does not look inside them).
    let api = Api::load();
    for (name, _) in api.strict["components"]["schemas"].as_object().unwrap() {
        api.errors(&json!({"$ref": format!("#/components/schemas/{name}")}), &json!(null));
    }
}

/// A 400 for the shape of a body: the schema must refuse that body too. (A 400 of the engine, `invalid query: ...`,
/// or of a value a schema cannot see, a time in words, is not about the shape.)
fn shape_refusal(message: &str) -> bool {
    message.starts_with("bad request body: ") && !message.contains("must be a time")
}

#[tokio::test]
async fn every_shared_example_fits_the_document_both_ways() {
    let api = Api::load();
    let file: Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let app = Server::new(store.clone(), 1 << 20).http();
    let spans: Vec<Span> = serde_json::from_value(file["spans"].clone()).unwrap();
    store.write(spans).unwrap();
    let scores = json!({"scores": file["scores"]});
    assert!(api.request_errors("POST", "/v1/scores", &scores).is_empty());
    let a = checked(&api, &app, "POST", "/v1/scores", &[JSON], Some(&scores.to_string())).await;
    assert_eq!(a.status, StatusCode::OK);
    store.commit().unwrap();

    let (mut valid, mut refused, mut other) = (0, 0, 0);
    for ex in file["examples"].as_array().unwrap() {
        let (name, arg) = (ex["name"].as_str().unwrap(), &ex["arg"]);
        let id = || arg.as_str().unwrap().to_owned();
        let (method, path, body): (&str, String, Option<Value>) = match ex["call"].as_str().unwrap() {
            "search" | "searchPage" => ("POST", "/v1/search".into(), Some(arg.clone())),
            "count" => ("POST", "/v1/count".into(), Some(json!({"filter": arg}))),
            "findTraces" => ("POST", "/v1/traces/find".into(), Some(arg.clone())),
            "aggregate" => ("POST", "/v1/aggregate".into(), Some(arg.clone())),
            "aggregateScores" => ("POST", "/v1/scores/aggregate".into(), Some(arg.clone())),
            "writeScores" => ("POST", "/v1/scores".into(), Some(json!({"scores": arg}))),
            "findSessions" => ("POST", "/v1/sessions/find".into(), Some(arg.clone())),
            "diffTraces" => ("POST", "/v1/traces/diff".into(), Some(arg.clone())),
            "whyTraces" => ("POST", "/v1/traces/why".into(), Some(arg.clone())),
            "checkContract" => ("POST", "/v1/contracts/check".into(), Some(arg.clone())),
            "verifyContract" => ("POST", "/v1/contracts/verify".into(), Some(arg.clone())),
            "getTrace" => ("GET", format!("/v1/traces/{}", id()), None),
            "getScores" => ("GET", format!("/v1/traces/{}/scores", id()), None),
            "getSessionScores" => ("GET", format!("/v1/sessions/{}/scores", id()), None),
            "getSession" => ("GET", format!("/v1/sessions/{}", id()), None),
            "getSpan" => ("GET", format!("/v1/traces/{}/spans/{}", arg["traceId"].as_str().unwrap(), arg["spanId"].as_str().unwrap()), None),
            "traceSpans" => {
                let params: Vec<String> =
                    ["limit", "cursor"].iter().filter(|k| !arg[**k].is_null()).map(|k| format!("{k}={}", arg[*k].as_str().map_or_else(|| arg[*k].to_string(), str::to_owned))).collect();
                ("GET", format!("/v1/traces/{}/spans?{}", arg["traceId"].as_str().unwrap(), params.join("&")), None)
            }
            // Not an HTTP route: spans come in over OTLP. To the store, as `tests/examples.rs` does.
            "write" => {
                if let Ok(spans) = serde_json::from_value::<Vec<Span>>(arg.clone()) {
                    if store.write(spans).is_ok() {
                        store.commit().unwrap();
                    }
                }
                continue;
            }
            other => panic!("{name}: unknown call {other}"),
        };
        let text = body.as_ref().map(Value::to_string);
        let a = checked(&api, &app, method, &path, &[JSON], text.as_deref()).await;
        let Some(body) = body else { continue };
        let errors = api.request_errors(method, &path, &body);
        let message = a.json()["error"].as_str().unwrap_or("").to_string();
        if a.status == StatusCode::OK {
            assert!(errors.is_empty(), "{name}: the server answers this body, openapi.json refuses it:\n{}\n{body}", errors.join("\n"));
            valid += 1;
        } else if a.status == StatusCode::BAD_REQUEST && shape_refusal(&message) {
            assert!(!errors.is_empty(), "{name}: the server refuses this body ({message}), openapi.json takes it: {body}");
            refused += 1;
        } else {
            other += 1;
        }
    }
    eprintln!("examples: {valid} answered and valid, {refused} refused for their shape and invalid, {other} refused by the engine");
    assert!(valid > 150 && refused > 10, "too few examples checked: {valid} valid, {refused} refused");
}

/// The short forms a person writes (`input.rs`) are in the request schemas, and the strict delete takes none.
#[tokio::test]
async fn the_short_forms_are_in_the_document() {
    let api = Api::load();
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let app = Server::new(store.clone(), 1 << 20).http();
    for (path, body) in [
        ("/v1/search", json!({"q": "refund model:gpt-x is:error", "from": "24h", "limit": 5})),
        ("/v1/search", json!({"text": "refund", "model": "gpt-x", "from": "2026-12-10", "to": "now"})),
        ("/v1/search", json!({"inputText": "refund", "outputText": {"phrase": "sorry"}})),
        ("/v1/count", json!({"filter": {"inputText": "refund", "outputText": "sorry"}})),
        ("/v1/traces/find", json!({"inputText": "refund", "outputText": "sorry", "userId": "u1"})),
        ("/v1/aggregate", json!({"outputText": "sorry", "groupBy": {"field": "model"}})),
        ("/v1/export", json!({"inputText": "refund"})),
        ("/v1/traces/why", json!({"a": {"outputText": "sorry"}})),
        ("/v1/count", json!({"q": "refund", "filter": {"errorText": "timeout", "from": "1h ago"}})),
        ("/v1/traces/find", json!({"q": "refund", "userId": "u1", "costNanos": {"min": 1}, "model": "gpt-x", "from": "7d", "previewChars": 50})),
        ("/v1/traces/find", json!({"anySpan": [{"text": "refund"}], "steps": [{"as": "a", "span": {"text": "x", "from": "1h"}}, {"span": {"kind": "tool_call"}, "after": "a"}]})),
        ("/v1/aggregate", json!({"q": "kind:model_generation", "from": "7d", "groupBy": {"field": "model"}, "metrics": ["costNanos"], "percentiles": [{"p": 95}]})),
        ("/v1/export", json!({"q": "refund", "from": "1h"})),
        ("/v1/export/scores", json!({"from": "7d", "to": "now"})),
        ("/v1/scores/aggregate", json!({"score": {"name": "quality", "from": "7d"}, "traces": {"from": "30d"}, "groupBy": {"time": {"bucketMs": 86400000}}})),
        ("/v1/sessions/find", json!({"userId": "u1", "from": "7d", "limit": 20})),
        ("/v1/traces/stats", json!({"query": {"filter": {"from": "24h"}, "anySpan": [{"text": "refund"}]}, "bars": 10})),
        ("/v1/traces/why", json!({"a": {"q": "refund is:error", "from": "24h"}})),
        ("/v1/traces/why", json!({"a": {"hasError": true, "from": "2026-12-10"}, "b": {"userId": "u1", "model": "gpt-x", "text": "refund", "filter": {"to": "now"}}, "compare": "whole", "limit": 3})),
    ] {
        let errors = api.request_errors("POST", path, &body);
        assert!(errors.is_empty(), "{path} {body}: {}", errors.join("\n"));
        let a = checked(&api, &app, "POST", path, &[JSON], Some(&body.to_string())).await;
        assert_eq!(a.status, StatusCode::OK, "{path} {body}: {}", String::from_utf8_lossy(&a.body));
    }
    // `q` is not taken by sessions and by the routes with plain bodies; a time in words is not taken by a delete.
    for (path, body) in [
        ("/v1/sessions/find", json!({"q": "refund"})),
        ("/v1/scores/aggregate", json!({"q": "refund", "score": {"name": "x"}})),
        ("/v1/traces/stats", json!({"q": "refund"})),
        ("/v1/traces/why", json!({"q": "refund"})),
        ("/v1/traces/why", json!({"a": {"q": "refund", "limit": 5}})),
        ("/v1/traces/delete", json!({"filter": {"from": "1h"}})),
        ("/v1/traces/delete", json!({"filter": {"anySpan": [{"text": "refund"}]}})),
        ("/v1/traces/delete", json!({"filter": {"anySpan": [{"inputText": {"words": "refund"}}]}})),
        ("/v1/traces/delete", json!({"filter": {"root": {"not": {"outputText": {"phrase": "refund policy"}}}}})),
        ("/v1/traces/delete", json!({"userId": "u1", "sessionId": "s1"})),
    ] {
        assert!(!api.request_errors("POST", path, &body).is_empty(), "{path} {body}: openapi.json takes it");
        let a = checked(&api, &app, "POST", path, &[JSON], Some(&body.to_string())).await;
        assert_eq!(a.status, StatusCode::BAD_REQUEST, "{path} {body}: {}", String::from_utf8_lossy(&a.body));
    }
}

/// Every route answers as the document says: statuses, content types and bodies, the errors too.
#[tokio::test]
async fn every_route_answers_as_the_document_says() {
    let api = Api::load();
    let file: Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir.path().join("store"));
    let app = Server::new(store.clone(), 1 << 20).with_ui().with_mcp().http();
    let spans: Vec<Span> = serde_json::from_value(file["spans"].clone()).unwrap();
    store.write(spans).unwrap();
    checked(&api, &app, "POST", "/v1/scores", &[JSON], Some(&json!({"scores": file["scores"]}).to_string())).await;
    store.commit().unwrap();

    // OTLP/JSON in: taken, a refused span (a partial success), a bad body, a wrong content type.
    let otlp = json!({"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "shop"}}]}, "scopeSpans": [{"spans": [
        {"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174", "name": "chat gpt-4o", "kind": 3, "startTimeUnixNano": "1796895000000000000", "endTimeUnixNano": "1796895001000000000",
         "attributes": [{"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}}, {"key": "gen_ai.request.model", "value": {"stringValue": "gpt-4o"}}, {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "1000"}}, {"key": "gen_ai.usage.output_tokens", "value": {"intValue": "200"}}]}]}]}]});
    for path in ["/v1/traces", "/api/public/otel/v1/traces"] {
        let a = checked(&api, &app, "POST", path, &[JSON], Some(&otlp.to_string())).await;
        assert_eq!(a.status, StatusCode::OK);
    }
    let one_bad = json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": "zz", "spanId": "eee19b7ec3c1b175", "name": "x", "startTimeUnixNano": "1"}]}]}]});
    let a = checked(&api, &app, "POST", "/v1/traces", &[JSON], Some(&one_bad.to_string())).await;
    assert!(a.json()["partialSuccess"]["rejectedSpans"].is_string(), "{}", a.json());
    assert_eq!(checked(&api, &app, "POST", "/v1/traces", &[JSON], Some("[1]")).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(checked(&api, &app, "POST", "/v1/traces", &[("content-type", "text/plain")], Some("x")).await.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let metrics = json!({"resourceMetrics": [{"scopeMetrics": [{"metrics": [{"name": "m", "gauge": {"dataPoints": [{"asInt": "1", "timeUnixNano": "1"}]}}]}]}]});
    let a = checked(&api, &app, "POST", "/v1/metrics", &[JSON], Some(&metrics.to_string())).await;
    assert!(a.json()["partialSuccess"]["rejectedDataPoints"].is_string(), "{}", a.json());
    let logs = json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [{"timeUnixNano": "1", "body": {"stringValue": "hello"}}]}]}]});
    let a = checked(&api, &app, "POST", "/v1/logs", &[JSON], Some(&logs.to_string())).await;
    assert!(a.json()["partialSuccess"]["rejectedLogRecords"].is_string(), "{}", a.json());
    store.commit().unwrap();

    // A running trace (its root has no end yet): a row of a list has `endedAt: null` and no `endedAtIso`.
    let mut running = Span::new("running-1", "run1", "agent_run", 1_796_895_000_000);
    running.input = "still at work".into();
    store.write(vec![running]).unwrap();
    store.commit().unwrap();
    let a = checked(&api, &app, "POST", "/v1/traces/find", &[JSON], Some(r#"{"filter": {"traceId": "running-1"}}"#)).await;
    let row = &a.json()["traces"][0];
    assert!(row["endedAt"].is_null() && row.get("endedAtIso").is_none(), "{row}");

    // Reads.
    let a = checked(&api, &app, "POST", "/v1/traces/find", &[JSON], Some(r#"{"q": "refund", "limit": 1, "previewChars": 20}"#)).await;
    assert!(a.json()["nextCursor"].is_string());
    let cursor = a.json()["nextCursor"].as_str().unwrap().to_string();
    checked(&api, &app, "POST", "/v1/traces/find", &[JSON], Some(&json!({"q": "refund", "limit": 1, "cursor": cursor, "previewChars": 20}).to_string())).await;
    checked(&api, &app, "POST", "/v1/traces/find", &[JSON], Some(r#"{"filter": {"traceId": "5b8efff798038103d269b633813fc60c"}}"#)).await;
    checked(&api, &app, "POST", "/v1/traces/find", &[JSON], Some(r#"{"steps": [{"as": "r", "span": {"kind": "agent_run"}}, {"span": {"kind": "tool_call"}, "childOf": "r"}]}"#)).await;
    checked(&api, &app, "POST", "/v1/traces/stats", &[JSON], Some("{}")).await;
    // Run diff: a diff with every kind of row and field (t1 has a failed tool step, t2 has none), and a trace with itself.
    let a = checked(&api, &app, "POST", "/v1/traces/diff", &[JSON], Some(r#"{"a": "t1", "b": "t2", "previewChars": 5, "thresholds": {"durationMs": 0, "cost": null}}"#)).await;
    assert_eq!((a.status, &a.json()["counts"]["onlyA"]), (StatusCode::OK, &json!(1)), "{}", a.json());
    let a = checked(&api, &app, "POST", "/v1/traces/diff", &[JSON], Some(r#"{"a": "t1", "b": "t1"}"#)).await;
    assert_eq!(a.json()["firstDifference"], Value::Null);
    // Why: facts of every field of the document (a run that fails has the word and the tool; some have a word inside).
    let mut spans = Vec::new();
    for i in 0..80i64 {
        let (t, bad) = (format!("why{i:02}"), i < 40);
        let sp = |id: &str, kind: &str, name: &str, at: i64, input: &str, output: &str| {
            let mut s = Span::new(&t, format!("{t}-{id}"), kind, 900_000_000 + i * 1000 + at);
            (s.name, s.ended_at, s.input, s.output) = (name.into(), Some(s.started_at + 10), input.into(), output.into());
            s
        };
        let mut first = sp("1", "tool_call", "stock", 10, "item", if bad { "the old shelf list of monday" } else { "the list" });
        first.attributes = Some(json!({"plan": if bad { "trial" } else { "paid" }}));
        let mut last = sp("2", "tool_call", "pay", 50, if bad && i % 2 == 0 { "twice" } else { "once" }, "");
        if bad {
            (last.status, last.error) = (magpiedb::Status::Error, Some("card was refused by the bank".into()));
        }
        spans.extend([sp("0", "agent_run", "shop", 0, "buy", ""), first, last]);
    }
    store.write(spans).unwrap();
    store.commit().unwrap();
    let group = |bad: bool| (0..80).filter(|i| (*i < 40) == bad).map(|i| format!("why{i:02}")).collect::<Vec<_>>();
    for body in [
        json!({"a": {"traceIds": group(true)}, "b": {"traceIds": group(false)}}),
        json!({"a": {"filter": {"hasError": true, "from": 900_000_000}}, "maxRuns": 20}),
        json!({"a": {"traceIds": ["why00"]}, "b": {"traceIds": ["none"]}}),
    ] {
        let a = checked(&api, &app, "POST", "/v1/traces/why", &[JSON], Some(&body.to_string())).await;
        assert_eq!(a.status, StatusCode::OK, "{body}: {}", a.json());
    }
    let a = checked(&api, &app, "POST", "/v1/traces/why", &[JSON], Some(&json!({"a": {"traceIds": group(true)}, "b": {"traceIds": group(false)}}).to_string())).await.json();
    assert!(a["errors"][0]["fact"].is_string() && a["facts"][0]["sameRuns"][0]["field"].is_string() && a["facts"][1]["inside"].is_number(), "{a:#}");
    checked(&api, &app, "POST", "/v1/traces/stats", &[JSON], Some(r#"{"query": {"filter": {"from": 0}}, "bars": 4}"#)).await;
    checked(&api, &app, "POST", "/v1/search", &[JSON], Some(r#"{"q": "refund", "previewChars": 10}"#)).await;
    checked(&api, &app, "POST", "/v1/aggregate", &[JSON], Some(r#"{"groupBy": {"time": {"bucketMs": 1000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos", "inputTokens"], "percentiles": [{"p": 50}, {"p": 99, "of": "costNanos"}]}"#)).await;
    checked(&api, &app, "POST", "/v1/scores/aggregate", &[JSON], Some(r#"{"score": {"name": "quality"}, "groupBy": {"traceField": "model"}, "percentiles": [50]}"#)).await;
    checked(&api, &app, "POST", "/v1/sessions/find", &[JSON], Some("{}")).await;
    checked(&api, &app, "GET", "/v1/sessions/s1", &[], None).await;
    checked(&api, &app, "GET", "/v1/traces/5b8efff798038103d269b633813fc60c", &[], None).await;
    checked(&api, &app, "GET", "/v1/traces/5b8efff798038103d269b633813fc60c/spans?limit=1", &[], None).await;
    checked(&api, &app, "GET", "/v1/traces/5b8efff798038103d269b633813fc60c/spans/eee19b7ec3c1b174", &[], None).await;
    checked(&api, &app, "GET", "/v1/traces/t1/spans?limit=1", &[], None).await;
    checked(&api, &app, "GET", "/v1/traces/t1/spans/r1", &[], None).await;
    let a = checked(&api, &app, "POST", "/v1/export", &[JSON], Some("{}")).await;
    assert!(String::from_utf8_lossy(&a.body).lines().count() > 5);
    let a = checked(&api, &app, "POST", "/v1/export/scores", &[JSON], Some("{}")).await;
    assert!(String::from_utf8_lossy(&a.body).lines().count() > 1);
    checked(&api, &app, "GET", "/v1/storage", &[], None).await;
    checked(&api, &app, "GET", "/v1/mask", &[], None).await;
    checked(&api, &app, "GET", "/v1/version", &[], None).await;
    let a = checked(&api, &app, "GET", "/v1/openapi.json", &[], None).await;
    assert_eq!(a.body, magpie_server::openapi::DOCUMENT.as_bytes(), "the server serves the committed file");
    checked(&api, &app, "GET", "/healthz", &[], None).await;
    checked(&api, &app, "GET", "/metrics", &[], None).await;
    checked(&api, &app, "GET", "/", &[], None).await;
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
    assert_eq!(checked(&api, &app, "POST", "/mcp", &[JSON, ("accept", "application/json, text/event-stream")], Some(&init.to_string())).await.status, StatusCode::OK);
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(checked(&api, &app, "POST", "/mcp", &[JSON, ("accept", "application/json, text/event-stream")], Some(&note.to_string())).await.status, StatusCode::ACCEPTED);
    checked(&api, &app, "POST", "/mcp", &[JSON], Some("[1]")).await;

    // Errors of the query API.
    for (method, path, body) in [
        ("POST", "/v1/search", r#"{"nope": 1}"#),
        ("POST", "/v1/search", r#"{"limit": 10001}"#),
        ("POST", "/v1/traces/find", r#"{"cursor": "bad"}"#),
        ("POST", "/v1/traces/stats", r#"{"bars": 1}"#),
        ("POST", "/v1/traces/diff", r#"{"a": "t1"}"#),
        ("POST", "/v1/traces/diff", r#"{"a": "t1", "b": "t2", "maxSteps": 0}"#),
        ("POST", "/v1/traces/why", r#"{}"#),
        ("POST", "/v1/traces/why", r#"{"a": {}}"#),
        ("POST", "/v1/traces/why", r#"{"a": {"hasError": true}, "maxRuns": 3}"#),
        ("POST", "/v1/aggregate", r#"{"metrics": ["nope"]}"#),
        ("GET", "/v1/traces/t1/spans?nope=1", ""),
        ("POST", "/v1/traces/delete", r#"{"filter": {}}"#),
    ] {
        let a = checked(&api, &app, method, path, &[JSON], (!body.is_empty()).then_some(body)).await;
        assert_eq!(a.status, StatusCode::BAD_REQUEST, "{method} {path} {body}");
    }
    for path in ["/v1/traces/none", "/v1/traces/none/spans/none", "/v1/sessions/none"] {
        assert_eq!(checked(&api, &app, "GET", path, &[], None).await.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(checked(&api, &app, "POST", "/v1/traces/diff", &[JSON], Some(r#"{"a": "t1", "b": "none"}"#)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(checked(&api, &app, "GET", "/v1/storage", &[("x-magpie-tenant", "acme")], None).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(checked(&api, &app, "POST", "/v1/scores", &[], Some("{}")).await.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(checked(&api, &app, "POST", "/v1/scores", &[JSON], Some(r#"{"scores": [{"value": 1}]}"#)).await.status, StatusCode::BAD_REQUEST);
    let cross = [JSON, ("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")];
    assert_eq!(checked(&api, &app, "POST", "/v1/search", &cross, Some("{}")).await.status, StatusCode::FORBIDDEN);
    let big = format!(r#"{{"q": "{}"}}"#, "a".repeat(2 << 20));
    assert_eq!(checked(&api, &app, "POST", "/v1/search", &[JSON], Some(&big)).await.status, StatusCode::PAYLOAD_TOO_LARGE);

    // Writes last: a delete and the purge.
    let a = checked(&api, &app, "POST", "/v1/traces/delete", &[JSON], Some(r#"{"traceIds": ["t1"]}"#)).await;
    assert_eq!(a.json()["tracesDeleted"], 1, "{}", a.json());
    checked(&api, &app, "POST", "/v1/traces/delete", &[JSON], Some(r#"{"filter": {"from": 0, "anySpan": [{"text": {"words": "refund"}}]}}"#)).await;
    checked(&api, &app, "POST", "/v1/purge", &[JSON], None).await;

    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
}

/// With API keys: the 401 and 403 of the document, and the document itself behind a read key.
#[tokio::test]
async fn keys_answer_as_the_document_says() {
    let api = Api::load();
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir.path().join("store"));
    let (read, read_line) = magpie_server::auth::new_key("default", "read").unwrap();
    let (write, write_line) = magpie_server::auth::new_key("default", "write").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{read_line}\n{write_line}\n")).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).with_mcp().http();
    let (r, w) = (format!("Bearer {read}"), format!("Bearer {write}"));
    for path in ["/v1/openapi.json", "/v1/version", "/v1/storage", "/metrics"] {
        assert_eq!(checked(&api, &app, "GET", path, &[], None).await.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(checked(&api, &app, "GET", path, &[("authorization", &w)], None).await.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(checked(&api, &app, "GET", path, &[("authorization", &r)], None).await.status, StatusCode::OK, "{path}");
    }
    assert_eq!(checked(&api, &app, "POST", "/v1/traces/find", &[JSON, ("authorization", &r), ("x-magpie-tenant", "other")], Some("{}")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(checked(&api, &app, "POST", "/v1/scores", &[JSON, ("authorization", &r)], Some(r#"{"scores": []}"#)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(checked(&api, &app, "POST", "/v1/traces", &[JSON, ("authorization", &r)], Some("{}")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(checked(&api, &app, "POST", "/v1/traces", &[JSON], Some("{}")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(checked(&api, &app, "POST", "/mcp", &[JSON], Some("{}")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(checked(&api, &app, "GET", "/healthz", &[], None).await.status, StatusCode::OK);
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
}

/// The MCP browser login (`src/oauth.rs`): every route, its errors too, checked against the document. The whole flow
/// and what it refuses: `tests/oauth.rs`.
#[tokio::test]
async fn the_mcp_login_answers_as_the_document_says() {
    let api = Api::load();
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir.path().join("store"));
    let (read, line) = magpie_server::auth::new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{line}\n")).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let oauth = Arc::new(magpie_server::oauth::OAuth::open("https://magpie.example.com", dir.path().join("mcp-logins.json"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).with_mcp().with_oauth(oauth).http();
    // A request with its headers back (Location, Set-Cookie), checked against the document.
    let go = |method: &'static str, path: String, headers: Vec<(&'static str, String)>, body: Option<String>| {
        let (app, api) = (app.clone(), &api);
        async move {
            let mut req = Request::builder().method(method).uri(&path);
            for (k, v) in &headers {
                req = req.header(*k, v);
            }
            let resp = app.oneshot(req.body(body.map_or(Body::empty(), Body::from)).unwrap()).await.unwrap();
            let (status, h) = (resp.status(), resp.headers().clone());
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec();
            let route = path.split('?').next().unwrap().to_string();
            api.check_answer(method, &route, status, h.get("content-type").map(|v| v.to_str().unwrap()), &bytes);
            (status, h, String::from_utf8(bytes).unwrap())
        }
    };
    let json_h = || vec![("content-type", "application/json".to_string())];
    let form_h = || vec![("content-type", "application/x-www-form-urlencoded".to_string())];
    for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp", "/.well-known/oauth-authorization-server"] {
        assert_eq!(go("GET", path.into(), vec![], None).await.0, StatusCode::OK, "{path}");
    }
    // /mcp with no key: the 401 that points to the metadata.
    let (status, h, _) = go("POST", "/mcp".into(), json_h(), Some("{}".into())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(h["www-authenticate"].to_str().unwrap().starts_with("Bearer resource_metadata=\"https://magpie.example.com/.well-known/oauth-protected-resource/mcp\""));

    // Register: 201, 400, 415, 403 (another site).
    let reg = json!({"client_name": "Doc", "redirect_uris": ["http://127.0.0.1/cb"]}).to_string();
    let (status, _, body) = go("POST", "/oauth/register".into(), json_h(), Some(reg.clone())).await;
    assert_eq!(status, StatusCode::CREATED);
    let client_id = serde_json::from_str::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_string();
    assert_eq!(go("POST", "/oauth/register".into(), json_h(), Some(r#"{"redirect_uris": ["http://evil.example/cb"]}"#.into())).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go("POST", "/oauth/register".into(), vec![("content-type", "text/plain".into())], Some(reg.clone())).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let mut cross = json_h();
    cross.push(("sec-fetch-site", "cross-site".into()));
    assert_eq!(go("POST", "/oauth/register".into(), cross, Some(reg)).await.0, StatusCode::FORBIDDEN);

    // The page: 200; an unknown app: 400 (a page); no PKCE: 400 (a page, never a redirect).
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"; // RFC 7636 Appendix B
    let authorize = |client: &str, pkce: bool| {
        let mut q = format!("/oauth/authorize?response_type=code&client_id={client}&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcb&state=s");
        if pkce {
            q += &format!("&code_challenge={challenge}&code_challenge_method=S256");
        }
        q
    };
    let (status, h, page) = go("GET", authorize(&client_id, true), vec![], None).await;
    assert_eq!(status, StatusCode::OK);
    let field = |name: &str| {
        let at = page.find(&format!("name=\"{name}\" value=\"")).unwrap() + name.len() + 15;
        page[at..at + page[at..].find('"').unwrap()].to_string()
    };
    let (request, csrf) = (field("request"), field("csrf"));
    let cookie = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(go("GET", authorize("mgpc_none", true), vec![], None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go("GET", authorize(&client_id, false), vec![], None).await.0, StatusCode::BAD_REQUEST);

    // The form: 415, 403 (no cookie; another site), 401 (a wrong key), 200 (the question), 303 (allowed), 400 (used).
    let consent = |extra: &str, with_cookie: bool| {
        let mut h = form_h();
        h.push(("sec-fetch-site", "same-origin".into()));
        if with_cookie {
            h.push(("cookie", cookie.clone()));
        }
        (h, Some(format!("request={request}&csrf={csrf}&{extra}")))
    };
    let (_, body) = consent("action=check", true);
    assert_eq!(go("POST", "/oauth/authorize".into(), json_h(), body).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (h, body) = consent("action=check&credential=x", false);
    assert_eq!(go("POST", "/oauth/authorize".into(), h, body).await.0, StatusCode::FORBIDDEN);
    let (mut h, body) = consent("action=check&credential=x", true);
    h[1].1 = "cross-site".into();
    assert_eq!(go("POST", "/oauth/authorize".into(), h, body).await.0, StatusCode::FORBIDDEN);
    let (h, body) = consent("action=check&credential=mgp_0", true);
    assert_eq!(go("POST", "/oauth/authorize".into(), h, body).await.0, StatusCode::UNAUTHORIZED);
    let (h, body) = consent(&format!("action=check&credential={read}"), true);
    assert_eq!(go("POST", "/oauth/authorize".into(), h, body).await.0, StatusCode::OK);
    let (h, body) = consent("action=allow", true);
    let (status, h, _) = go("POST", "/oauth/authorize".into(), h, body).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = h["location"].to_str().unwrap().to_string();
    let code = location.split("code=").nth(1).unwrap().split('&').next().unwrap().to_string();
    let (h, body) = consent("action=allow", true);
    assert_eq!(go("POST", "/oauth/authorize".into(), h, body).await.0, StatusCode::BAD_REQUEST);

    // Tokens: 200, 400; revocation: 200, 400.
    let redeem = format!("grant_type=authorization_code&code={code}&code_verifier={verifier}&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcb");
    let (status, _, body) = go("POST", "/oauth/token".into(), form_h(), Some(redeem.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refresh = serde_json::from_str::<Value>(&body).unwrap()["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(go("POST", "/oauth/token".into(), form_h(), Some(redeem)).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go("POST", "/oauth/token".into(), json_h(), Some("{}".into())).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go("POST", "/oauth/revoke".into(), form_h(), Some(format!("token={refresh}"))).await.0, StatusCode::OK);
    assert_eq!(go("POST", "/oauth/revoke".into(), form_h(), Some(String::new())).await.0, StatusCode::BAD_REQUEST);
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
}

/// The answers of the limits of the MCP login and of a trusted proxy whose forwarding headers name no caller
/// (ANU-117), as the document says, with the `Retry-After` it names.
#[tokio::test]
async fn the_limits_of_the_mcp_login_answer_as_the_document_says() {
    let api = Api::load();
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir.path().join("store"));
    let (_, line) = magpie_server::auth::new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{line}\n")).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let proxies = vec!["10.0.0.0/8".parse().unwrap()];
    let oauth = Arc::new(magpie_server::oauth::OAuth::open("https://magpie.example.com", dir.path().join("mcp-logins.json"), true).unwrap().with_trusted_proxies(proxies));
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).with_mcp().with_oauth(oauth).http();
    // Each request through the proxy 10.0.0.1, for the caller that `xff` names.
    let go = |method: &'static str, path: String, xff: &'static str, mut headers: Vec<(&'static str, String)>, body: Option<String>| {
        let (app, api) = (app.clone(), &api);
        headers.push(("x-forwarded-for", xff.into()));
        async move {
            let mut req = Request::builder().method(method).uri(&path).extension(axum::extract::ConnectInfo("10.0.0.1:443".parse::<std::net::SocketAddr>().unwrap()));
            for (k, v) in &headers {
                req = req.header(*k, v);
            }
            let resp = app.oneshot(req.body(body.map_or(Body::empty(), Body::from)).unwrap()).await.unwrap();
            let (status, h) = (resp.status(), resp.headers().clone());
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec();
            let route = path.split('?').next().unwrap().to_string();
            api.check_answer(method, &route, status, h.get("content-type").map(|v| v.to_str().unwrap()), &bytes);
            let (_, op) = api.op(method, &route);
            let retry = &op["responses"][status.as_str()]["headers"]["Retry-After"]["schema"]["const"];
            assert_eq!(h.get("retry-after").map(|v| v.to_str().unwrap()), retry.as_str(), "{method} {route} {status}");
            (status, h, String::from_utf8(bytes).unwrap())
        }
    };
    let json_h = || vec![("content-type", "application/json".to_string())];
    let reg = || Some(json!({"client_name": "Doc", "redirect_uris": ["http://127.0.0.1/cb"]}).to_string());
    assert_eq!(go("POST", "/oauth/register".into(), "nonsense", json_h(), reg()).await.0, StatusCode::BAD_REQUEST);
    let (status, _, body) = go("POST", "/oauth/register".into(), "203.0.113.1", json_h(), reg()).await;
    assert_eq!(status, StatusCode::CREATED);
    let client_id = serde_json::from_str::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_string();
    for _ in 1..10 {
        assert_eq!(go("POST", "/oauth/register".into(), "203.0.113.1", json_h(), reg()).await.0, StatusCode::CREATED);
    }
    assert_eq!(go("POST", "/oauth/register".into(), "203.0.113.1", json_h(), reg()).await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(go("POST", "/oauth/register".into(), "203.0.113.3", json_h(), reg()).await.0, StatusCode::CREATED, "another caller");

    let authorize = format!("/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcb&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256");
    assert_eq!(go("GET", authorize.clone(), "nonsense", vec![], None).await.0, StatusCode::BAD_REQUEST);
    for _ in 0..30 {
        assert_eq!(go("GET", authorize.clone(), "203.0.113.1", vec![], None).await.0, StatusCode::OK);
    }
    assert_eq!(go("GET", authorize.clone(), "203.0.113.1", vec![], None).await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(go("GET", authorize.clone(), "203.0.113.3", vec![], None).await.0, StatusCode::OK, "another caller");

    // The form: a code with headers that name no caller (400), 5 wrong codes (the fifth ends the page), then 429;
    // another caller through the same proxy still has its tries.
    let wrong = |xff: &'static str, page: &(String, String, String)| {
        let h = vec![("content-type", "application/x-www-form-urlencoded".to_string()), ("cookie", page.2.clone())];
        go("POST", "/oauth/authorize".into(), xff, h, Some(format!("request={}&csrf={}&action=check&credential=ABCD-EFGH-JKMN", page.0, page.1)))
    };
    let open = |xff: &'static str| {
        let (go, authorize) = (&go, authorize.clone());
        async move {
            let (status, h, page) = go("GET", authorize, xff, vec![], None).await;
            assert_eq!(status, StatusCode::OK);
            let field = |name: &str| {
                let at = page.find(&format!("name=\"{name}\" value=\"")).unwrap() + name.len() + 15;
                page[at..at + page[at..].find('"').unwrap()].to_string()
            };
            (field("request"), field("csrf"), h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string())
        }
    };
    let page = open("203.0.113.2").await;
    assert_eq!(wrong("nonsense", &page).await.0, StatusCode::BAD_REQUEST);
    for i in 1..=5 {
        assert_eq!(wrong("203.0.113.2", &page).await.0, if i == 5 { StatusCode::BAD_REQUEST } else { StatusCode::UNAUTHORIZED });
    }
    assert_eq!(wrong("203.0.113.2", &open("203.0.113.2").await).await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(wrong("203.0.113.3", &open("203.0.113.3").await).await.0, StatusCode::UNAUTHORIZED, "another caller");
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
}
