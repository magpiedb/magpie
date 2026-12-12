//! "Why?" (ANU-135) through the server: runs sent as OTLP/JSON, then `POST /v1/traces/why` and the MCP tool
//! `why_traces`. The short forms of a person; a 400 that quotes nothing (D262); a read key and no write key; a tenant
//! sees no text of another tenant; masked text stays masked; with every place taken, a 429 at once while the other
//! queries go on. What a fact is: `crates/core/tests/why.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use magpiedb::{Durability, MaskPolicy, MaskRule, Options, Store};
use serde_json::{json, Value};
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-why-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The places of the questions are one for the process: one test at a time.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn post(app: &Router, path: &str, headers: &[(&str, &str)], body: &Value) -> (StatusCode, Value, Option<String>) {
    let mut req = Request::builder().method("POST").uri(path).header("content-type", "application/json").header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let (status, retry) = (resp.status(), resp.headers().get("retry-after").map(|v| v.to_str().unwrap().to_owned()));
    let raw = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&raw).unwrap_or(Value::Null), retry)
}

fn id(i: usize) -> String {
    format!("{:032x}", 0xabc0_0000 + i)
}

/// 60 runs as OTLP/JSON, from `now`: a lookup, then a payment. Every third fails at the payment, and in those the
/// lookup said `word`. Made-up text only.
fn runs(word: &str, now: i64) -> Value {
    let attr = |k: &str, v: &str| json!({"key": k, "value": {"stringValue": v}});
    let mut spans = Vec::new();
    for i in 0..60usize {
        let bad = i % 3 == 0;
        let ns = |ms: i64| (now - 3_600_000 + i as i64 * 1000 + ms).to_string() + "000000";
        let mut span = |n: u8, name: &str, start: i64, attrs: Vec<Value>, status: Value| {
            let mut s = json!({"traceId": id(i), "spanId": format!("{n:02x}{i:014x}"), "name": name, "kind": 1, "startTimeUnixNano": ns(start), "endTimeUnixNano": ns(start + 50), "attributes": attrs, "status": status});
            if n > 1 {
                s["parentSpanId"] = json!(format!("01{i:014x}"));
            }
            spans.push(s);
        };
        let fine = json!({"code": 1});
        span(1, "invoke_agent shop", 0, vec![attr("gen_ai.operation.name", "invoke_agent")], fine.clone());
        let found = if bad { format!("price in {word}") } else { "price in euro".to_string() };
        span(2, "execute_tool price", 100, vec![attr("gen_ai.operation.name", "execute_tool"), attr("gen_ai.tool.name", "price"), attr("gen_ai.tool.call.result", &found)], fine.clone());
        let status = if bad { json!({"code": 2, "message": "payment refused"}) } else { fine };
        span(3, "execute_tool pay", 200, vec![attr("gen_ai.operation.name", "execute_tool"), attr("gen_ai.tool.name", "pay")], status);
    }
    json!({"resourceSpans": [{"resource": {"attributes": [attr("service.name", "shop")]}, "scopeSpans": [{"spans": spans}]}]})
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

async fn serve(dir: &Path, o: Options) -> (Router, Arc<Store>) {
    let store = Arc::new(Store::open(dir, o).unwrap());
    let app = Server::new(store.clone(), 4 << 20).with_mcp().http();
    let (s, v, _) = post(&app, "/v1/traces", &[], &runs("zlotych", now())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    store.commit().unwrap();
    (app, store)
}

async fn mcp(app: &Router, headers: &[(&str, &str)], args: Value) -> (Value, bool) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "why_traces", "arguments": args}});
    let headers: Vec<_> = [("mcp-protocol-version", "2025-06-18")].into_iter().chain(headers.iter().copied()).collect();
    let (s, v, _) = post(app, "/mcp", &headers, &body).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    let error = v["result"]["isError"] == true;
    (if error { json!(text) } else { serde_json::from_str(text).unwrap() }, error)
}

fn close(app: Router, store: Arc<Store>, dir: PathBuf) {
    drop(app);
    Arc::try_unwrap(store).ok().expect("one handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_failed_runs_of_a_day_and_what_came_before() {
    let _turn = TURN.lock().await;
    let dir = temp("day");
    let (app, store) = serve(&dir, opts()).await;
    // As a person asks it.
    let (s, v, _) = post(&app, "/v1/traces/why", &[], &json!({"a": {"hasError": true, "from": "24h"}})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((&v["a"]["runs"], &v["b"]["runs"], &v["compared"]), (&json!(20), &json!(40), &json!("beforeFailure")), "{v:#}");
    assert_eq!((&v["a"]["what"], &v["b"]["what"]), (&json!("runs that failed, in a time range"), &json!("every other run of the same time range that did not fail")));
    let f = &v["facts"][0];
    assert_eq!((&f["parts"][0]["text"], &f["a"], &f["b"]), (&json!("zlotych"), &json!({"with": 20, "of": 20}), &json!({"with": 0, "of": 40})), "{v:#}");
    assert_eq!((&f["parts"][0]["field"], &f["parts"][0]["tool"]), (&json!("toolResult"), &json!("price")), "{v:#}");
    assert!(v["errors"][0]["fact"].as_str().unwrap().contains("payment refused"), "{v:#}");
    assert!((0..60).step_by(3).any(|i| f["examples"][0]["traceId"] == id(i)));
    // The same question in the search syntax, and in the JSON of the engine.
    for a in [json!({"q": "is:error", "from": "24h"}), json!({"filter": {"hasError": true, "from": now() - 86_400_000}}), json!({"traceIds": (0..60).step_by(3).map(id).collect::<Vec<_>>()})] {
        let (s, w, _) = post(&app, "/v1/traces/why", &[], &json!({"a": a})).await;
        assert_eq!((s, &w["facts"], &w["errors"]), (StatusCode::OK, &v["facts"], &v["errors"]), "{a}");
    }
    // MCP: the same answer, without what it cost.
    let (m, error) = mcp(&app, &[], json!({"a": {"filter": {"hasError": true}}})).await;
    assert!(!error && m["facts"] == v["facts"] && m["errors"] == v["errors"] && m.get("work").is_none(), "{m:#}");
    close(app, store, dir);
}

#[tokio::test]
async fn a_wrong_body_is_a_400_that_quotes_nothing() {
    let _turn = TURN.lock().await;
    let dir = temp("errors");
    let (app, store) = serve(&dir, opts()).await;
    for (body, want) in [
        (json!({"a": {}}), "invalid query: why: the group a has no condition: give it a filter or traceIds"),
        (json!({"a": {"hasError": true}, "limit": 21}), "invalid query: why: limit must be 1 to 20"),
        (json!({"a": {"hasError": true}, "maxRuns": 10_001}), "invalid query: why: maxRuns must be 10 to 10000"),
        (json!({"a": {"hasError": true}, "timeLimitMs": 99}), "invalid query: why: timeLimitMs must be 100 to 60000"),
    ] {
        let (s, v, _) = post(&app, "/v1/traces/why", &[], &body).await;
        assert_eq!((s, v["error"].as_str().unwrap()), (StatusCode::BAD_REQUEST, want), "{body}");
    }
    let (m, error) = mcp(&app, &[], json!({"a": {}})).await;
    assert_eq!((m.as_str().unwrap(), error), ("invalid query: why: the group a has no condition: give it a filter or traceIds", true));
    for body in [json!({"a": {"qzxSecret": 1}}), json!({"a": {"hasError": "qzxSecret"}}), json!({"q": "qzxSecret"}), json!({"a": {"q": ["qzxSecret"]}}), json!({"b": {"from": "qzxSecret"}})] {
        let (s, v, _) = post(&app, "/v1/traces/why", &[], &body).await;
        let e = v["error"].as_str().unwrap();
        assert!(s == StatusCode::BAD_REQUEST && e.starts_with("bad request body: ") && !e.contains("qzx"), "{body}: {e}");
    }
    close(app, store, dir);
}

#[tokio::test]
async fn the_route_takes_a_read_key_and_refuses_a_write_key() {
    let _turn = TURN.lock().await;
    let dir = temp("keys");
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let (read, read_line) = magpie_server::auth::new_key("default", "read").unwrap();
    let (write, write_line) = magpie_server::auth::new_key("default", "write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), format!("{read_line}\n{write_line}\n")).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 4 << 20).with_keys(keys).http();
    let (w, r) = (format!("Bearer {write}"), format!("Bearer {read}"));
    assert_eq!(post(&app, "/v1/traces", &[("authorization", &w)], &runs("zlotych", now())).await.0, StatusCode::OK);
    store.commit().unwrap();
    let body = json!({"a": {"hasError": true}});
    assert_eq!(post(&app, "/v1/traces/why", &[], &body).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(post(&app, "/v1/traces/why", &[("authorization", &w)], &body).await.0, StatusCode::FORBIDDEN);
    let (s, v, _) = post(&app, "/v1/traces/why", &[("authorization", &r)], &body).await;
    assert_eq!((s, &v["facts"][0]["parts"][0]["text"]), (StatusCode::OK, &json!("zlotych")), "{v}");
    close(app, store, dir);
}

/// Two tenants with the same trace ids and other texts: each answer has only the texts and the counts of its own.
#[tokio::test]
async fn a_tenant_sees_nothing_of_another_one() {
    let _turn = TURN.lock().await;
    let dir = temp("tenants");
    let tenants = Arc::new(Tenants::new(&dir, opts(), 4).unwrap());
    let app = Server::with_tenants(tenants.clone(), 4 << 20).with_mcp().http();
    for (t, word) in [("acme", "zlotych"), ("other", "kronerne")] {
        assert_eq!(post(&app, "/v1/traces", &[("x-magpie-tenant", t)], &runs(word, now())).await.0, StatusCode::OK);
    }
    assert!(tenants.close_all(), "a close commits");
    for (t, word, not) in [("acme", "zlotych", "kronerne"), ("other", "kronerne", "zlotych")] {
        let (s, v, _) = post(&app, "/v1/traces/why", &[("x-magpie-tenant", t)], &json!({"a": {"hasError": true}})).await;
        assert_eq!((s, &v["a"]["runs"], &v["facts"][0]["parts"][0]["text"]), (StatusCode::OK, &json!(20), &json!(word)), "{t}: {v:#}");
        let (m, _) = mcp(&app, &[("x-magpie-tenant", t)], json!({"a": {"filter": {"hasError": true}}})).await;
        assert!(!v.to_string().contains(not) && m["facts"] == v["facts"], "{t}: {v:#}");
    }
    let (s, v, _) = post(&app, "/v1/traces/why", &[], &json!({"a": {"hasError": true}})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "no tenant: {v}");
    drop(app);
    assert!(tenants.close_all());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn masked_text_stays_masked() {
    let _turn = TURN.lock().await;
    let dir = temp("masked");
    let rule = MaskRule { name: Some("currency".into()), pattern: Some("zlotych".into()), ..Default::default() };
    let (app, store) = serve(&dir, Options { mask: Some(MaskPolicy { rules: vec![rule], ..Default::default() }), ..opts() }).await;
    let (s, v, _) = post(&app, "/v1/traces/why", &[], &json!({"a": {"hasError": true}})).await;
    assert!(s == StatusCode::OK && !v.to_string().contains("zlotych") && v["facts"][0]["parts"][0]["text"] == "currency", "{v:#}");
    close(app, store, dir);
}

/// Every place taken: a 429 at once, with `Retry-After`, over HTTP and in words over MCP. Other queries and writes go
/// on, and the places come back.
#[tokio::test]
async fn too_many_questions_at_once_are_refused_and_nothing_else_is() {
    let _turn = TURN.lock().await;
    let dir = temp("busy");
    let (app, store) = serve(&dir, opts()).await;
    let body = json!({"a": {"hasError": true}});
    let held = magpie_server::why::hold_every_place();
    let (s, v, retry) = post(&app, "/v1/traces/why", &[], &body).await;
    assert!(s == StatusCode::TOO_MANY_REQUESTS && retry.is_some() && v["error"].as_str().unwrap().starts_with("BUSY: one question of this kind runs and 3 wait"), "{s} {v}");
    let (m, error) = mcp(&app, &[], json!({"a": {"filter": {"hasError": true}}})).await;
    assert!(error && m.as_str().unwrap().starts_with("BUSY: "), "{m}");
    let (s, v, _) = post(&app, "/v1/traces/find", &[], &json!({"hasError": true})).await;
    assert_eq!((s, &v["count"]), (StatusCode::OK, &json!(20)));
    assert_eq!(post(&app, "/v1/traces", &[], &runs("again", now())).await.0, StatusCode::OK);
    drop(held);
    // Four at once: one runs, three wait for it, and each gets the whole answer.
    let ask = || async { post(&app, "/v1/traces/why", &[], &body).await };
    let (a, b, c, d) = tokio::join!(ask(), ask(), ask(), ask());
    for x in [&a, &b, &c, &d] {
        assert_eq!((x.0, &x.1["facts"]), (StatusCode::OK, &a.1["facts"]));
    }
    close(app, store, dir);
}

/// Runs with a lot of text of their own: one question about them takes a while.
fn long_runs(store: &Store, n: usize) {
    let mut x = 7u64;
    let spans = (0..n).map(|i| {
        let mut s = magpiedb::Span::new(id(i), format!("{i:016x}"), "agent_run", 1_700_000_000_000 + i as i64);
        s.tags = vec![if i % 2 == 0 { "v2" } else { "v1" }.into()];
        s.input = (0..3_000)
            .map(|_| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                format!("w{} ", x >> 44)
            })
            .collect();
        s
    });
    store.write(spans.collect::<Vec<_>>()).unwrap();
    store.commit().unwrap();
}

/// The user leaves the page: the work ends early and the next question finds a free place.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_ends_when_the_client_goes_away() {
    let _turn = TURN.lock().await;
    let dir = temp("gone");
    let (app, store) = serve(&dir, opts()).await;
    long_runs(&store, 1_500);
    let body = json!({"a": {"tag": "v2"}, "b": {"tag": "v1"}, "timeLimitMs": 60_000});
    let began = std::time::Instant::now();
    let (s, v, _) = post(&app, "/v1/traces/why", &[], &body).await;
    let whole = began.elapsed();
    assert_eq!((s, &v["a"]["read"]), (StatusCode::OK, &json!(750)), "{v:#}");
    // Four clients go away after a tenth of that time: one question runs, three wait for it.
    let ask = || tokio::time::timeout(whole / 10, post(&app, "/v1/traces/why", &[], &body));
    let began = std::time::Instant::now();
    let (a, b, c, d) = tokio::join!(ask(), ask(), ask(), ask());
    assert!(a.is_err() && b.is_err() && c.is_err() && d.is_err(), "a question was faster than a tenth of the first one");
    while !magpie_server::why::every_place_is_free() {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    // With no end they take four times the whole time.
    assert!(began.elapsed() < whole * 2, "{:?} of {whole:?}", began.elapsed());
    close(app, store, dir);
}

/// A small server: the question answers on the runs that fit in its memory, and says so.
#[tokio::test]
async fn a_small_memory_gives_a_sample() {
    let _turn = TURN.lock().await;
    let dir = temp("memory");
    let store = Arc::new(Store::open(&dir, opts()).unwrap());
    long_runs(&store, 1_500);
    let app = Server::new(store.clone(), 4 << 20).with_why_memory(16 << 20).http();
    let (s, v, _) = post(&app, "/v1/traces/why", &[], &json!({"a": {"tag": "v2"}, "b": {"tag": "v1"}, "timeLimitMs": 60_000})).await;
    let read = v["a"]["read"].as_u64().unwrap();
    assert!(s == StatusCode::OK && (40..700).contains(&read) && v["nothingElse"] == false, "{v:#}");
    assert!(v["notLookedAt"][0].as_str().unwrap().starts_with("The time, text or memory limit of the question was reached"), "{v:#}");
    close(app, store, dir);
}
