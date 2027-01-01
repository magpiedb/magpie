//! MCP on `POST /mcp` (`src/mcp.rs`): the protocol of both eras (the 2025 `initialize`, the 2026-07-28 request with
//! `_meta` and headers), each tool with a known answer from `testdata/query-examples.json` and the same answer as the
//! query API, API keys and tenants, the limits of a request and of an answer, and the real binary with `--no-mcp`.

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Score, Span, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

/// The most characters of a tool answer (`mcp::ANSWER_CHARS`), with the note that says what was cut.
const ANSWER_CHARS: usize = 40_000;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn examples() -> Value {
    serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap()
}

/// A closed store at `dir` with `spans` (and the scores of the shared examples when `scores`).
fn write_store(dir: &Path, spans: Vec<Span>, scores: bool) {
    let store = Store::open(dir, opts()).unwrap();
    store.write(spans).unwrap();
    if scores {
        store.write_scores(serde_json::from_value::<Vec<Score>>(examples()["scores"].clone()).unwrap()).unwrap();
    }
    store.close().unwrap();
}

fn example_spans() -> Vec<Span> {
    serde_json::from_value(examples()["spans"].clone()).unwrap()
}

/// One store with the shared examples, served with MCP.
fn one_store(name: &str) -> (Router, PathBuf, Arc<Store>) {
    let dir = temp(name);
    write_store(&dir.join("store"), example_spans(), true);
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    (Server::new(store.clone(), 16 << 20).with_mcp().http(), dir, store)
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    raw: Vec<u8>,
    body: Value,
}

async fn send(app: &Router, method: &str, headers: &[(&str, String)], body: impl Into<Body>) -> Resp {
    let mut req = Request::builder().method(method).uri("/mcp");
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = app.clone().oneshot(req.body(body.into()).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec();
    let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    Resp { status, headers, raw, body }
}

/// The headers of a 2025 client after `initialize`, with `key` when given.
fn legacy(key: Option<&str>) -> Vec<(&'static str, String)> {
    let mut h = vec![("content-type", "application/json".into()), ("accept", "application/json, text/event-stream".into()), ("mcp-protocol-version", "2025-06-18".into())];
    if let Some(k) = key {
        h.push(("authorization", format!("Bearer {k}")));
    }
    h
}

/// A 2025 request with id 1.
async fn rpc(app: &Router, key: Option<&str>, method: &str, params: Value) -> Resp {
    send(app, "POST", &legacy(key), json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()).await
}

/// `tools/call` of a 2025 client: whether it is a tool error, and the answer (its text when it is an error).
async fn tool(app: &Router, key: Option<&str>, name: &str, args: Value) -> (bool, Value) {
    let r = rpc(app, key, "tools/call", json!({"name": name, "arguments": args})).await;
    assert_eq!(r.status, StatusCode::OK, "{name}: {}", String::from_utf8_lossy(&r.raw));
    let result = &r.body["result"];
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1), "{}", r.body);
    let text = result["content"][0]["text"].as_str().unwrap();
    let error = result["isError"].as_bool().unwrap();
    (error, if error { Value::String(text.into()) } else { serde_json::from_str(text).unwrap() })
}

async fn ok(app: &Router, name: &str, args: Value) -> Value {
    let (error, v) = tool(app, None, name, args).await;
    assert!(!error, "{name}: {v}");
    v
}

async fn tool_error(app: &Router, name: &str, args: Value) -> String {
    let (error, v) = tool(app, None, name, args).await;
    assert!(error, "{name}: not an error: {v}");
    v.as_str().unwrap().to_owned()
}

/// The query API's answer.
async fn api(app: &Router, method: &str, path: &str, body: Option<Value>) -> Value {
    let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
    let resp = app.clone().oneshot(req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{path}");
    // The tools answer as the engine does: the readable fields of the HTTP API are left out to compare.
    without_readable(serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap())
}

fn ids(rows: &Value, keys: &[&str]) -> Vec<String> {
    rows.as_array().unwrap().iter().map(|r| keys.iter().map(|k| r[*k].as_str().unwrap()).collect::<Vec<_>>().join("/")).collect()
}

#[tokio::test]
async fn the_2025_handshake_and_every_tool_on_the_shared_examples() {
    let (app, dir, store) = one_store("tools");
    let app = &app;

    // initialize: the version asked for when it is served, else the newest version with a handshake. No session.
    let init = |v: &str| json!({"protocolVersion": v, "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}});
    let r = send(app, "POST", &legacy(None)[..2], json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": init("2025-06-18")}).to_string()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["content-type"], "application/json");
    let res = &r.body["result"];
    assert_eq!((&res["protocolVersion"], &res["serverInfo"]["name"], &res["capabilities"]), (&json!("2025-06-18"), &json!("magpie-server"), &json!({"tools": {"listChanged": false}, "prompts": {"listChanged": false}})));
    assert!(res["instructions"].as_str().unwrap().contains("find_traces"));
    assert!(r.headers.get("mcp-session-id").is_none());
    for (asked, given) in [("2025-11-25", "2025-11-25"), ("2025-03-26", "2025-03-26"), ("2024-11-05", "2025-11-25"), ("2026-07-28", "2025-11-25")] {
        let r = rpc(app, None, "initialize", init(asked)).await;
        assert_eq!(r.body["result"]["protocolVersion"], given, "{asked}");
    }
    // A notification: 202 and no body.
    let r = send(app, "POST", &legacy(None), json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()).await;
    assert_eq!((r.status, r.raw.len()), (StatusCode::ACCEPTED, 0));
    assert_eq!(rpc(app, None, "ping", json!({})).await.body["result"], json!({}));

    // tools/list
    let r = rpc(app, None, "tools/list", json!({})).await;
    let tools = r.body["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["find_traces", "search_spans", "get_trace", "get_span", "diff_traces", "why_traces", "check_contract", "verify_contract", "find_sessions", "aggregate", "query"]);
    for t in tools {
        assert_eq!((&t["inputSchema"]["type"], &t["annotations"]["readOnlyHint"]), (&json!("object"), &json!(true)), "{}", t["name"]);
        let d = t["description"].as_str().unwrap();
        // `query` teaches every call and both filters: longer, still a small part of a context.
        let max = if t["name"] == "query" { 3000 } else { 1200 };
        assert!(d.len() > 100 && d.len() < max, "{}: {} characters", t["name"], d.len());
    }

    // search_spans: the example "search: words, newest first", with previews; the query API gives the same.
    let args = json!({"filter": {"text": {"words": "refund"}}, "limit": 3});
    let v = ok(app, "search_spans", args).await;
    assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t3/tl3", "t3/r3", "t2/m2"]);
    assert_eq!((&v["spans"][2]["startedAt"], &v["spans"][2]["inputPreview"]), (&json!(2100), &json!("policy refund")));
    assert_eq!(v, api(app, "POST", "/v1/search", Some(json!({"filter": {"text": {"words": "refund"}}, "limit": 3, "previewChars": 200}))).await);
    // The default limit (20) and a phrase.
    let v = ok(app, "search_spans", json!({"filter": {"text": {"phrase": "refund policy"}}})).await;
    assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t1/m1", "t1/r1"]);

    // One field: "refund policy" is in the input of m1 only, and in the output of both.
    let v = ok(app, "search_spans", json!({"filter": {"inputText": {"phrase": "refund policy"}}})).await;
    assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t1/m1"]);
    let v = ok(app, "search_spans", json!({"filter": {"outputText": {"phrase": "refund policy"}}})).await;
    assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t1/m1", "t1/r1"]);

    // find_traces: the newest traces with no condition; the failed ones; with their totals.
    let v = ok(app, "find_traces", json!({})).await;
    assert_eq!((&v["count"], ids(&v["traces"], &["traceId"])), (&json!(3), vec!["t3".to_string(), "t2".into(), "t1".into()]));
    assert_eq!(v, api(app, "POST", "/v1/traces/find", Some(json!({"limit": 20, "previewChars": 200}))).await);
    let v = ok(app, "find_traces", json!({"filter": {"hasError": true}, "anySpan": [{"kind": "tool_call"}]})).await;
    let t1 = &v["traces"][0];
    assert_eq!((&v["count"], &t1["traceId"], &t1["errorCount"], &t1["inputTokens"], &t1["costNanos"]), (&json!(1), &json!("t1"), &json!(1), &json!(100), &json!(1_500_000)));
    assert_eq!(t1["inputPreview"], "please refund my order");

    // get_trace: the spans in start order with their texts and status, and the trace's scores (one on the trace, one
    // on its span m1). Its light fields are those of the span list of the query API.
    let v = ok(app, "get_trace", json!({"traceId": "t1"})).await;
    assert_eq!((&v["count"], ids(&v["spans"], &["spanId"]), &v["nextCursor"]), (&json!(3), vec!["r1".to_string(), "m1".into(), "tl1".into()], &Value::Null));
    let tl1 = &v["spans"][2];
    assert_eq!((&tl1["status"], &tl1["error"], &tl1["hasError"], &tl1["input"]), (&json!("error"), &json!("timeout"), &json!(true), &json!("lookup order")));
    assert_eq!((&v["spans"][1]["model"], &v["spans"][1]["parentSpanId"]), (&json!("gpt-x"), &json!("r1")));
    let mut scores: Vec<&str> = v["scores"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    scores.sort();
    assert_eq!((&v["scoreCount"], scores), (&json!(2), vec!["hallucination", "quality"]));
    let light = api(app, "GET", "/v1/traces/t1/spans?limit=25", None).await;
    for (row, l) in v["spans"].as_array().unwrap().iter().zip(light["spans"].as_array().unwrap()) {
        for (k, want) in l.as_object().unwrap() {
            assert_eq!(&row[k], want, "{k}");
        }
    }
    // Pages, and texts cut to textChars.
    let p1 = ok(app, "get_trace", json!({"traceId": "t1", "limit": 2, "textChars": 6})).await;
    assert_eq!((ids(&p1["spans"], &["spanId"]), &p1["spans"][0]["input"]), (vec!["r1".to_string(), "m1".into()], &json!("please…[cut: 16 more characters]")));
    let p2 = ok(app, "get_trace", json!({"traceId": "t1", "cursor": p1["nextCursor"]})).await;
    assert_eq!((ids(&p2["spans"], &["spanId"]), &p2["nextCursor"], p2.get("scores")), (vec!["tl1".to_string()], &Value::Null, None));

    // get_span: every field, as the query API gives it, and the lengths of its texts.
    let mut v = ok(app, "get_span", json!({"traceId": "t1", "spanId": "tl1"})).await;
    assert_eq!(v["attributes"], json!({"user": {"plan": "pro"}, "retries": 2}));
    let lengths = v.as_object_mut().unwrap().remove("textLengths").unwrap();
    assert_eq!(v, api(app, "GET", "/v1/traces/t1/spans/tl1", None).await);
    let output = v["output"].as_str().unwrap().chars().count();
    assert_eq!(lengths, json!({"input": 12, "output": output, "error": 7}));
    // A window of a text: 5 characters from character 7 of "please refund my order".
    let v = ok(app, "get_span", json!({"traceId": "t1", "spanId": "r1", "textChars": 5, "textOffset": 7})).await;
    assert_eq!((&v["input"], &v["textLengths"]["input"]), (&json!("refun…[cut: 10 more characters]"), &json!(22)));

    // diff_traces (ANU-110): t1 (a refund run whose lookup failed) against t2 (a short run). The first difference is
    // the top pair; the rows that differ come with their steps; the numbers are those of the query API.
    let v = ok(app, "diff_traces", json!({"a": "t1", "b": "t2"})).await;
    let f = &v["firstDifference"];
    assert_eq!((&f["row"], &f["change"], &f["at"], &f["differs"]), (&json!(0), &json!("changed"), &json!("start"), &json!(["name", "input", "output", "duration"])), "{v}");
    assert_eq!((&f["stepA"]["spanId"], &f["stepB"]["spanId"]), (&json!("r1"), &json!("r2")));
    assert_eq!(v["counts"], json!({"same": 0, "changed": 2, "onlyA": 1, "onlyB": 0}));
    let rows = v["differences"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| (r["row"].as_u64().unwrap(), r["change"].as_str().unwrap())).collect::<Vec<_>>(), [(0, "changed"), (1, "changed"), (2, "onlyA")]);
    assert_eq!((&rows[2]["stepA"]["spanId"], &rows[2]["stepA"]["errorPreview"], &rows[2]["stepB"]), (&json!("tl1"), &json!("timeout"), &Value::Null));
    assert!(v["a"].get("steps").is_none() && v["a"]["errors"] == 1 && v["b"]["stepCount"] == 2, "{v}");
    let full = api(app, "POST", "/v1/traces/diff", Some(json!({"a": "t1", "b": "t2", "maxSteps": 200, "previewChars": 100}))).await;
    let mut first = f.clone();
    first.as_object_mut().unwrap().retain(|k, _| k != "stepA" && k != "stepB");
    assert_eq!((&first, &v["counts"], &v["thresholds"]), (&full["firstDifference"], &full["counts"], &full["thresholds"]));
    assert_eq!(rows[1]["stepB"], full["b"]["steps"][1]);

    // find_sessions: the example "findSessions: every session".
    let v = ok(app, "find_sessions", json!({})).await;
    assert_eq!((&v["count"], &v["sessions"][0]["sessionId"], &v["sessions"][0]["traceCount"], &v["sessions"][0]["firstInput"]), (&json!(1), &json!("s1"), &json!(1), &json!("please refund my order")));
    assert_eq!(v, api(app, "POST", "/v1/sessions/find", Some(json!({"limit": 20}))).await);

    // aggregate: the example "aggregate: by field", and tokens and cost per model.
    let v = ok(app, "aggregate", json!({"groupBy": {"field": "model"}, "metrics": ["totalTokens"]})).await;
    assert_eq!(v["rows"], json!([{"key": null, "count": 5, "sums": [0]}, {"key": "gpt-x", "count": 1, "sums": [150]}, {"key": "gpt-y", "count": 1, "sums": [15]}]));
    let args = json!({"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens", "costNanos"]});
    let v = ok(app, "aggregate", args.clone()).await;
    assert_eq!(v["rows"][1], json!({"key": "gpt-x", "count": 1, "sums": [100, 50, 1_500_000]}));
    let mut with_limit = args;
    with_limit["limit"] = 50.into();
    assert_eq!(v, api(app, "POST", "/v1/aggregate", Some(with_limit)).await);

    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_bad_call_is_a_tool_error_that_does_not_quote_it() {
    let (app, dir, store) = one_store("errors");
    let app = &app;
    assert_eq!(tool_error(app, "search_spans", json!({"limit": 101})).await, "limit must be at most 100");
    assert_eq!(tool_error(app, "get_span", json!({"traceId": "t1", "spanId": "s1", "textChars": 40_001})).await, "textChars must be at most 40000");
    let e = tool_error(app, "search_spans", json!({"filter": {"qzxSecretField": "qzxSecretValue"}})).await;
    assert!(e.starts_with("bad arguments: an unknown field") && !e.contains("qzx"), "{e}");
    let e = tool_error(app, "find_traces", json!({"filter": {"userId": 987_654_321}})).await;
    assert!(e.contains("a value of the wrong type") && !e.contains("987654321"), "{e}");
    let e = tool_error(app, "search_spans", json!({"filter": {"text": {"words": "!!! ???"}}})).await;
    assert!(e.starts_with("invalid query:") && !e.contains("!!!"), "{e}");
    assert_eq!(tool_error(app, "get_trace", json!({"traceId": "nope"})).await, "no spans with this trace id");
    assert_eq!(tool_error(app, "get_span", json!({"traceId": "t1", "spanId": "nope"})).await, "no span with this trace id and span id");
    assert_eq!(tool_error(app, "diff_traces", json!({"a": "t1", "b": "nope"})).await, "invalid query: diff: trace b not found: no span has its trace id");
    assert_eq!(tool_error(app, "diff_traces", json!({"a": "t1", "b": "t2", "previewChars": 1001})).await, "previewChars must be at most 1000");
    assert_eq!(tool_error(app, "diff_traces", json!({"a": "t1", "b": "t2", "maxSteps": 0})).await, "invalid query: diff: maxSteps must be from 1 to 2000");
    let e = tool_error(app, "diff_traces", json!({"a": "t1"})).await;
    assert!(e.starts_with("bad arguments: missing field `b`"), "{e}");
    // A filter deeper than the engine takes (32 levels): its error, not a crash.
    let mut deep = json!({"kind": "x"});
    for _ in 0..40 {
        deep = json!({"not": deep});
    }
    assert!(tool_error(app, "search_spans", json!({"filter": deep})).await.contains("nested deeper than 32 levels"));

    // Protocol errors: an unknown tool (not named back), arguments that are not an object, an unknown method.
    let r = rpc(app, None, "tools/call", json!({"name": "qzx_tool", "arguments": {}})).await;
    assert_eq!((r.status, &r.body["id"], &r.body["error"]["code"]), (StatusCode::OK, &json!(1), &json!(-32602)));
    assert!(!r.body.to_string().contains("qzx_tool"), "{}", r.body);
    let r = rpc(app, None, "tools/call", json!({"name": "search_spans", "arguments": [1]})).await;
    assert_eq!(r.body["error"]["code"], -32602);
    let r = rpc(app, None, "resources/list", json!({})).await;
    assert_eq!((r.status, &r.body["error"]["code"]), (StatusCode::OK, &json!(-32601)));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The version of a 2026-07-28 request, its client and capabilities.
fn meta() -> Value {
    json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"}, "io.modelcontextprotocol/clientCapabilities": {}})
}

/// The headers of a 2026-07-28 request.
fn modern(method: &str, name: Option<&str>) -> Vec<(&'static str, String)> {
    let mut h = vec![("content-type", "application/json".to_string()), ("accept", "application/json, text/event-stream".into()), ("mcp-protocol-version", "2026-07-28".into()), ("mcp-method", method.into())];
    if let Some(n) = name {
        h.push(("mcp-name", n.into()));
    }
    h
}

#[tokio::test]
async fn the_2026_protocol_needs_its_metadata_and_headers() {
    let (app, dir, store) = one_store("modern");
    let app = &app;
    let body = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": "a1", "method": method, "params": params}).to_string();

    // server/discover, with no handshake before it.
    let r = send(app, "POST", &modern("server/discover", None), body("server/discover", json!({"_meta": meta()}))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let res = &r.body["result"];
    assert_eq!((&r.body["id"], &res["resultType"], &res["supportedVersions"]), (&json!("a1"), &json!("complete"), &json!(["2026-07-28"])));
    assert_eq!((&res["capabilities"]["tools"], &res["_meta"]["io.modelcontextprotocol/serverInfo"]["name"]), (&json!({"listChanged": false}), &json!("magpie-server")));
    assert_eq!(res["capabilities"]["prompts"], json!({"listChanged": false}));
    let r = send(app, "POST", &modern("tools/list", None), body("tools/list", json!({"_meta": meta()}))).await;
    assert_eq!((&r.body["result"]["resultType"], r.body["result"]["tools"].as_array().unwrap().len()), (&json!("complete"), 11));
    // Both are CacheableResult (schema 2026-07-28): ttlMs and cacheScope are required. Private: the answer is for the
    // key that asked.
    for result in [res, &r.body["result"]] {
        assert_eq!((&result["ttlMs"], &result["cacheScope"]), (&json!(3_600_000), &json!("private")), "{result}");
    }

    // tools/call, with Mcp-Name plain and in base64 ("search_spans").
    let call = body("tools/call", json!({"_meta": meta(), "name": "search_spans", "arguments": {"filter": {"text": {"phrase": "refund policy"}}}}));
    for name in ["search_spans", "=?base64?c2VhcmNoX3NwYW5z?="] {
        let r = send(app, "POST", &modern("tools/call", Some(name)), call.clone()).await;
        assert_eq!((r.status, &r.body["result"]["resultType"], &r.body["result"]["isError"]), (StatusCode::OK, &json!("complete"), &json!(false)), "{}", r.body);
        let v: Value = serde_json::from_str(r.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t1/m1", "t1/r1"]);
    }

    // A header that is missing or does not match the body: 400, -32020, with the request's id.
    let without = |h: &str| modern("tools/call", Some("search_spans")).into_iter().filter(|(k, _)| *k != h).collect::<Vec<_>>();
    for h in [without("mcp-protocol-version"), without("mcp-method"), without("mcp-name"), modern("tools/call", Some("get_span")), modern("tools/list", Some("search_spans"))] {
        let r = send(app, "POST", &h, call.clone()).await;
        assert_eq!((r.status, &r.body["error"]["code"], &r.body["id"]), (StatusCode::BAD_REQUEST, &json!(-32020), &json!("a1")), "{h:?}");
    }
    // A _meta without its required fields: 400, -32602.
    let mut no_caps = meta();
    no_caps.as_object_mut().unwrap().remove("io.modelcontextprotocol/clientCapabilities");
    let r = send(app, "POST", &modern("tools/list", None), body("tools/list", json!({"_meta": no_caps}))).await;
    assert_eq!((r.status, &r.body["error"]["code"]), (StatusCode::BAD_REQUEST, &json!(-32602)));
    // A version that is not served: 400, -32022, with the versions that are.
    let mut old = meta();
    old["io.modelcontextprotocol/protocolVersion"] = "2099-01-01".into();
    let mut h = modern("tools/list", None);
    h[2].1 = "2099-01-01".into();
    let r = send(app, "POST", &h, body("tools/list", json!({"_meta": old}))).await;
    assert_eq!((r.status, &r.body["error"]["code"], &r.body["error"]["data"]["requested"]), (StatusCode::BAD_REQUEST, &json!(-32022), &json!("2099-01-01")));
    assert_eq!(r.body["error"]["data"]["supported"], json!(["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"]));
    // A method this server does not have: 404, -32601.
    let r = send(app, "POST", &modern("resources/list", None), body("resources/list", json!({"_meta": meta()}))).await;
    assert_eq!((r.status, &r.body["error"]["code"]), (StatusCode::NOT_FOUND, &json!(-32601)));
    // No GET stream and no session to delete. No CORS: the preflight of a page (the Inspector's web UI) is refused.
    for method in ["GET", "DELETE"] {
        assert_eq!(send(app, method, &[], Body::empty()).await.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    let preflight = [("origin", "http://localhost:6274".to_string()), ("sec-fetch-site", "same-site".into()), ("access-control-request-method", "POST".into())];
    let r = send(app, "OPTIONS", &preflight, Body::empty()).await;
    assert_eq!((r.status, r.headers.get("access-control-allow-origin")), (StatusCode::METHOD_NOT_ALLOWED, None));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn keys_and_tenants_hold_for_mcp() {
    let dir = temp("keys");
    // Two tenants: acme has the shared examples, globex one trace of its own.
    write_store(&dir.join("tenants/acme"), example_spans(), true);
    let globex = json!([{"traceId": "g1", "spanId": "g1r", "kind": "agent_run", "startedAt": 1000, "input": "globex quarterly plan"}]);
    write_store(&dir.join("tenants/globex"), serde_json::from_value(globex).unwrap(), false);
    let mut file = String::new();
    let mut key = |tenant: &str, rights: &str| {
        let (k, line) = new_key(tenant, rights).unwrap();
        file += &line;
        file.push('\n');
        k
    };
    let (acme, acme_write, globex) = (key("acme", "read"), key("acme", "write"), key("globex", "read"));
    std::fs::write(dir.join("keys.jsonl"), &file).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), false).unwrap());
    let tenants = Arc::new(Tenants::new(dir.join("tenants"), opts(), 10).unwrap());
    let app = &Server::with_tenants(tenants.clone(), 16 << 20).with_keys(keys).with_mcp().http();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();

    // No key, an unknown key: 401 with WWW-Authenticate. A key with only the write right: 403. Nothing ran.
    let unknown = new_key("acme", "read").unwrap().0;
    for (k, want) in [(None, StatusCode::UNAUTHORIZED), (Some(unknown.as_str()), StatusCode::UNAUTHORIZED), (Some(acme_write.as_str()), StatusCode::FORBIDDEN)] {
        let r = send(app, "POST", &legacy(k), list.clone()).await;
        assert_eq!(r.status, want, "{}", r.body);
        assert!(r.body["result"].is_null());
        if want == StatusCode::UNAUTHORIZED {
            assert_eq!(r.headers["www-authenticate"], "Bearer");
        }
    }
    // A read key reads its own tenant only.
    let words = |w: &str| json!({"filter": {"text": {"words": w}}});
    let count = |r: (bool, Value)| {
        assert!(!r.0, "{}", r.1);
        r.1["spans"].as_array().unwrap().len()
    };
    assert_eq!(count(tool(app, Some(&acme), "search_spans", words("refund")).await), 5);
    assert_eq!(count(tool(app, Some(&acme), "search_spans", words("globex")).await), 0);
    assert_eq!(count(tool(app, Some(&globex), "search_spans", words("globex")).await), 1);
    assert_eq!(count(tool(app, Some(&globex), "search_spans", words("refund")).await), 0);
    let (error, v) = tool(app, Some(&globex), "get_trace", json!({"traceId": "t1"})).await;
    assert_eq!((error, v), (true, json!("no spans with this trace id")));
    let (_, v) = tool(app, Some(&globex), "find_traces", json!({})).await;
    assert_eq!(ids(&v["traces"], &["traceId"]), ["g1"]);
    // A header that names another tenant than the key's: 403.
    let mut h = legacy(Some(&acme));
    h.push(("x-magpie-tenant", "globex".into()));
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "find_traces", "arguments": {}}}).to_string();
    let r = send(app, "POST", &h, call.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(tenants.close_all());

    // Tenants with no keys (`--auth trusted-header`): the header names the tenant, and is required.
    let app = &Server::with_tenants(tenants.clone(), 16 << 20).with_mcp().http();
    let (error, v) = tool(app, None, "find_traces", json!({})).await;
    assert!(error && v.as_str().unwrap().contains("x-magpie-tenant is required"), "{v}");
    let mut h = legacy(None);
    h.push(("x-magpie-tenant", "globex".into()));
    let r = send(app, "POST", &h, call).await;
    let v: Value = serde_json::from_str(r.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ids(&v["traces"], &["traceId"]), ["g1"]);
    assert!(tenants.close_all());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn requests_and_answers_have_limits() {
    let dir = temp("limits");
    // 100 spans with 3,000 characters of input each, and one span with 100,000.
    let mut spans: Vec<Value> = (0..100).map(|i| json!({"traceId": format!("t{i:03}"), "spanId": "s", "kind": "agent_run", "startedAt": 1000 + i, "input": "alpha beta gamma delta ".repeat(130)})).collect();
    spans.push(json!({"traceId": "big", "spanId": "s", "kind": "model_generation", "startedAt": 5000, "input": "omega ".repeat(16_667), "output": "done"}));
    write_store(&dir.join("store"), serde_json::from_value(Value::Array(spans)).unwrap(), false);
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let app = &Server::new(store.clone(), 16 << 20).with_list_cap(50).with_mcp().http();

    // An answer is at most about 40,000 characters: every row comes, their ids whole, the long texts cut.
    let r = rpc(app, None, "tools/call", json!({"name": "search_spans", "arguments": {"filter": {"text": {"words": "alpha"}}, "limit": 100, "previewChars": 1000}})).await;
    let text = r.body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.chars().count() <= ANSWER_CHARS, "{} characters", text.chars().count());
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["spans"].as_array().unwrap().len(), 100);
    assert_eq!(v["spans"][0]["traceId"], "t099");
    assert!(v["spans"][0]["inputPreview"].as_str().unwrap().ends_with(" more characters]"));
    assert!(v["cut"].as_str().unwrap().contains("40000 characters"), "{}", v["cut"]);
    // One long span: a window of it, and its full length to read on.
    let v = ok(app, "get_span", json!({"traceId": "big", "spanId": "s"})).await;
    assert_eq!((v["input"].as_str().unwrap().chars().count() <= 10_000 + 40, &v["textLengths"]["input"], &v["output"]), (true, &json!(100_002), &json!("done")));
    let v = ok(app, "get_span", json!({"traceId": "big", "spanId": "s", "textOffset": 100_000})).await;
    assert_eq!(v["input"], "a ");

    // A body over 1 MiB: 413, though the server takes 16 MiB elsewhere. Just under: answered.
    let call = |phrase: String| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "search_spans", "arguments": {"filter": {"text": {"phrase": phrase}}}}}).to_string();
    let r = send(app, "POST", &legacy(None), call("x ".repeat(530_000))).await;
    assert_eq!((r.status, &r.body["error"]["code"]), (StatusCode::PAYLOAD_TOO_LARGE, &json!(-32600)), "{}", r.body);
    let r = send(app, "POST", &legacy(None), call("x ".repeat(500_000))).await;
    assert_eq!(r.status, StatusCode::OK);
    // A list over --max-list-items: 413 before it is read.
    let r = send(app, "POST", &legacy(None), call(String::new()).replace("\"filter\"", &format!("\"x\": {:?}, \"filter\"", vec![0; 51]))).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.body);

    // Not one JSON-RPC message: a batch, a text that is not JSON, an id that is null, another jsonrpc. 400.
    let bad = [
        json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}]).to_string(),
        "{\"jsonrpc\": ".to_string(),
        json!({"jsonrpc": "2.0", "id": null, "method": "ping"}).to_string(),
        json!({"jsonrpc": "1.0", "id": 1, "method": "ping"}).to_string(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "qzx": "secret"}).to_string(),
    ];
    for b in bad {
        let r = send(app, "POST", &legacy(None), b.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{b}: {}", r.body);
        assert!(r.body["error"]["code"].is_i64() && !r.body.to_string().contains("secret"), "{b}: {}", r.body);
    }
    // Text deeper than the JSON reader goes (128 levels): its error, not a crash.
    let deep = format!("{{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"ping\", \"params\": {{\"a\": {}{}}}}}", "[".repeat(200), "]".repeat(200));
    assert_eq!(send(app, "POST", &legacy(None), deep).await.status, StatusCode::BAD_REQUEST);
    // Another content type: 415. A page of another site (spec: a bad Origin is 403): refused before it runs.
    let mut h = legacy(None);
    h[0].1 = "text/plain".into();
    assert_eq!(send(app, "POST", &h, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string()).await.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    for (k, v) in [("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")] {
        let mut h = legacy(None);
        h.push((k, v.into()));
        let r = send(app, "POST", &h, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{k}");
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// About `chars` characters of chat messages written as JSON: quotes and new lines, so the text of an answer is about a
/// quarter longer than the characters (each `"` and new line is written as two).
fn json_text(chars: usize) -> String {
    "{\"role\": \"user\", \"content\": \"alpha \\\"beta\\\" gamma\"}\n".repeat(chars / 40 + 1).chars().take(chars).collect()
}

/// The text of a tool's answer (not a tool error).
async fn answer_text(app: &Router, name: &str, args: Value) -> (String, Value) {
    let r = rpc(app, None, "tools/call", json!({"name": name, "arguments": args})).await;
    assert_eq!(r.body["result"]["isError"], json!(false), "{name}: {}", r.body);
    let text = r.body["result"]["content"][0]["text"].as_str().unwrap().to_owned();
    let v = serde_json::from_str(&text).unwrap();
    (text, v)
}

#[tokio::test]
async fn texts_with_quotes_and_new_lines_fit_at_the_largest_limits() {
    let dir = temp("escaped");
    let t = json_text(1000);
    let ratio = serde_json::to_string(&t).unwrap().chars().count() as f64 / t.chars().count() as f64;
    assert!(ratio > 1.2, "{ratio}");
    // 100 traces of one span (3,000 characters in and out), a trace of 30 spans (6,000), a span of 50,000.
    let mut spans: Vec<Value> = (0..100).map(|i| json!({"traceId": format!("j{i:03}"), "spanId": "s", "kind": "agent_run", "startedAt": 2000 + i, "input": json_text(3000), "output": json_text(3000)})).collect();
    spans.extend((0..30).map(|i| json!({"traceId": "long", "spanId": format!("s{i:02}"), "kind": "model_generation", "startedAt": 1000 + i, "input": json_text(6000), "output": json_text(6000)})));
    spans.push(json!({"traceId": "huge", "spanId": "s", "kind": "model_generation", "startedAt": 500, "input": json_text(50_000), "output": json_text(50_000)}));
    write_store(&dir.join("store"), serde_json::from_value(Value::Array(spans)).unwrap(), false);
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let app = &Server::new(store.clone(), 16 << 20).with_mcp().http();

    // Each answer is at most 40,000 characters and not much less (the texts are not cut more than they must be), with
    // every row and its ids whole. The note on what was cut names the setting that makes the answer shorter.
    let size = |what: &str, text: &str| {
        let n = text.chars().count();
        assert!((36_000..=ANSWER_CHARS).contains(&n), "{what}: {n} characters");
    };
    let (text, v) = answer_text(app, "get_trace", json!({"traceId": "long", "limit": 25, "textChars": 5000})).await;
    size("get_trace", &text);
    assert_eq!(ids(&v["spans"], &["spanId"]), (0..25).map(|i| format!("s{i:02}")).collect::<Vec<_>>());
    assert!(v["cut"].as_str().unwrap().contains("fewer characters (textChars)"), "{}", v["cut"]);
    for (limit, rows) in [(100, 100), (50, 50)] {
        let (text, v) = answer_text(app, "search_spans", json!({"filter": {"text": {"words": "alpha"}}, "limit": limit, "previewChars": 1000})).await;
        size("search_spans", &text);
        assert_eq!(ids(&v["spans"], &["traceId"]), (0..100).rev().take(rows).map(|i| format!("j{i:03}")).collect::<Vec<_>>());
        assert!(v["cut"].as_str().unwrap().contains("fewer characters (previewChars)"), "{}", v["cut"]);
    }
    let (text, v) = answer_text(app, "find_traces", json!({"limit": 50, "previewChars": 1000})).await;
    size("find_traces", &text);
    assert_eq!(ids(&v["traces"], &["traceId"]), (50..100).rev().map(|i| format!("j{i:03}")).collect::<Vec<_>>());
    let (text, v) = answer_text(app, "get_span", json!({"traceId": "huge", "spanId": "s", "textChars": 40_000})).await;
    size("get_span", &text);
    assert_eq!((&v["traceId"], &v["spanId"], &v["textLengths"]["input"]), (&json!("huge"), &json!("s"), &json!(50_000)));
    assert!(v["cut"].as_str().unwrap().contains("textOffset"), "{}", v["cut"]);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// One HTTP/1.1 POST to `/mcp` of the real server: the status and the body.
fn post_mcp(port: u16, body: &str) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(s, "POST /mcp HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\naccept: application/json, text/event-stream\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let code = raw.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (code, raw.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_owned()))
}

#[test]
fn the_binary_serves_mcp_and_no_mcp_turns_it_off() {
    let dir = temp("binary");
    write_store(&dir.join("store"), example_spans(), true);
    for no_mcp in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
        cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--no-ui"]);
        if no_mcp {
            cmd.arg("--no-mcp");
        }
        let mut srv = common::start(cmd);
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
        let (code, body) = post_mcp(srv.http, &init.to_string());
        if no_mcp {
            assert_eq!(code, 404, "{body}");
        } else {
            assert_eq!(code, 200, "{body}");
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["protocolVersion"], "2025-11-25");
            let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "search_spans", "arguments": {"filter": {"text": {"words": "refund"}}, "limit": 3}}});
            let (code, body) = post_mcp(srv.http, &call.to_string());
            assert_eq!(code, 200, "{body}");
            let r: Value = serde_json::from_str(&body).unwrap();
            let v: Value = serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(ids(&v["spans"], &["traceId", "spanId"]), ["t3/tl3", "t3/r3", "t2/m2"]);
        }
        srv.child.kill().unwrap();
        srv.child.wait().unwrap();
    }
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
