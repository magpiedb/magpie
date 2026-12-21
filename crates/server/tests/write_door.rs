//! The write door (ANU-129, H3): the program that embeds the server closes it, and every write is refused with `503`,
//! `Retry-After: 1` and the reason (gRPC `UNAVAILABLE`) while every query still answers; opened again, the same writes
//! are stored. A write is either stored and answered `200`, or refused and not stored, also while the door moves. A
//! request with no valid key gets its `401` and never the reason, and the reasons of the storage come first (a
//! fenced uploader keeps its text; the read-only server of a bucket keeps its `405`: `tests/s3.rs`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::{Server, WriteDoor};
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse};
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue, KeyValueList};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tonic::transport::Channel;
use tower::ServiceExt;

const T0: u64 = 1_765_000_000_000_000_000;
const REASON: &str = "a planned stop for a backup; send writes to the next writer";

/// `google.rpc.Status`, the body of an OTLP/HTTP error in protobuf.
#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

/// A trace id of 32 hex characters, from a number: not 0 (OTLP: an id of zeros is invalid, its span is refused in a `200`).
fn tid(n: u64) -> String {
    assert_ne!(n, 0);
    format!("{n:032x}")
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn s(v: &str) -> Option<AnyValue> {
    Some(AnyValue { value: Some(Av::StringValue(v.into())) })
}

fn traces(trace: &str) -> ExportTraceServiceRequest {
    let span = Span { trace_id: bytes(trace), span_id: vec![0x11; 8], name: "door write".into(), start_time_unix_nano: T0, end_time_unix_nano: T0 + 1_000_000, attributes: vec![KeyValue { key: "session.id".into(), value: s("s1"), ..Default::default() }], ..Default::default() };
    ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans: vec![span], ..Default::default() }], ..Default::default() }] }
}

fn traces_json(trace: &str) -> String {
    json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": trace, "spanId": "1111111111111111", "name": "door write", "startTimeUnixNano": T0.to_string(), "endTimeUnixNano": (T0 + 1_000_000).to_string()}]}]}]}).to_string()
}

/// A GenAI event of a model call, as an instrumentation sends it: stored as one record in the call's trace (ANU-97).
fn genai_logs(trace: &str) -> ExportLogsServiceRequest {
    let record = LogRecord {
        observed_time_unix_nano: T0,
        event_name: "gen_ai.user.message".into(),
        attributes: vec![KeyValue { key: "gen_ai.system".into(), value: s("openai"), ..Default::default() }],
        body: Some(AnyValue { value: Some(Av::KvlistValue(KeyValueList { values: vec![KeyValue { key: "content".into(), value: s("where is my parcel"), ..Default::default() }] })) }),
        trace_id: bytes(trace),
        span_id: vec![0x22; 8],
        ..Default::default()
    };
    ExportLogsServiceRequest { resource_logs: vec![ResourceLogs { scope_logs: vec![ScopeLogs { log_records: vec![record], ..Default::default() }], ..Default::default() }] }
}

struct Env {
    store: Arc<Store>,
    srv: Server,
    app: Router,
    door: Arc<WriteDoor>,
    _dir: tempfile::TempDir,
}

fn env(keys: Option<Arc<Keys>>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let door = WriteDoor::new();
    let srv = Server::new(store.clone(), 16 << 20).with_mcp().with_write_door(door.clone());
    let srv = match keys {
        Some(k) => srv.with_keys(k),
        None => srv,
    };
    Env { app: srv.http(), srv, store, door, _dir: dir }
}

impl Env {
    /// What the store holds now (it commits only when asked).
    fn seen(&self) {
        self.store.commit().unwrap();
        self.store.refresh().unwrap();
    }

    fn has(&self, trace: &str) -> bool {
        !self.store.get_trace(trace).unwrap().is_empty()
    }
}

/// A client connection to the gRPC port of `srv`, served as the binary serves it (`grpc_routes`). One connection for
/// all the calls, as an OTLP exporter has it: one per call used up the free ports of the machine in repeated runs.
async fn grpc(srv: &Server) -> (Channel, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = srv.grpc_routes().prepare().into_axum_router();
    let (first, age) = (Duration::from_secs(30), Duration::from_secs(600));
    let task = tokio::spawn(async move {
        magpie_server::serve::grpc(magpie_server::serve::Capped::new(listener, 64), router, first, age, std::future::pending::<()>()).await;
    });
    (Channel::from_shared(format!("http://127.0.0.1:{port}")).unwrap().connect_lazy(), task)
}

async fn call(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
    let (status, h) = (resp.status(), resp.headers().clone());
    (status, h, axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec())
}

/// Every kind of write that the door covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Write {
    TracesProtobuf,
    TracesJson,
    Langfuse,
    Logs,
    Scores,
    Delete,
    Purge,
    GrpcTraces,
    GrpcLogs,
}

const WRITES: [Write; 9] = [Write::TracesProtobuf, Write::TracesJson, Write::Langfuse, Write::Logs, Write::Scores, Write::Delete, Write::Purge, Write::GrpcTraces, Write::GrpcLogs];

/// The answer of a write: the HTTP status (gRPC: 200 for OK, 503 for UNAVAILABLE, 401 for UNAUTHENTICATED, else 500),
/// `Retry-After`, and the message of the error (empty on success; for traces, why a `200` refused a span).
#[derive(Debug)]
struct Answer {
    status: u16,
    retry_after: Option<String>,
    message: String,
}

fn grpc_answer<T>(r: Result<tonic::Response<T>, tonic::Status>) -> Answer {
    match r {
        Ok(_) => Answer { status: 200, retry_after: None, message: String::new() },
        Err(e) => {
            let status = match e.code() {
                tonic::Code::Unavailable => 503,
                tonic::Code::Unauthenticated => 401,
                tonic::Code::FailedPrecondition => 405,
                _ => 500,
            };
            Answer { status, retry_after: None, message: e.message().to_string() }
        }
    }
}

/// Sends one write of `kind` about `trace` (`target`: the trace that a delete deletes), with `key` if given.
async fn send(app: &Router, grpc: &Channel, kind: Write, trace: &str, target: &str, key: Option<&str>) -> Answer {
    let bearer = key.map(|k| format!("Bearer {k}"));
    let mut h: Vec<(&str, &str)> = Vec::new();
    if let Some(b) = &bearer {
        h.push(("authorization", b));
    }
    let http = |status: StatusCode, headers: HeaderMap, message: String| Answer { status: status.as_u16(), retry_after: headers.get("retry-after").map(|v| v.to_str().unwrap().to_string()), message };
    let api = |body: &[u8]| serde_json::from_slice::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_default();
    let protobuf = |status: StatusCode, body: &[u8]| if status.is_success() { ExportTraceServiceResponse::decode(body).unwrap().partial_success.map(|p| p.error_message).unwrap_or_default() } else { RpcStatus::decode(body).map(|s| format!("{} {}", s.code, s.message)).unwrap_or_else(|_| String::from_utf8_lossy(body).into()) };
    match kind {
        Write::TracesProtobuf | Write::Langfuse => {
            let path = if kind == Write::Langfuse { "/api/public/otel/v1/traces" } else { "/v1/traces" };
            h.push(("content-type", "application/x-protobuf"));
            let (status, headers, body) = call(app, "POST", path, &h, traces(trace).encode_to_vec()).await;
            let m = protobuf(status, &body);
            http(status, headers, m)
        }
        Write::TracesJson => {
            h.push(("content-type", "application/json"));
            let (status, headers, body) = call(app, "POST", "/v1/traces", &h, traces_json(trace).into_bytes()).await;
            let v: Value = serde_json::from_slice(&body).unwrap_or_default();
            let m = if status.is_success() { v["partialSuccess"]["errorMessage"].as_str().unwrap_or("").to_string() } else { format!("{} {}", v["code"], v["message"].as_str().unwrap_or("")) };
            http(status, headers, m)
        }
        Write::Logs => {
            h.push(("content-type", "application/x-protobuf"));
            let (status, headers, body) = call(app, "POST", "/v1/logs", &h, genai_logs(trace).encode_to_vec()).await;
            let m = protobuf(status, &body);
            http(status, headers, m)
        }
        Write::Scores | Write::Delete | Write::Purge => {
            h.push(("content-type", "application/json"));
            let (path, body) = match kind {
                Write::Scores => ("/v1/scores", json!({"scores": [{"traceId": trace, "name": "door", "value": 1.0}]}).to_string()),
                Write::Delete => ("/v1/traces/delete", json!({"traceIds": [target]}).to_string()),
                _ => ("/v1/purge", String::new()),
            };
            let (status, headers, body) = call(app, "POST", path, &h, body.into_bytes()).await;
            let m = api(&body);
            http(status, headers, m)
        }
        Write::GrpcTraces => {
            let mut c = TraceServiceClient::new(grpc.clone());
            let mut req = tonic::Request::new(traces(trace));
            if let Some(b) = &bearer {
                req.metadata_mut().insert("authorization", b.parse().unwrap());
            }
            grpc_answer(c.export(req).await)
        }
        Write::GrpcLogs => {
            let mut c = LogsServiceClient::new(grpc.clone());
            let mut req = tonic::Request::new(genai_logs(trace));
            if let Some(b) = &bearer {
                req.metadata_mut().insert("authorization", b.parse().unwrap());
            }
            grpc_answer(c.export(req).await)
        }
    }
}

/// Every read route of the server (the routes with the `read` right of `openapi.json`, which `src/openapi.rs` keeps
/// equal to `auth::ROUTES`), with a body that it takes. `a` and `b` are traces in the store.
fn reads(a: &str, b: &str) -> Vec<(&'static str, String, String)> {
    let span = "1111111111111111";
    vec![
        ("POST", "/v1/search".into(), "{}".into()),
        ("POST", "/v1/count".into(), "{}".into()),
        ("POST", "/v1/traces/find".into(), "{}".into()),
        ("POST", "/v1/traces/stats".into(), "{}".into()),
        ("POST", "/v1/traces/diff".into(), json!({"a": a, "b": b}).to_string()),
        ("POST", "/v1/traces/why".into(), json!({"a": {"traceIds": [a]}}).to_string()),
        ("POST", "/v1/contracts/check".into(), json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}}).to_string()),
        ("POST", "/v1/contracts/verify".into(), json!({"contract": {"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call"}}]}}, "knownFailures": [a], "knownSuccesses": [b]}).to_string()),
        ("POST", "/v1/aggregate".into(), json!({"groupBy": "all", "metrics": ["durationMs"]}).to_string()),
        ("GET", format!("/v1/traces/{a}"), String::new()),
        ("GET", format!("/v1/traces/{a}/scores"), String::new()),
        ("GET", format!("/v1/traces/{a}/spans"), String::new()),
        ("GET", format!("/v1/traces/{a}/spans/{span}"), String::new()),
        ("POST", "/v1/export".into(), "{}".into()),
        ("POST", "/v1/export/scores".into(), "{}".into()),
        ("POST", "/v1/scores/aggregate".into(), json!({"score": {"name": "door"}, "groupBy": "all"}).to_string()),
        ("POST", "/v1/sessions/find".into(), "{}".into()),
        ("GET", "/v1/sessions/s1".into(), String::new()),
        ("GET", "/v1/sessions/s1/scores".into(), String::new()),
        ("GET", "/v1/storage".into(), String::new()),
        ("GET", "/v1/mask".into(), String::new()),
        ("GET", "/v1/version".into(), String::new()),
        ("GET", "/v1/openapi.json".into(), String::new()),
        ("POST", "/mcp".into(), json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string()),
    ]
}

/// The read routes of `openapi.json` (method, path pattern).
fn documented_reads() -> BTreeSet<(String, String)> {
    let doc: Value = serde_json::from_str(magpie_server::openapi::DOCUMENT).unwrap();
    let mut out = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if op.get("x-magpie-right").and_then(Value::as_str) == Some("read") {
                out.insert((method.to_uppercase(), path.clone()));
            }
        }
    }
    out
}

/// The pattern of a sample path of `reads`, in the form of `openapi.json` (`{traceId}`, `{spanId}`, `{sessionId}`).
fn pattern(path: &str, a: &str) -> String {
    path.replace(a, "{traceId}").replace("1111111111111111", "{spanId}").replace("/s1", "/{sessionId}")
}

/// Seeds two traces, sends every write once with the door closed, then once with it open.
#[tokio::test]
async fn a_closed_door_refuses_every_write_and_keeps_the_queries() {
    let e = env(None);
    let (channel, grpc_task) = grpc(&e.srv).await;
    let (a, b) = (tid(0xa1), tid(0xb2));
    for t in [&a, &b] {
        assert_eq!(send(&e.app, &channel, Write::TracesProtobuf, t, "", None).await.status, 200);
    }
    e.seen();
    let spans_before = e.store.span_count();
    assert_eq!(spans_before, 2);

    e.door.close(REASON);
    // Each write gets its own trace id, so a write that was stored would show.
    for (i, kind) in WRITES.iter().enumerate() {
        let trace = tid(0x100 + i as u64);
        let ans = send(&e.app, &channel, *kind, &trace, &a, None).await;
        assert_eq!(ans.status, 503, "{kind:?}: {ans:?}");
        assert!(ans.message.contains(REASON) && ans.message.contains("WRITES_CLOSED"), "{kind:?}: the answer does not give the reason: {ans:?}");
        if !matches!(kind, Write::GrpcTraces | Write::GrpcLogs) {
            assert_eq!(ans.retry_after.as_deref(), Some("1"), "{kind:?}: {ans:?}");
        }
        if matches!(kind, Write::TracesProtobuf | Write::TracesJson | Write::Langfuse | Write::Logs) {
            assert!(ans.message.starts_with("14 "), "{kind:?}: the OTLP error is not UNAVAILABLE: {ans:?}");
        }
    }
    e.seen();
    assert_eq!(e.store.span_count(), spans_before, "a write was stored while the door was closed");
    assert!(e.has(&a), "the delete ran while the door was closed");
    assert!(e.store.get_scores(&tid(0x100 + 4)).unwrap().is_empty(), "a score was stored while the door was closed");

    // Metrics are never stored: answered as before (every item rejected), not refused.
    let (status, _, _) = call(&e.app, "POST", "/v1/metrics", &[("content-type", "application/x-protobuf")], Vec::new()).await;
    assert_eq!(status, StatusCode::OK);

    // Every query route answers, and the list is every read route of the server.
    let listed: BTreeSet<(String, String)> = reads(&a, &b).iter().map(|(m, p, _)| (m.to_string(), pattern(p, &a))).collect();
    assert_eq!(listed, documented_reads(), "the test does not send every read route of the server");
    for (method, path, body) in reads(&a, &b) {
        let (status, _, body) = call(&e.app, method, &path, &[("content-type", "application/json")], body.into_bytes()).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {}", String::from_utf8_lossy(&body));
    }
    let (status, _, body) = call(&e.app, "GET", "/healthz", &[], Vec::new()).await;
    assert_eq!((status, &body[..]), (StatusCode::OK, &b"ok\n"[..]), "a closed door is not a health failure");
    let (_, _, body) = call(&e.app, "GET", "/v1/storage", &[], Vec::new()).await;
    let storage: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(storage["writeDoor"], json!({"open": false, "reason": REASON}), "{storage}");
    assert_eq!(storage["mode"], "local");

    // Open again: the same writes are stored.
    e.door.open();
    let (_, _, body) = call(&e.app, "GET", "/v1/storage", &[], Vec::new()).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["writeDoor"], json!({"open": true, "reason": null}));
    for (i, kind) in WRITES.iter().enumerate() {
        let trace = tid(0x100 + i as u64);
        let ans = send(&e.app, &channel, *kind, &trace, &a, None).await;
        assert_eq!(ans.status, 200, "{kind:?}: {ans:?}");
    }
    e.seen();
    for (i, kind) in WRITES.iter().enumerate() {
        let trace = tid(0x100 + i as u64);
        match kind {
            Write::Scores => assert_eq!(e.store.get_scores(&trace).unwrap().len(), 1, "the score"),
            Write::Delete => assert!(!e.has(&a), "the delete"),
            Write::Purge => {}
            _ => assert!(e.has(&trace), "{kind:?}: not stored after the door opened"),
        }
    }
    grpc_task.abort();
}

/// Writes from 8 tasks while another task closes and opens the door 100 times: every write answered `200` is in the
/// store, and every write answered `503` is not (counted by trace id). HTTP (protobuf and JSON) and gRPC. The door
/// moves from a thread of its own: a write in this process is answered with no wait, so 8 tasks of writes can keep
/// every thread of the runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_is_stored_or_refused_while_the_door_moves() {
    let e = Arc::new(env(None));
    let (channel, grpc_task) = grpc(&e.srv).await;
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut writers = Vec::new();
    for w in 0..8u64 {
        let (e, channel, done) = (e.clone(), channel.clone(), done.clone());
        writers.push(tokio::spawn(async move {
            let kind = match w % 4 {
                0 | 1 => Write::TracesProtobuf,
                2 => Write::TracesJson,
                _ => Write::GrpcTraces,
            };
            let mut out = Vec::new();
            let mut n = 0u64;
            // At least 20 writes each, and on until the door has moved 100 times.
            while n < 20 || !done.load(std::sync::atomic::Ordering::SeqCst) {
                let trace = tid(((w + 1) << 32) | n);
                let ans = send(&e.app, &channel, kind, &trace, "", None).await;
                assert!((ans.status == 200 && ans.message.is_empty()) || (ans.status == 503 && ans.message.contains(REASON)), "{kind:?}: {ans:?}");
                if ans.status == 503 {
                    tokio::time::sleep(Duration::from_millis(1)).await; // a client sends it again later
                }
                out.push((trace, ans.status));
                n += 1;
            }
            out
        }));
    }
    let door = e.door.clone();
    let moved = done.clone();
    std::thread::spawn(move || {
        for _ in 0..100 {
            door.close(REASON);
            std::thread::sleep(Duration::from_millis(2));
            door.open();
            std::thread::sleep(Duration::from_millis(2));
        }
        moved.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let mut answers = Vec::new();
    for w in writers {
        answers.extend(w.await.unwrap());
    }
    e.seen();
    let (mut ok, mut refused) = (0, 0);
    for (trace, status) in &answers {
        match status {
            200 => {
                ok += 1;
                assert!(e.has(trace), "{trace} was answered 200 and is not in the store");
            }
            _ => {
                refused += 1;
                assert!(!e.has(trace), "{trace} was answered 503 and is in the store");
            }
        }
    }
    assert_eq!(e.store.trace_count(), ok as u64, "the store holds other traces than the writes answered 200");
    eprintln!("writes: {} answered 200, {} answered 503", ok, refused);
    assert!(ok > 0 && refused > 0, "the door never met a write ({ok} stored, {refused} refused): the test proves nothing");
    grpc_task.abort();
}

/// With keys and the door closed: a write with no key, or an unknown key, gets `401`, and the answer does not hold the
/// reason (only a caller with a key learns it); a write key gets the `503` with the reason.
#[tokio::test]
async fn a_request_with_no_valid_key_never_sees_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (write, line) = new_key("default", "read,write").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{line}\n")).unwrap();
    let keys = Arc::new(Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let e = env(Some(keys));
    let (channel, grpc_task) = grpc(&e.srv).await;
    let a = tid(0xa1);
    assert_eq!(send(&e.app, &channel, Write::TracesProtobuf, &a, "", Some(&write)).await.status, 200);
    e.door.close(REASON);
    let unknown = new_key("default", "read,write").unwrap().0; // a real key, not in the file
    for (i, kind) in WRITES.iter().enumerate() {
        let trace = tid(0x100 + i as u64);
        for key in [None, Some(unknown.as_str())] {
            let ans = send(&e.app, &channel, *kind, &trace, &a, key).await;
            assert_eq!(ans.status, 401, "{kind:?} {key:?}: {ans:?}");
            assert!(!ans.message.contains(REASON) && !ans.message.contains("WRITES_CLOSED"), "{kind:?}: a request with no valid key saw the reason: {ans:?}");
        }
        let ans = send(&e.app, &channel, *kind, &trace, &a, Some(&write)).await;
        assert!(ans.status == 503 && ans.message.contains(REASON), "{kind:?}: {ans:?}");
    }
    // The storage route needs a read key too.
    let (status, _, body) = call(&e.app, "GET", "/v1/storage", &[], Vec::new()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!String::from_utf8_lossy(&body).contains(REASON));
    let bearer = format!("Bearer {write}");
    let (_, _, body) = call(&e.app, "GET", "/v1/storage", &[("authorization", &bearer)], Vec::new()).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["writeDoor"]["reason"], REASON);
    e.seen();
    assert_eq!(e.store.span_count(), 1, "a write was stored while the door was closed");
    grpc_task.abort();
}

/// A fenced uploader comes first: with the door closed too, a write gets the uploader's text, not the door's.
#[tokio::test]
async fn a_fenced_uploader_keeps_its_text_with_the_door_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let fenced = "fenced: another writer took the store (epoch 7); this writer takes no writes";
    let status = Arc::new(magpie_s3::Status::default());
    *status.fenced.lock().unwrap() = Some(fenced.into());
    let door = WriteDoor::new();
    door.close(REASON);
    let srv = Server::new(store.clone(), 16 << 20).with_s3_writer(status).with_write_door(door);
    let app = srv.http();
    let (channel, grpc_task) = grpc(&srv).await;
    for (i, kind) in WRITES.iter().enumerate() {
        let ans = send(&app, &channel, *kind, &tid(0x100 + i as u64), &tid(1), None).await;
        assert_eq!(ans.status, 503, "{kind:?}: {ans:?}");
        assert!(ans.message.contains(fenced) && !ans.message.contains(REASON), "{kind:?}: not the uploader's text: {ans:?}");
    }
    grpc_task.abort();
}

/// A server with no door: `/v1/storage` has no `writeDoor`, as before.
#[tokio::test]
async fn a_server_with_no_door_is_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let app = Server::new(store, 16 << 20).http();
    let (_, _, body) = call(&app, "GET", "/v1/storage", &[], Vec::new()).await;
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert!(v.get("writeDoor").is_none(), "{v}");
    assert_eq!(v["mode"], "local");
}
