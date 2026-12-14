//! Run diff (ANU-110) through the server: two runs sent as OTLP/JSON through the real router (the GenAI mapping
//! makes the spans), then `POST /v1/traces/diff`. A trace with no span is a 404 that says which; a wrong body is a
//! 400 with the reason and no value of the request (D262); the route takes a read key and refuses a write key; the
//! MCP tool `diff_traces` keeps its answer under the size of a tool answer with many differences.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-diff-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

async fn post(app: &Router, path: &str, headers: &[(&str, &str)], body: &str) -> (StatusCode, Value) {
    let mut req = Request::builder().method("POST").uri(path).header("content-type", "application/json").header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = resp.status();
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null))
}

fn attr(k: &str, v: &str) -> Value {
    json!({"key": k, "value": {"stringValue": v}})
}

fn int(k: &str, v: i64) -> Value {
    json!({"key": k, "value": {"intValue": v.to_string()}})
}

/// One support run as OTLP/JSON: the agent, a model call, the tool `lookup_order` (failing in the bad run, which then
/// answers with an apology), and the answer. Made-up text only.
fn run(trace: &str, ok: bool) -> Value {
    let ns = |ms: i64| (1_796_895_000_000i64 + ms).to_string() + "000000";
    let id = |n: u8| format!("{n:02x}{}", &trace[..14]);
    let span = |n: u8, parent: Option<u8>, name: &str, start: i64, end: i64, attrs: Vec<Value>, status: Value| {
        let mut s = json!({"traceId": trace, "spanId": id(n), "name": name, "kind": 1, "startTimeUnixNano": ns(start), "endTimeUnixNano": ns(end), "attributes": attrs, "status": status});
        if let Some(p) = parent {
            s["parentSpanId"] = json!(id(p));
        }
        s
    };
    let fine = json!({"code": 1});
    let tool_status = if ok { fine.clone() } else { json!({"code": 2, "message": "lookup timed out"}) };
    let mut tool_attrs = vec![attr("gen_ai.operation.name", "execute_tool"), attr("gen_ai.tool.name", "lookup_order"), attr("gen_ai.tool.call.arguments", r#"{"order_id":"A-17"}"#)];
    if ok {
        tool_attrs.push(attr("gen_ai.tool.call.result", "shipped on monday"));
    }
    let answer = if ok { "your order shipped on monday" } else { "sorry, I could not look it up" };
    json!({"resourceSpans": [{"resource": {"attributes": [attr("service.name", "support")]}, "scopeSpans": [{"spans": [
        span(1, None, "invoke_agent support", 0, 4000, vec![attr("gen_ai.operation.name", "invoke_agent"), attr("gen_ai.agent.name", "support")], fine.clone()),
        span(2, Some(1), "chat gpt-4o", 100, 600, vec![attr("gen_ai.operation.name", "chat"), attr("gen_ai.request.model", "gpt-4o"), int("gen_ai.usage.input_tokens", 200), int("gen_ai.usage.output_tokens", 20)], fine.clone()),
        span(3, Some(1), "execute_tool lookup_order", 700, 900, tool_attrs, tool_status),
        span(4, Some(1), "chat gpt-4o", 1000, 1500, vec![attr("gen_ai.operation.name", "chat"), attr("gen_ai.request.model", "gpt-4o"), attr("gen_ai.output.messages", answer), int("gen_ai.usage.input_tokens", 260), int("gen_ai.usage.output_tokens", 30)], fine),
    ]}]}]})
}

const GOOD: &str = "aaaaaaaaaaaaaaaa1111111111111111";
const BAD: &str = "bbbbbbbbbbbbbbbb2222222222222222";

fn serve(dir: &Path) -> (Router, Arc<Store>) {
    let store = Arc::new(Store::open(dir, opts()).unwrap());
    (Server::new(store.clone(), 1 << 20).with_mcp().http(), store)
}

#[tokio::test]
async fn two_runs_sent_over_otlp_are_lined_up_and_the_failed_tool_is_the_first_difference() {
    let dir = temp("otlp");
    let (app, store) = serve(&dir);
    for t in [run(GOOD, true), run(BAD, false)] {
        let (s, v) = post(&app, "/v1/traces", &[], &t.to_string()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    store.commit().unwrap();
    let (s, d) = post(&app, "/v1/traces/diff", &[], &json!({"a": GOOD, "b": BAD}).to_string()).await;
    assert_eq!(s, StatusCode::OK, "{d}");
    let f = &d["firstDifference"];
    assert_eq!((&f["row"], &f["change"], &f["at"]), (&json!(2), &json!("changed"), &json!("end")), "{d:#}");
    assert!(f["differs"].as_array().unwrap().contains(&json!("error")), "{d:#}");
    let (i, j) = (f["a"].as_u64().unwrap() as usize, f["b"].as_u64().unwrap() as usize);
    assert_eq!((&d["a"]["steps"][i]["tool"], &d["b"]["steps"][j]["tool"], &d["b"]["steps"][j]["hasError"]), (&json!("lookup_order"), &json!("lookup_order"), &json!(true)));
    assert_eq!(d["b"]["steps"][j]["errorPreview"], "lookup timed out");
    assert!(f["summary"].as_str().unwrap().ends_with("failed only in B"), "{f}");
    assert_eq!((&d["a"]["stepCount"], &d["b"]["errors"], &d["counts"]["same"]), (&json!(4), &json!(1), &json!(2)), "{d:#}");
    // The same diff through MCP, with the two steps of the first difference.
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "diff_traces", "arguments": {"a": GOOD, "b": BAD}}});
    let (s, v) = post(&app, "/mcp", &[("mcp-protocol-version", "2025-06-18")], &body.to_string()).await;
    assert_eq!(s, StatusCode::OK);
    let m: Value = serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!((&m["firstDifference"]["row"], &m["firstDifference"]["stepB"]["tool"]), (&json!(2), &json!("lookup_order")), "{m:#}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// F171: two runs whose tool got another customer are two different runs, and a search finds the customer. The key
/// `value` beside the `id` once made the mapping drop the `id`.
#[tokio::test]
async fn a_tool_that_got_another_customer_is_a_difference_and_is_found() {
    let dir = temp("customer");
    let (app, store) = serve(&dir);
    for (trace, customer) in [(GOOD, "orchard"), (BAD, "zephyr")] {
        let args = json!({"id": customer, "value": "Mumbai"}).to_string();
        let body = run(trace, true).to_string().replace(&json!(json!({"order_id": "A-17"}).to_string()).to_string(), &json!(args).to_string());
        assert!(body.contains(customer), "the arguments are in the request");
        let (s, v) = post(&app, "/v1/traces", &[], &body).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    store.commit().unwrap();
    let (s, d) = post(&app, "/v1/traces/diff", &[], &json!({"a": GOOD, "b": BAD}).to_string()).await;
    assert_eq!((s, &d["firstDifference"]["row"], &d["counts"]["same"]), (StatusCode::OK, &json!(2), &json!(3)), "{d:#}");
    assert!(d["firstDifference"]["differs"].as_array().unwrap().contains(&json!("input")), "{d:#}");
    let (s, hits) = post(&app, "/v1/search", &[], &json!({"q": "zephyr"}).to_string()).await;
    assert_eq!((s, hits["spans"].as_array().map(Vec::len), &hits["spans"][0]["traceId"]), (StatusCode::OK, Some(1), &json!(BAD)), "{hits:#}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The review of F171: two runs of the OpenAI SDK whose model answered with JSON that looks like a tool call. The
/// `id` in it is what the model said: a search finds it, and the two runs are different.
#[tokio::test]
async fn an_answer_that_looks_like_a_tool_call_is_found_and_is_a_difference() {
    let dir = temp("structured");
    let (app, store) = serve(&dir);
    for (trace, id) in [(GOOD, "orchard"), (BAD, "harbour")] {
        let answer = json!({"type": "tool_call", "name": "edit", "id": id, "args": {"column": "city"}}).to_string();
        let messages = json!([{"role": "assistant", "parts": [{"type": "text", "content": answer}], "finish_reason": "stop"}]).to_string();
        let mut body = run(trace, true);
        let span = &mut body["resourceSpans"][0]["scopeSpans"][0]["spans"][1];
        let attrs = span["attributes"].as_array_mut().unwrap();
        attrs.retain(|a| a["key"] != "gen_ai.output.messages");
        attrs.push(attr("gen_ai.output.messages", &messages));
        let (s, v) = post(&app, "/v1/traces", &[], &body.to_string()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    store.commit().unwrap();
    let (s, hits) = post(&app, "/v1/search", &[], &json!({"q": "harbour"}).to_string()).await;
    assert_eq!((s, hits["spans"].as_array().map(Vec::len), &hits["spans"][0]["traceId"]), (StatusCode::OK, Some(1), &json!(BAD)), "{hits:#}");
    let (s, d) = post(&app, "/v1/traces/diff", &[], &json!({"a": GOOD, "b": BAD}).to_string()).await;
    assert_eq!(s, StatusCode::OK, "{d:#}");
    assert!(d["firstDifference"]["differs"].as_array().is_some_and(|a| a.contains(&json!("output"))), "{d:#}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_missing_trace_is_a_404_and_a_wrong_body_a_400_that_quotes_nothing() {
    let dir = temp("errors");
    let (app, store) = serve(&dir);
    post(&app, "/v1/traces", &[], &run(GOOD, true).to_string()).await;
    store.commit().unwrap();
    let (s, v) = post(&app, "/v1/traces/diff", &[], &json!({"a": GOOD, "b": "qzxnotatrace"}).to_string()).await;
    assert_eq!((s, &v), (StatusCode::NOT_FOUND, &json!({"error": "invalid query: diff: trace b not found: no span has its trace id"})));
    let (s, v) = post(&app, "/v1/traces/diff", &[], &json!({"a": "qzxnotatrace", "b": GOOD}).to_string()).await;
    assert_eq!((s, v["error"].as_str().unwrap()), (StatusCode::NOT_FOUND, "invalid query: diff: trace a not found: no span has its trace id"));
    for (body, want) in [
        (json!({"a": GOOD, "b": GOOD, "maxSteps": 5000}), "invalid query: diff: maxSteps must be from 1 to 2000"),
        (json!({"a": GOOD, "b": GOOD, "previewChars": 5000}), "invalid query: diff: previewChars must be at most 1000"),
        (json!({"a": "", "b": GOOD}), "invalid query: diff: a and b must be trace ids (not empty)"),
        (json!({"a": GOOD, "b": GOOD, "thresholds": {"durationRatio": 0.5}}), "invalid query: diff: thresholds.durationRatio must be a number of 1 or more"),
    ] {
        let (s, v) = post(&app, "/v1/traces/diff", &[], &body.to_string()).await;
        assert_eq!((s, v["error"].as_str().unwrap()), (StatusCode::BAD_REQUEST, want), "{body}");
    }
    // A field that is not one, and a value of the wrong type: the reason, never the value.
    let (s, v) = post(&app, "/v1/traces/diff", &[], r#"{"a": "x", "b": "y", "qzxSecret": 1}"#).await;
    let e = v["error"].as_str().unwrap();
    assert!(s == StatusCode::BAD_REQUEST && e.contains("an unknown field") && !e.contains("qzx"), "{v}");
    let (s, v) = post(&app, "/v1/traces/diff", &[], r#"{"a": "x", "b": 987654321}"#).await;
    let e = v["error"].as_str().unwrap();
    assert!(s == StatusCode::BAD_REQUEST && e.contains("a value of the wrong type") && !e.contains("987654321"), "{v}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_route_takes_a_read_key_and_refuses_a_write_key() {
    let dir = temp("keys");
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let (read, read_line) = magpie_server::auth::new_key("default", "read").unwrap();
    let (write, write_line) = magpie_server::auth::new_key("default", "write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), format!("{read_line}\n{write_line}\n")).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).http();
    let (w, r) = (format!("Bearer {write}"), format!("Bearer {read}"));
    post(&app, "/v1/traces", &[("authorization", &w)], &run(GOOD, true).to_string()).await;
    store.commit().unwrap();
    let body = json!({"a": GOOD, "b": GOOD}).to_string();
    assert_eq!(post(&app, "/v1/traces/diff", &[], &body).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(post(&app, "/v1/traces/diff", &[("authorization", &w)], &body).await.0, StatusCode::FORBIDDEN);
    let (s, v) = post(&app, "/v1/traces/diff", &[("authorization", &r)], &body).await;
    assert_eq!((s, &v["firstDifference"], &v["counts"]["same"]), (StatusCode::OK, &Value::Null, &json!(4)), "{v}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Two runs of 300 steps where every tool step differs: the MCP answer lists 20 rows that differ and says so, and
/// fits a tool answer (40,000 characters), cutting long previews.
#[tokio::test]
async fn the_mcp_answer_of_a_big_diff_fits() {
    let dir = temp("mcpbig");
    let (app, store) = serve(&dir);
    let mut spans = Vec::new();
    for (trace, word) in [("big-a", "alpha"), ("big-b", "beta")] {
        let mut root = Span::new(trace, "r", "agent_run", 0);
        root.ended_at = Some(1_000_000);
        spans.push(root);
        for i in 0..299 {
            let mut s = Span::new(trace, format!("s{i:03}"), "tool_call", 10 + i * 10);
            s.parent_span_id = Some("r".into());
            s.name = "step".into();
            s.ended_at = Some(15 + i * 10);
            s.output = format!("{word} {}", "x".repeat(900));
            spans.push(s);
        }
    }
    store.write(spans).unwrap();
    store.commit().unwrap();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "diff_traces", "arguments": {"a": "big-a", "b": "big-b", "maxSteps": 2000, "previewChars": 1000}}});
    let (s, v) = post(&app, "/mcp", &[("mcp-protocol-version", "2025-06-18")], &body.to_string()).await;
    assert_eq!((s, &v["result"]["isError"]), (StatusCode::OK, &json!(false)), "{v}");
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.chars().count() <= 40_000, "{} characters", text.chars().count());
    let m: Value = serde_json::from_str(text).unwrap();
    assert_eq!((m["differences"].as_array().unwrap().len(), &m["counts"]["changed"]), (20, &json!(299)));
    assert_eq!(m["note"], "only the first 20 of 299 rows that differ: read a step with get_span, or the whole diff with POST /v1/traces/diff");
    assert_eq!((&m["firstDifference"]["row"], &m["firstDifference"]["differs"]), (&json!(1), &json!(["output"])));
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A run cut at `maxSteps` (the MCP tool reads 200 steps when it is left out): the MCP answer says so, also when there
/// is no first difference, so that no reader takes the edge of the cut for a change. Not cut: no note.
#[tokio::test]
async fn the_mcp_answer_says_when_a_run_was_cut() {
    let dir = temp("mcpcut");
    let (app, store) = serve(&dir);
    let mut spans = Vec::new();
    for trace in ["cut-a", "cut-b"] {
        let mut root = Span::new(trace, "r", "agent_run", 0);
        root.ended_at = Some(1000);
        spans.push(root);
        for i in 0..9 {
            let mut s = Span::new(trace, format!("s{i}"), "tool_call", 10 + i * 10);
            s.parent_span_id = Some("r".into());
            s.name = "step".into();
            s.ended_at = Some(15 + i * 10);
            spans.push(s);
        }
    }
    store.write(spans).unwrap();
    store.commit().unwrap();
    let call = |max: usize| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "diff_traces", "arguments": {"a": "cut-a", "b": "cut-b", "maxSteps": max}}}).to_string();
    let answer = |v: Value| -> Value { serde_json::from_str(v["result"]["content"][0]["text"].as_str().expect("a text answer")).unwrap() };
    let (s, v) = post(&app, "/mcp", &[("mcp-protocol-version", "2025-06-18")], &call(4)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let m = answer(v);
    assert_eq!((&m["firstDifference"], &m["a"]["truncated"], &m["b"]["truncated"]), (&Value::Null, &json!(true), &json!(true)), "{m}");
    assert_eq!(m["note"], "A and B were cut: 4 of 10 spans read in A, 4 of 10 in B; a step after the cut is not compared. Ask again with a larger maxSteps (at most 2000) to compare more steps");
    let (_, v) = post(&app, "/mcp", &[("mcp-protocol-version", "2025-06-18")], &call(10)).await;
    let m = answer(v);
    assert_eq!((&m["firstDifference"], &m["a"]["truncated"], m.get("note")), (&Value::Null, &json!(false), None), "{m}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
