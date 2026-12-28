//! GenAI events sent as OTLP logs (ANU-97): the text of a model call that an instrumentation sends as log events is
//! stored as a record in the trace of the call (kind `gen_ai.events`, a child of the call's span), found by a search,
//! masked like any span; a `gen_ai.evaluation.result` is a score. The bodies have the shapes that
//! `opentelemetry-instrumentation-openai-v2` 2.4b0 sends (read in its source, `utils.py` and
//! `opentelemetry-util-genai` 1.3b0 `_inference_invocation.py`; the runs of the real packages, 2.3b0 and 2.4b0 with
//! util-genai 1.1b0, are `tests/sdk.rs`).
//! Before ANU-97 each of these tests failed: the server answered every log record as rejected and stored nothing.

// The OTLP/JSON bodies are deep `json!` literals.
#![recursion_limit = "256"]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, MaskPolicy, MaskRule, Options, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::logs::v1::{ExportLogsServiceRequest, ExportLogsServiceResponse};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, InstrumentationScope, KeyValue, KeyValueList};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

const T0: u64 = 1_765_000_000_000_000_000;
const TRACE: [u8; 16] = [0x4a; 16];
const CALL: [u8; 8] = [0x11; 8];

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn s(v: &str) -> Option<AnyValue> {
    Some(AnyValue { value: Some(Av::StringValue(v.into())) })
}

fn kv(k: &str, v: Option<AnyValue>) -> KeyValue {
    KeyValue { key: k.into(), value: v, ..Default::default() }
}

fn map(kvs: Vec<KeyValue>) -> Option<AnyValue> {
    Some(AnyValue { value: Some(Av::KvlistValue(KeyValueList { values: kvs })) })
}

/// The model call's span, as the instrumentation sends it with content capture on events: no text on it.
fn call_span() -> ExportTraceServiceRequest {
    let span = Span {
        trace_id: TRACE.to_vec(),
        span_id: CALL.to_vec(),
        name: "chat gpt-4o-mini".into(),
        kind: 3,
        start_time_unix_nano: T0,
        end_time_unix_nano: T0 + 900_000_000,
        attributes: vec![
            kv("gen_ai.operation.name", s("chat")),
            kv("gen_ai.system", s("openai")),
            kv("gen_ai.request.model", s("gpt-4o-mini")),
            kv("gen_ai.usage.input_tokens", Some(AnyValue { value: Some(Av::IntValue(11)) })),
            kv("gen_ai.usage.output_tokens", Some(AnyValue { value: Some(Av::IntValue(7)) })),
        ],
        ..Default::default()
    };
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource { attributes: vec![kv("service.name", s("parcel-bot"))], ..Default::default() }),
            scope_spans: vec![ScopeSpans { spans: vec![span], ..Default::default() }],
            ..Default::default()
        }],
    }
}

/// One log record of the default conventions (semconv 1.30): the event name, `gen_ai.system`, the message in the
/// body, the span context of the call. The SDK sets no `time_unix_nano`, only the observed time.
fn record(name: &str, body: Option<AnyValue>, dt: u64) -> LogRecord {
    LogRecord { observed_time_unix_nano: T0 + dt, event_name: name.into(), attributes: vec![kv("gen_ai.system", s("openai"))], body, trace_id: TRACE.to_vec(), span_id: CALL.to_vec(), ..Default::default() }
}

fn logs(records: Vec<LogRecord>) -> ExportLogsServiceRequest {
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(Resource { attributes: vec![kv("service.name", s("parcel-bot"))], ..Default::default() }),
            scope_logs: vec![ScopeLogs { scope: Some(InstrumentationScope { name: "opentelemetry.instrumentation.openai_v2".into(), ..Default::default() }), log_records: records, ..Default::default() }],
            ..Default::default()
        }],
    }
}

/// A chat as the default conventions send it: a system and a user message, then the choice.
fn chat_events(prompt: &str, answer: &str) -> Vec<LogRecord> {
    vec![
        record("gen_ai.system.message", map(vec![kv("content", s("Answer in one line."))]), 1_000),
        record("gen_ai.user.message", map(vec![kv("content", s(prompt))]), 2_000),
        record(
            "gen_ai.choice",
            map(vec![kv("index", Some(AnyValue { value: Some(Av::IntValue(0)) })), kv("finish_reason", s("stop")), kv("message", map(vec![kv("role", s("assistant")), kv("content", s(answer))]))]),
            800_000_000,
        ),
    ]
}

struct Env {
    store: Arc<Store>,
    app: Router,
    _dir: tempfile::TempDir,
}

fn env(mask: Option<MaskPolicy>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), Options { durability: Durability::None, commit_interval: None, mask, ..Options::default() }).unwrap());
    let app = Server::new(store.clone(), 16 << 20).http();
    Env { store, app, _dir: dir }
}

async fn post(app: &Router, path: &str, ct: &str, body: Vec<u8>, auth: Option<&str>) -> (StatusCode, Vec<u8>) {
    let mut req = Request::post(path).header("content-type", ct).header("host", "127.0.0.1");
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
    let status = resp.status();
    (status, axum::body::to_bytes(resp.into_body(), 1 << 24).await.unwrap().to_vec())
}

async fn send_logs(app: &Router, req: &ExportLogsServiceRequest) -> ExportLogsServiceResponse {
    let (status, body) = post(app, "/v1/logs", "application/x-protobuf", req.encode_to_vec(), None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    ExportLogsServiceResponse::decode(&body[..]).unwrap()
}

async fn send_traces(app: &Router, req: &ExportTraceServiceRequest) {
    let (status, body) = post(app, "/v1/traces", "application/x-protobuf", req.encode_to_vec(), None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
}

async fn query(app: &Router, path: &str, body: Value) -> Value {
    let (status, out) = post(app, path, "application/json", body.to_string().into_bytes(), None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&out));
    serde_json::from_slice(&out).unwrap()
}

/// The spans that a search for `words` finds: (span id, kind).
async fn found(e: &Env, words: &str) -> Vec<(String, String)> {
    e.store.commit().unwrap();
    e.store.refresh().unwrap();
    let r = query(&e.app, "/v1/search", json!({"filter": {"text": {"words": words}}, "limit": 10})).await;
    let mut out = Vec::new();
    for hit in r["spans"].as_array().unwrap() {
        let id = hit["spanId"].as_str().unwrap().to_owned();
        let span = get(&e.app, &format!("/v1/traces/{}/spans/{id}", hit["traceId"].as_str().unwrap())).await;
        out.push((id, span["kind"].as_str().unwrap().to_owned()));
    }
    out
}

async fn get(app: &Router, path: &str) -> Value {
    let resp = app.clone().oneshot(Request::get(path).header("host", "127.0.0.1").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{path}");
    serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), 1 << 24).await.unwrap()).unwrap()
}

/// The events come before their span, after it, and after its commit: each time the prompt and the answer are found,
/// in a record under the span; the span keeps its tokens, and the trace's tokens are not counted twice.
#[tokio::test]
async fn the_text_of_log_events_is_found_in_any_order() {
    for order in ["logs first", "span first", "span committed first"] {
        let e = env(None);
        let events = logs(chat_events("where is parcel zq4471", "parcel zq4471 left the depot"));
        match order {
            "logs first" => {
                assert_eq!(send_logs(&e.app, &events).await.partial_success, None, "{order}: every record stored");
                send_traces(&e.app, &call_span()).await;
            }
            _ => {
                send_traces(&e.app, &call_span()).await;
                if order == "span committed first" {
                    e.store.commit().unwrap();
                }
                assert_eq!(send_logs(&e.app, &events).await.partial_success, None, "{order}");
            }
        }
        let hits = found(&e, "zq4471").await;
        assert_eq!(hits.len(), 1, "{order}: {hits:?}");
        assert_eq!(hits[0].1, "gen_ai.events", "{order}");
        let record = get(&e.app, &format!("/v1/traces/{}/spans/{}", hex(&TRACE), hits[0].0)).await;
        assert_eq!(record["parentSpanId"], hex(&CALL), "{order}");
        assert_eq!(record["input"], "system: Answer in one line.\nuser: where is parcel zq4471", "{order}");
        assert!(record["output"].as_str().unwrap().contains("parcel zq4471 left the depot"), "{order}: {record}");
        assert_eq!(record["service"], "parcel-bot");
        assert!(record.get("model").is_none_or(Value::is_null) && record.get("inputTokens").is_none_or(|v| v == 0), "{order}: {record}");
        // The call keeps its tokens, and the trace has 18 in all: the record adds none.
        let call = get(&e.app, &format!("/v1/traces/{}/spans/{}", hex(&TRACE), hex(&CALL))).await;
        assert_eq!((call["inputTokens"].as_u64(), call["model"].as_str()), (Some(11), Some("gpt-4o-mini")), "{order}");
        let sums = query(&e.app, "/v1/aggregate", json!({"filter": {"traceId": hex(&TRACE)}, "metrics": ["inputTokens", "outputTokens"]})).await;
        assert_eq!((sums["rows"][0]["sums"][0].as_u64(), sums["rows"][0]["sums"][1].as_u64()), (Some(11), Some(7)), "{order}: {sums}");
        // Leaving the records out counts the spans the app sent.
        let n = query(&e.app, "/v1/count", json!({"filter": {"traceId": hex(&TRACE), "not": {"kind": "gen_ai.events"}}})).await;
        assert_eq!(n["count"], 1, "{order}");
    }
}

/// An exporter sends a batch again after a failure: the record is replaced, never copied. Another batch for the same
/// span is a record of its own.
#[tokio::test]
async fn a_batch_sent_again_is_one_record() {
    let e = env(None);
    let events = logs(chat_events("refund ticket kx81", "refund approved"));
    for _ in 0..3 {
        send_logs(&e.app, &events).await;
        e.store.commit().unwrap();
    }
    assert_eq!(found(&e, "kx81").await.len(), 1);
    send_logs(&e.app, &logs(vec![record("gen_ai.user.message", map(vec![kv("content", s("kx81 follow up"))]), 5_000)])).await;
    assert_eq!(found(&e, "kx81").await.len(), 2);
}

/// The latest conventions (`gen_ai_latest_experimental`, `event_only`): one `gen_ai.client.inference.operation.details`
/// event with the messages as lists, over OTLP/JSON. Its usage attributes stay in the event and count no token.
#[tokio::test]
async fn the_latest_event_over_json_is_found() {
    let e = env(None);
    let body = json!({"resourceLogs": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "parcel-bot"}}]},
        "scopeLogs": [{"scope": {"name": "opentelemetry.instrumentation.openai_v2"}, "logRecords": [{
            "timeUnixNano": (T0 + 5).to_string(), "eventName": "gen_ai.client.inference.operation.details",
            "traceId": hex(&TRACE), "spanId": hex(&CALL), "severityNumber": 9,
            "attributes": [
                {"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}},
                {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "11"}},
                {"key": "gen_ai.input.messages", "value": {"arrayValue": {"values": [{"kvlistValue": {"values": [
                    {"key": "role", "value": {"stringValue": "user"}},
                    {"key": "parts", "value": {"arrayValue": {"values": [{"kvlistValue": {"values": [{"key": "type", "value": {"stringValue": "text"}}, {"key": "content", "value": {"stringValue": "track wv993"}}]}}]}}}]}}]}}},
                {"key": "gen_ai.output.messages", "value": {"arrayValue": {"values": [{"kvlistValue": {"values": [
                    {"key": "role", "value": {"stringValue": "assistant"}},
                    {"key": "parts", "value": {"arrayValue": {"values": [{"kvlistValue": {"values": [{"key": "type", "value": {"stringValue": "text"}}, {"key": "content", "value": {"stringValue": "wv993 is out for delivery"}}]}}]}}}]}}]}}}
            ]}, {"timeUnixNano": "1", "body": {"stringValue": "an app log"}}, {"eventName": "gen_ai.user.message", "traceId": "zz"}]}]}]});
    let (status, out) = post(&e.app, "/v1/logs", "application/json", body.to_string().into_bytes(), None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&out));
    let answer: Value = serde_json::from_slice(&out).unwrap();
    // The app log and the record with a bad trace id are refused; the event is stored.
    assert_eq!(answer["partialSuccess"]["rejectedLogRecords"], "2", "{answer}");
    let m = answer["partialSuccess"]["errorMessage"].as_str().unwrap();
    assert!(m.contains("Magpie stores traces only") && m.contains("logRecords[2].traceId is not hex"), "{m}");
    let hits = found(&e, "wv993").await;
    assert_eq!(hits.len(), 1);
    let r = get(&e.app, &format!("/v1/traces/{}/spans/{}", hex(&TRACE), hits[0].0)).await;
    assert_eq!((r["input"].as_str(), r["output"].as_str()), (Some("user: track wv993"), Some("assistant: wv993 is out for delivery")));
    assert!(r.get("inputTokens").is_none_or(|v| v == 0), "{r}");
}

/// Masking (D77) runs on the text of the events before it is stored: the address is not found, its mark is.
#[tokio::test]
async fn the_text_of_events_is_masked() {
    let e = env(Some(MaskPolicy { rules: vec![MaskRule::builtin("email")], ..Default::default() }));
    send_logs(&e.app, &logs(chat_events("mail ana.lopez@example.com about parcel mq20", "done"))).await;
    let hits = found(&e, "mq20").await;
    assert_eq!(hits.len(), 1);
    let r = get(&e.app, &format!("/v1/traces/{}/spans/{}", hex(&TRACE), hits[0].0)).await;
    let all = r.to_string();
    assert!(!all.contains("ana.lopez"), "the address is in the stored record: {all}");
    assert!(found(&e, "ana.lopez@example.com").await.is_empty());
}

/// `gen_ai.evaluation.result` on the call's span: a score of the trace and the span.
#[tokio::test]
async fn an_evaluation_event_is_a_score() {
    let e = env(None);
    let mut eval = record("gen_ai.evaluation.result", s("Evaluation result"), 3_000);
    eval.attributes = vec![
        kv("gen_ai.evaluation.name", s("Relevance")),
        kv("gen_ai.evaluation.score.value", Some(AnyValue { value: Some(Av::DoubleValue(0.75)) })),
        kv("gen_ai.evaluation.score.label", s("relevant")),
        kv("gen_ai.evaluation.explanation", s("on topic")),
    ];
    let mut no_trace = eval.clone();
    no_trace.trace_id.clear();
    let answer = send_logs(&e.app, &logs(vec![eval, no_trace])).await;
    let p = answer.partial_success.unwrap();
    assert_eq!(p.rejected_log_records, 1);
    assert!(p.error_message.contains("gen_ai.evaluation.result with no traceId"), "{}", p.error_message);
    send_traces(&e.app, &call_span()).await;
    e.store.commit().unwrap();
    e.store.refresh().unwrap();
    let scores = get(&e.app, &format!("/v1/traces/{}/scores", hex(&TRACE))).await;
    let sc = &scores["scores"][0];
    assert_eq!((sc["name"].as_str(), sc["value"].as_f64(), sc["label"].as_str(), sc["comment"].as_str()), (Some("Relevance"), Some(0.75), Some("relevant"), Some("on topic")), "{scores}");
    assert_eq!(sc["spanId"], hex(&CALL));
}

/// An evaluation whose score has a key that is too long for the index is refused alone, with its reason: the chat event and
/// the good evaluation of the same request are stored.
#[tokio::test]
async fn an_evaluation_with_a_name_too_long_is_refused_alone() {
    let e = env(None);
    let eval = |name: String| {
        let mut r = record("gen_ai.evaluation.result", s("Evaluation result"), 3_000);
        r.attributes = vec![kv("gen_ai.evaluation.name", s(&name)), kv("gen_ai.evaluation.score.value", Some(AnyValue { value: Some(Av::DoubleValue(0.5)) }))];
        r
    };
    let mut records = chat_events("where is parcel kx7719", "on its way");
    records.extend([eval("n".repeat(65_531)), eval("Relevance".into())]);
    let p = send_logs(&e.app, &logs(records)).await.partial_success.unwrap();
    assert_eq!(p.rejected_log_records, 1, "{}", p.error_message);
    assert!(p.error_message.contains("longer than 65530 bytes together") && !p.error_message.contains("nnnn"), "{}", p.error_message);
    assert_eq!(found(&e, "kx7719").await.len(), 1);
    let scores = get(&e.app, &format!("/v1/traces/{}/scores", hex(&TRACE))).await;
    assert_eq!(scores["scores"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Relevance"]);
}

/// Logs that are not GenAI events are still refused and stored nowhere; with keys, a write key's tenant gets the
/// record, a read key is a 403, no key a 401.
#[tokio::test]
async fn keys_hold_and_other_logs_are_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (w, wl) = new_key("default", "write").unwrap();
    let (r, rl) = new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{wl}\n{rl}\n")).unwrap();
    let keys = Arc::new(Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let store = Arc::new(Store::open(dir.path().join("s"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let srv = Server::new(store.clone(), 16 << 20).with_keys(keys);
    let app = srv.http();
    let body = logs(chat_events("gate lp55", "ok")).encode_to_vec();
    assert_eq!(post(&app, "/v1/logs", "application/x-protobuf", body.clone(), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(post(&app, "/v1/logs", "application/x-protobuf", body.clone(), Some(&format!("Bearer {r}"))).await.0, StatusCode::FORBIDDEN);
    // Basic is for the trace routes only.
    let basic = format!("Basic {}", b64(&format!("pk:{w}")));
    assert_eq!(post(&app, "/v1/logs", "application/x-protobuf", body.clone(), Some(&basic)).await.0, StatusCode::UNAUTHORIZED);
    let (status, _) = post(&app, "/v1/logs", "application/x-protobuf", body, Some(&format!("Bearer {w}"))).await;
    assert_eq!(status, StatusCode::OK);
    let mut plain = record("app.started", s("hello"), 1);
    plain.event_name.clear();
    let (status, out) = post(&app, "/v1/logs", "application/x-protobuf", logs(vec![plain]).encode_to_vec(), Some(&format!("Bearer {w}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ExportLogsServiceResponse::decode(&out[..]).unwrap().partial_success.unwrap().rejected_log_records, 1);
    store.commit().unwrap();
    store.refresh().unwrap();
    assert_eq!(store.span_count(), 1, "the one record of the GenAI events, nothing of the app log");
}

/// OTLP/gRPC: the same, through the door of the logs service (tonic decodes nothing of the client).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grpc_logs_are_stored_too() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let srv = Server::new(store.clone(), 16 << 20);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // As the binary serves it (`serve::grpc`), with the metrics and logs services behind their door.
    let router = srv.grpc_routes().prepare().into_axum_router();
    let (first, age) = (std::time::Duration::from_secs(30), std::time::Duration::from_secs(600));
    let server = tokio::spawn(async move {
        magpie_server::serve::grpc(magpie_server::serve::Capped::new(listener, 64), router, first, age, std::future::pending::<()>()).await;
    });
    let mut c = LogsServiceClient::connect(format!("http://127.0.0.1:{port}")).await.unwrap();
    let mut plain = record("app.started", s("hello"), 1);
    plain.event_name.clear();
    let mut events = chat_events("grpc parcel hb12", "on its way");
    events.push(plain);
    let answer = c.export(logs(events)).await.unwrap().into_inner();
    assert_eq!(answer.partial_success.map(|p| p.rejected_log_records), Some(1));
    store.commit().unwrap();
    store.refresh().unwrap();
    assert_eq!(store.span_count(), 1);
    server.abort();
}

fn b64(s: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
