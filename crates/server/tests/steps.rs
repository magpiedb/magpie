//! Step search (ANU-109, `TraceQuery::steps`) through the server. A wrong step query and a query over a bound get a
//! `400` with the reason of the engine (`redact.rs` knows each shape), never with a value of the request (D262).
//! MCP: `find_traces` lists `steps` in its schema, the tools `find_traces` and `query` pass the steps to the engine,
//! and `stepSpans` (span ids) is never cut when an answer is too long.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Status, Step, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-steps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A store with `spans` at `dir`, served with MCP.
fn serve(dir: &Path, spans: Vec<Span>) -> (Router, Arc<Store>) {
    let store = Arc::new(Store::open(dir, opts()).unwrap());
    for chunk in spans.chunks(20_000) {
        store.write(chunk.to_vec()).unwrap();
    }
    store.commit().unwrap();
    (Server::new(store.clone(), 1 << 20).with_mcp().http(), store)
}

fn span(trace: &str, id: &str, parent: Option<&str>, kind: &str, name: &str, at: i64) -> Span {
    let mut s = Span::new(trace, id, kind, at);
    s.parent_span_id = parent.map(str::to_string);
    s.name = name.to_string();
    s.ended_at = Some(at + 1);
    s
}

async fn post(app: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder().method("POST").uri(path).header("content-type", "application/json");
    // A 2025 client of MCP (the query API does not read these headers).
    let req = req.header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18");
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = resp.status();
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null))
}

/// `POST /v1/traces/find` that must fail: the message.
async fn refused(app: &Router, q: Value) -> String {
    let (status, v) = post(app, "/v1/traces/find", q.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{q}: {v}");
    v["error"].as_str().unwrap().to_owned()
}

/// An MCP tool call of a 2025 client: Ok(answer) or Err(the text of a tool error).
async fn tool(app: &Router, name: &str, args: Value) -> Result<Value, String> {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let (status, v) = post(app, "/mcp", body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    if v["result"]["isError"] == true {
        Err(text.to_owned())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}

/// Each wrong step query gets its reason: not the fixed "refused", and with no name of a step (a value of the
/// request). Over MCP too.
#[tokio::test]
async fn a_wrong_step_query_gets_its_reason_and_no_value_of_the_request() {
    let dir = temp("wrong");
    let spans = vec![span("t1", "r1", None, "agent_run", "run", 1000), span("t1", "c1", Some("r1"), "tool_call", "lookup", 1100)];
    let (app, store) = serve(&dir, spans);
    let cases = [
        (json!(vec![json!({}); 17]), "invalid query: steps: at most 16 steps"),
        (json!([{"none": true, "count": {"min": 1}}]), "invalid query: steps: a step has both `none` and `count`"),
        (json!([{"after": "secret-name-1"}]), "invalid query: steps: a relation names no step above it"),
        (json!([{"as": "secret-name-2", "count": {"min": 1}}, {"after": "secret-name-2"}]), "invalid query: steps: a relation names a step with `count` or `none`"),
        (json!([{"same": ["name"]}]), "invalid query: steps: `same` needs a step to compare with"),
        (json!([{"as": ""}]), "invalid query: steps: a name (`as`) must not be empty"),
        (json!([{"as": "secret-name-3"}, {"as": "secret-name-3"}]), "invalid query: steps: two steps have one name (`as`)"),
    ];
    for (steps, want) in cases {
        let e = refused(&app, json!({"steps": steps})).await;
        assert!(e.starts_with(want) && !e.contains("refused") && !e.contains("secret") && !e.contains("this query has"), "{want}: {e}");
    }
    let e = tool(&app, "find_traces", json!({"steps": [{"after": "secret-name-1"}]})).await.unwrap_err();
    assert!(e.contains("steps: a relation names no step above it") && !e.contains("secret"), "{e}");
    for (q, want) in [
        (json!({"steps": [{"span": {}}], "anyOf": [[{"span": {}}]]}), "invalid query: steps: give `steps` or `anyOf`, not both"),
        (json!({"anyOf": []}), "invalid query: steps: anyOf needs 1 to 8 branches"),
        (json!({"anyOf": [[]]}), "invalid query: steps: a branch of anyOf needs at least one step"),
        (json!({"steps": [{"as": "a", "span": {}}, {"same": ["attributes.secret..path"], "after": "a"}]}), "bad request body: a same field `attributes.<path>` needs a path"),
    ] {
        let e = refused(&app, q).await;
        assert!(e.starts_with(want) && !e.contains("refused") && !e.contains("secret"), "{want}: {e}");
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each bound of step search (`StepLimits::DEFAULT`) gets its reason and the way to narrow the query, on a store that
/// is just over it: 50,001 traces of one span; 1,000 traces of 202 spans; 2 traces of 5,000 spans that a step tries
/// against each other.
#[tokio::test]
async fn the_bounds_of_step_search_say_how_to_narrow_the_query() {
    let dir = temp("bounds");
    let mut spans: Vec<Span> = (0..50_001).map(|i| span(&format!("a{i:05}"), "s", None, "one", "", i)).collect();
    for t in 0..1_000 {
        let tr = format!("b{t:04}");
        spans.push(span(&tr, "r", None, "root2", "r", 100_000 + t));
        spans.extend((0..201).map(|i| span(&tr, &format!("l{i:03}"), Some("r"), "leaf", if i == 0 { "special" } else { "" }, 100_001 + t + i)));
    }
    for t in 0..2 {
        spans.extend((0..5_000).map(|i| span(&format!("c{t}"), &format!("m{i:04}"), None, "many", "", 200_000 + i)));
    }
    let (app, store) = serve(&dir, spans);
    let narrow = "Narrow the query: a time range (filter.from, filter.to), a user or a name in the filter, or a step that fewer spans meet";
    let cases = [
        (json!([{"span": {"kind": "one"}}]), "invalid query: steps: more than 50000 traces meet the other conditions and the span conditions of the steps"),
        (json!([{"span": {"kind": "leaf"}, "count": {"min": 1}}]), "invalid query: steps: the steps meet more than 200000 spans in the traces to check"),
        (json!([{"as": "r", "span": {"kind": "root2"}}, {"span": {"name": "special"}, "childOf": "r"}]), "invalid query: steps: a tree relation (childOf, parentOf, descendantOf, ancestorOf) reads the parent of every span"),
        (json!([{"span": {"kind": "many"}}, {"span": {"kind": "many"}, "same": ["model"]}]), "invalid query: steps: the check of the steps needs more than 20000000 steps of work"),
    ];
    for (steps, want) in cases {
        let e = refused(&app, json!({"steps": steps, "limit": 0})).await;
        assert!(e.starts_with(want) && e.contains(narrow), "{want}: {e}");
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// MCP: the schema of `find_traces` lists `steps` with every field of a step; `find_traces` and `query` (call
/// `findTraces`) give the answer of the query API, with `stepSpans`; and in an answer too long for MCP the previews
/// are cut, never a span id of `stepSpans`.
#[tokio::test]
async fn mcp_takes_steps_and_keeps_the_step_spans_whole() {
    let tools = {
        let dir = temp("schema");
        let (app, store) = serve(&dir, vec![]);
        let (_, v) = post(&app, "/mcp", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})).await;
        drop((app, store));
        std::fs::remove_dir_all(&dir).unwrap();
        v["result"]["tools"].clone()
    };
    let find = tools.as_array().unwrap().iter().find(|t| t["name"] == "find_traces").unwrap();
    let step = &find["inputSchema"]["properties"]["steps"]["items"];
    let mut listed: Vec<&String> = step["properties"].as_object().expect("steps in the schema of find_traces").keys().collect();
    let engine = serde_json::to_value(Step::default()).unwrap();
    let mut fields: Vec<&String> = engine.as_object().unwrap().keys().collect();
    (listed.sort(), fields.sort());
    assert_eq!(listed, fields, "the schema of a step and the fields of magpiedb::Step");
    assert_eq!(step["additionalProperties"], json!(false));

    // 20 traces: a run with 1,000 characters in and out, and a failed tool call whose span id is 1,000 characters.
    let dir = temp("mcp");
    let long_id = |i: usize| format!("{i:02}{}", "x".repeat(998));
    let mut spans = Vec::new();
    for i in 0..20 {
        let tr = format!("m{i:02}");
        let mut r = span(&tr, "r", None, "agent_run", "run", 1000 + i as i64 * 10);
        (r.input, r.output) = ("question ".repeat(112), "answer ".repeat(143));
        let mut c = span(&tr, &long_id(i), Some("r"), "tool_call", "book", 1001 + i as i64 * 10);
        c.status = Status::Error;
        spans.extend([r, c]);
    }
    let (app, store) = serve(&dir, spans);
    let steps = json!([{"span": {"kind": "agent_run"}}, {"span": {"kind": "tool_call", "hasError": true}}]);

    // A short answer: the same as the query API's.
    let q = json!({"steps": steps, "limit": 5, "previewChars": 10});
    let (status, api) = post(&app, "/v1/traces/find", q.clone()).await;
    assert_eq!(status, StatusCode::OK, "{api}");
    assert_eq!(api["traces"][0]["stepSpans"], json!([["r"], [long_id(19)]]));
    // The tools answer as the engine does: the readable fields of the HTTP API (D407) are left out to compare.
    let api = without_readable(api);
    assert_eq!(tool(&app, "find_traces", q.clone()).await.unwrap(), api);
    assert_eq!(tool(&app, "query", json!({"call": "findTraces", "query": q})).await.unwrap(), api);

    // A long answer: the previews are cut (`cut`), every span id of `stepSpans` is whole.
    let q = json!({"steps": steps, "limit": 20, "previewChars": 1000});
    for v in [tool(&app, "find_traces", q.clone()).await.unwrap(), tool(&app, "query", json!({"call": "findTraces", "query": q})).await.unwrap()] {
        assert!(v["cut"].is_string(), "the answer was not cut: {}", v["count"]);
        let got: Vec<&Value> = v["traces"].as_array().unwrap().iter().map(|t| &t["stepSpans"]).collect();
        let want: Vec<Value> = (0..20).rev().map(|i| json!([["r"], [long_id(i)]])).collect();
        assert_eq!(got, want.iter().collect::<Vec<_>>());
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// An answer of the HTTP API without the readable fields that the server adds (ANU-100: `startedAtIso`,
/// `endedAtIso`, `costUsd`, `inputCostUsd`, `outputCostUsd`): the rest is the answer of the engine.
fn without_readable(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(k, _)| !k.ends_with("AtIso") && !k.ends_with("CostUsd") && k != "costUsd").map(|(k, v)| (k, without_readable(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(without_readable).collect()),
        v => v,
    }
}
