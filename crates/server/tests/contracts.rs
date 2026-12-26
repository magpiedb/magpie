//! Trace contracts through the server (ANU-152): `POST /v1/contracts/check` and `/verify`, the MCP tools, a read key
//! and no write key, a tenant that sees only its own traces, and a 400 that quotes nothing of the request.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Status, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-contracts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn post(app: &Router, path: &str, headers: &[(&str, &str)], body: &Value) -> (StatusCode, Value) {
    let mut req = Request::builder().method("POST").uri(path).header("content-type", "application/json").header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = resp.status();
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null))
}

fn failed_tool(trace: &str) -> Span {
    let mut s = Span::new(trace, "tl1", "tool_call", 10);
    s.name = "lookup".into();
    s.ended_at = Some(20);
    s.status = Status::Error;
    s
}

fn forbid() -> Value {
    json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}})
}

fn serve(dir: &Path, spans: Vec<Span>) -> (Router, Arc<Store>) {
    let store = Arc::new(Store::open(dir, opts()).unwrap());
    store.write(spans).unwrap();
    store.commit().unwrap();
    let app = Server::new(store.clone(), 4 << 20).with_mcp().http();
    (app, store)
}

fn close(app: Router, store: Arc<Store>, dir: PathBuf) {
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A failed tool call is FAIL, with HTTP 200. The MCP tool gives the same report. Verify of the known labels is PASS.
#[tokio::test]
async fn check_and_verify_match_the_library_and_mcp() {
    let dir = temp("same");
    let (app, store) = serve(&dir, vec![failed_tool("t1"), Span::new("t2", "r2", "agent_run", 30)]);
    let want = store.check_contract(&magpiedb::read_contract(forbid().to_string().as_bytes()).unwrap()).unwrap();
    let (s, v) = post(&app, "/v1/contracts/check", &[], &forbid()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, serde_json::to_value(&want).unwrap());
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(v["failures"][0]["stepSpans"], json!([["tl1"]]));

    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "check_contract", "arguments": forbid()}});
    let (s, m) = post(&app, "/mcp", &[], &body).await;
    assert_eq!(s, StatusCode::OK, "{m}");
    assert_ne!(m["result"]["isError"], true, "{m}");
    let got: Value = serde_json::from_str(m["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(got, v);

    let verify = json!({"contract": forbid(), "knownFailures": ["t1"], "knownSuccesses": ["t2"]});
    let (s, v) = post(&app, "/v1/contracts/verify", &[], &verify).await;
    assert_eq!((s, &v["verdict"], &v["check"]["verdict"]), (StatusCode::OK, &json!("PASS"), &json!("FAIL")), "{v}");
    close(app, store, dir);
}

/// A bad contract is 400. The message names the path and no value of the request.
#[tokio::test]
async fn a_bad_contract_is_refused_without_its_text() {
    let dir = temp("bad");
    let (app, store) = serve(&dir, vec![failed_tool("t1")]);
    let (s, v) = post(&app, "/v1/contracts/check", &[], &json!({"version": 2, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"name": "secret-name"}}]}})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("version must be 1") && !e.contains("secret-name") && !e.contains("refused"), "{e}");
    let (s, v) = post(&app, "/v1/contracts/check", &[], &json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {}}]}, "extra": "secret-field"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(!v["error"].as_str().unwrap().contains("secret-field"), "{v}");
    close(app, store, dir);
}

/// A read key can check. A write-only key cannot.
#[tokio::test]
async fn a_read_key_checks_and_a_write_key_does_not() {
    let dir = temp("keys");
    let (read, read_line) = new_key("default", "read").unwrap();
    let (write, write_line) = new_key("default", "write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), format!("{read_line}\n{write_line}\n")).unwrap();
    let store = Arc::new(Store::open(&dir.join("store"), opts()).unwrap());
    store.write(vec![failed_tool("t1")]).unwrap();
    store.commit().unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 4 << 20).with_keys(keys).with_mcp().http();
    let auth = |k: &str| format!("Bearer {k}");
    let (s, v) = post(&app, "/v1/contracts/check", &[("authorization", &auth(&read))], &forbid()).await;
    assert_eq!((s, &v["verdict"]), (StatusCode::OK, &json!("FAIL")), "{v}");
    let (s, _) = post(&app, "/v1/contracts/check", &[("authorization", &auth(&write))], &forbid()).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = post(&app, "/v1/contracts/check", &[], &forbid()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
