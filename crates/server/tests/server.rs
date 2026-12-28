//! The server end to end in one process: OTLP in over HTTP (protobuf, JSON, gzip) and gRPC, then the JSON API.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse};
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{span::Event, ResourceSpans, ScopeSpans, Span, Status};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Env {
    store: Arc<Store>,
    srv: Server,
    app: Router,
    dir: PathBuf,
}

fn env(name: &str, max_body: usize) -> Env {
    let dir = std::env::temp_dir().join(format!("magpie-server-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // No write log and no commit timer: the test commits when it wants to read.
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(&dir, opts).unwrap());
    let srv = Server::new(store.clone(), max_body);
    Env { app: srv.http(), srv, store, dir }
}

impl Env {
    fn finish(self) {
        let Env { store, srv, app, dir } = self;
        drop((srv, app));
        Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn call(&self, req: Request<Body>) -> (StatusCode, Option<String>, Vec<u8>) {
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let ct = resp.headers().get("content-type").map(|v| v.to_str().unwrap().to_owned());
        let status = resp.status();
        (status, ct, axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::post(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
        let (status, _, body) = self.call(req).await;
        (status, serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into())))
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let (status, _, body) = self.call(Request::get(path).body(Body::empty()).unwrap()).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn otlp(&self, body: Vec<u8>, content_type: &str, gzip: bool) -> (StatusCode, Option<String>, Vec<u8>) {
        let mut req = Request::post("/v1/traces").header("content-type", content_type);
        if gzip {
            req = req.header("content-encoding", "gzip");
        }
        self.call(req.body(Body::from(if gzip { gz(&body) } else { body })).unwrap()).await
    }
}

fn gz(b: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(b).unwrap();
    e.finish().unwrap()
}

fn kv(k: &str, v: Av) -> KeyValue {
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(v) }), ..Default::default() }
}
fn s(k: &str, v: &str) -> KeyValue {
    kv(k, Av::StringValue(v.into()))
}
fn i(k: &str, v: i64) -> KeyValue {
    kv(k, Av::IntValue(v))
}

const T0: u64 = 1_764_000_000_000_000_000; // ns

fn span(trace: u8, id: u8, parent: Option<u8>, name: &str, at_ms: u64, attributes: Vec<KeyValue>) -> Span {
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        parent_span_id: parent.map(|p| vec![p; 8]).unwrap_or_default(),
        name: name.into(),
        kind: 3,
        start_time_unix_nano: T0 + at_ms * 1_000_000,
        end_time_unix_nano: T0 + (at_ms + 100) * 1_000_000,
        attributes,
        ..Default::default()
    }
}

fn messages(role: &str, text: &str) -> String {
    json!([{"role": role, "parts": [{"type": "text", "content": text}]}]).to_string()
}

/// A fake agent run: an agent span, two model calls with prompts, one tool call that fails.
fn agent_run(trace: u8) -> Vec<Span> {
    let chat = |id, at, prompt: &str, answer: &str, tin, tout| {
        span(
            trace,
            id,
            Some(1),
            "chat gpt-4o",
            at,
            vec![
                s("gen_ai.operation.name", "chat"),
                s("gen_ai.provider.name", "openai"),
                s("gen_ai.request.model", "gpt-4o"),
                i("gen_ai.usage.input_tokens", tin),
                i("gen_ai.usage.output_tokens", tout),
                s("gen_ai.input.messages", &messages("user", prompt)),
                s("gen_ai.output.messages", &messages("assistant", answer)),
            ],
        )
    };
    let mut tool = span(
        trace,
        4,
        Some(1),
        "execute_tool lookup_order",
        300,
        vec![s("gen_ai.operation.name", "execute_tool"), s("gen_ai.tool.name", "lookup_order"), s("gen_ai.tool.call.arguments", r#"{"order_id":"A-17"}"#)],
    );
    tool.status = Some(Status { code: 2, message: String::new() });
    tool.events = vec![Event {
        time_unix_nano: T0 + 350_000_000,
        name: "exception".into(),
        attributes: vec![s("exception.type", "TimeoutError"), s("exception.message", "orders API timed out")],
        ..Default::default()
    }];
    let mut agent = span(
        trace,
        1,
        None,
        "invoke_agent support",
        0,
        vec![
            s("gen_ai.operation.name", "invoke_agent"),
            s("gen_ai.agent.name", "support"),
            i("gen_ai.usage.input_tokens", 999), // the agent's total: not counted again
            s("user.id", "u-42"),
            s("gen_ai.conversation.id", "conv-1"),
        ],
    );
    agent.end_time_unix_nano = T0 + 5_000_000_000;
    vec![
        agent,
        chat(2, 100, "What is your refund policy for damaged parcels?", "Full refund within 30 days.", 100, 20),
        chat(3, 200, "Summarize the shipping delay\nfor order A-17", "It is two days late.", 150, 30),
        tool,
    ]
}

fn request(spans: Vec<Span>) -> ExportTraceServiceRequest {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![s("service.name", "support-bot"), s("deployment.environment.name", "test"), s("host.name", "box-1")],
                ..Default::default()
            }),
            scope_spans: vec![ScopeSpans { spans, ..Default::default() }],
            ..Default::default()
        }],
    }
}

fn hexid(b: u8, n: usize) -> String {
    format!("{b:02x}").repeat(n)
}

#[tokio::test]
async fn otlp_protobuf_then_every_query() {
    let e = env("proto", 16 << 20);
    let (status, ct, body) = e.otlp(request(agent_run(0x11)).encode_to_vec(), "application/x-protobuf", false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("application/x-protobuf"));
    assert_eq!(ExportTraceServiceResponse::decode(&body[..]).unwrap().partial_success, None);
    e.store.commit().unwrap();
    let tid = hexid(0x11, 16);

    // a word from a prompt; a word after a line break in a prompt
    let (status, r) = e.post("/v1/search", json!({"filter": {"text": {"words": "refund"}}})).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["spans"], json!([{"traceId": tid, "spanId": hexid(2, 8), "startedAt": 1_764_000_000_100i64, "startedAtIso": "2025-11-24T16:00:00.100Z"}]));
    let (_, r) = e.post("/v1/search", json!({"filter": {"text": {"phrase": "for order A-17"}}, "sort": "oldest", "limit": 5})).await;
    assert_eq!(r["spans"][0]["spanId"], hexid(3, 8));

    let (_, r) = e.post("/v1/count", json!({"filter": {"kind": "tool_call", "hasError": true}})).await;
    assert_eq!(r, json!({"count": 1}));
    let (_, r) = e.post("/v1/count", json!({"filter": {"service": "support-bot", "environment": "test", "attributes": {"gen_ai\\.tool\\.name": "lookup_order"}}})).await;
    assert_eq!(r, json!({"count": 1}), "flat OTel keys: escaped dots still work");
    let (_, r) = e.post("/v1/count", json!({"filter": {"attributes": [["gen_ai\\.provider\\.name", "openai"]]}})).await;
    assert_eq!(r, json!({"count": 2}));
    let (_, r) = e.post("/v1/count", json!({"filter": {"attributes": {"resource.host\\.name": "box-1"}}})).await;
    assert_eq!(r, json!({"count": 4}), "resource attributes are under resource");
    // A dot in a key is a path step (core expand_dots): the plain path works too.
    let (_, r) = e.post("/v1/count", json!({"filter": {"attributes": {"gen_ai.tool.name": "lookup_order"}}})).await;
    assert_eq!(r, json!({"count": 1}), "flat OTel keys: plain dotted path");
    let (_, r) = e.post("/v1/count", json!({"filter": {"attributes": {"resource.host.name": "box-1"}}})).await;
    assert_eq!(r, json!({"count": 4}));
    let (_, r) = e.post("/v1/count", json!({})).await;
    assert_eq!(r, json!({"count": 4}));

    // the cross-span query: a trace with a failed tool call and a gpt-4o call
    let q = json!({"filter": {"userId": "u-42", "sessionId": "conv-1"}, "anySpan": [{"kind": "tool_call", "hasError": true}, {"model": "gpt-4o"}]});
    let (status, r) = e.post("/v1/traces/find", q).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["count"], 1);
    let t = &r["traces"][0];
    assert_eq!((t["traceId"].as_str(), t["rootSpanId"].as_str()), (Some(tid.as_str()), Some(hexid(1, 8).as_str())));
    assert_eq!((&t["spanCount"], &t["errorCount"], &t["inputTokens"], &t["outputTokens"]), (&json!(4), &json!(1), &json!(250), &json!(50)));
    assert_eq!((&t["name"], &t["startedAt"], &t["endedAt"]), (&json!("invoke_agent support"), &json!(1_764_000_000_000i64), &json!(1_764_000_005_000i64)));

    let (status, r) = e.post("/v1/aggregate", json!({"groupBy": {"field": "kind"}, "metrics": ["inputTokens", "totalTokens"]})).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(
        r["rows"],
        json!([
            {"key": "agent_run", "count": 1, "sums": [0, 0]},
            {"key": "model_generation", "count": 2, "sums": [250, 300]},
            {"key": "tool_call", "count": 1, "sums": [0, 0]},
        ])
    );
    let (_, r) = e.post("/v1/aggregate", json!({"groupBy": {"time": {"bucketMs": 1000}}, "metrics": ["durationMs"], "filter": {"from": 1_764_000_000_000i64}})).await;
    assert_eq!(r["rows"], json!([{"key": 1_764_000_000_000i64, "count": 4, "sums": [5300]}]));
    let (_, r) = e.post("/v1/aggregate", json!({})).await;
    assert_eq!(r["rows"], json!([{"key": null, "count": 4, "sums": []}]));

    let (status, r) = e.get(&format!("/v1/traces/{tid}")).await;
    assert_eq!(status, StatusCode::OK);
    let spans = r["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 4);
    let tool = &spans[3];
    assert_eq!((&tool["kind"], &tool["status"], &tool["error"]), (&json!("tool_call"), &json!("error"), &json!("TimeoutError: orders API timed out")));
    assert_eq!((&tool["parentSpanId"], &tool["service"], &tool["environment"]), (&json!(hexid(1, 8)), &json!("support-bot"), &json!("test")));
    assert_eq!(tool["events"][0]["name"], "exception");
    assert_eq!(spans[2]["input"], "user: Summarize the shipping delay\nfor order A-17");
    assert_eq!((&spans[1]["model"], &spans[1]["inputTokens"], &spans[1]["output"]), (&json!("gpt-4o"), &json!(100), &json!("assistant: Full refund within 30 days.")));

    // scores, then a trace query on them
    let (status, r) = e.post("/v1/scores", json!({"scores": [{"traceId": tid, "name": "helpful", "value": 0.0, "source": "human"}]})).await;
    assert_eq!((status, r), (StatusCode::OK, json!({"written": 1})));
    e.store.commit().unwrap();
    let (_, r) = e.get(&format!("/v1/traces/{tid}/scores")).await;
    assert_eq!((&r["scores"][0]["name"], &r["scores"][0]["source"]), (&json!("helpful"), &json!("human")));
    assert!(r["scores"][0]["at"].as_i64().unwrap() > 1_700_000_000_000, "at defaults to now");
    let (_, r) = e.post("/v1/traces/find", json!({"anyScore": [{"name": "helpful", "max": 0.5}], "limit": 0})).await;
    assert_eq!((&r["count"], &r["traces"]), (&json!(1), &json!([])));

    let (status, r) = e.get("/v1/traces/00000000000000000000000000000001").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{r}");
    let (status, _, body) = e.call(Request::get("/healthz").body(Body::empty()).unwrap()).await;
    assert_eq!((status, body), (StatusCode::OK, b"ok\n".to_vec()));
    e.finish();
}

#[tokio::test]
async fn otlp_json_gzip_partial_success_and_retry() {
    let e = env("json", 16 << 20);
    // OTLP/JSON as the spec writes it: hex ids, 64-bit numbers as strings, enums as numbers.
    let body = json!({"resourceSpans": [{
        "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "json-app"}}]},
        "scopeSpans": [{"scope": {"name": "manual"}, "spans": [
            {"traceId": hexid(0x22, 16), "spanId": hexid(5, 8), "parentSpanId": "", "name": "chat claude", "kind": 3,
             "startTimeUnixNano": "1764000000000000000", "endTimeUnixNano": "1764000000250000000",
             "attributes": [
                {"key": "gen_ai.operation.name", "value": {"stringValue": "chat"}},
                {"key": "gen_ai.usage.input_tokens", "value": {"intValue": "42"}},
                {"key": "gen_ai.prompt", "value": {"stringValue": "Where is the warehouse in Lisbon?"}},
                {"key": "temperature", "value": {"doubleValue": 0.2}}],
             "status": {}, "unknownFieldsAreIgnored": true},
            {"traceId": "abcd", "spanId": hexid(6, 8), "name": "bad ids", "startTimeUnixNano": "1"}
        ]}]
    }]})
    .to_string()
    .into_bytes();
    for _ in 0..2 {
        let (status, ct, resp) = e.otlp(body.clone(), "application/json; charset=utf-8", true).await;
        assert_eq!((status, ct.as_deref()), (StatusCode::OK, Some("application/json")));
        let resp: Value = serde_json::from_slice(&resp).unwrap();
        assert_eq!(resp["partialSuccess"]["rejectedSpans"], "1");
        assert!(resp["partialSuccess"]["errorMessage"].as_str().unwrap().contains("traceId"), "{resp}");
    }
    e.store.commit().unwrap();
    assert_eq!(e.store.span_count(), 1, "sent twice, stored once (upsert)");
    let (_, r) = e.post("/v1/search", json!({"filter": {"text": {"words": "lisbon warehouse"}, "service": "json-app"}})).await;
    assert_eq!(r["spans"][0]["spanId"], hexid(5, 8));
    let (_, r) = e.get(&format!("/v1/traces/{}", hexid(0x22, 16))).await;
    let sp = &r["spans"][0];
    assert_eq!((&sp["inputTokens"], &sp["attributes"]["temperature"], &sp["attributes"]["otel.scope.name"]), (&json!(42), &json!(0.2), &json!("manual")));
    e.finish();
}

#[tokio::test]
async fn otlp_grpc_with_gzip() {
    let e = env("grpc", 16 << 20);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(e.srv.grpc())
            .serve_with_incoming_shutdown(tonic::transport::server::TcpIncoming::from(listener), async {
                let _ = stopped.await;
            }),
    );
    let mut client = TraceServiceClient::connect(format!("http://{addr}")).await.unwrap().send_compressed(tonic::codec::CompressionEncoding::Gzip);

    let resp = client.export(request(agent_run(0x33))).await.unwrap().into_inner();
    assert_eq!(resp.partial_success, None);
    let mut bad = span(0x33, 9, None, "late", 0, vec![]);
    bad.end_time_unix_nano = 1; // ends before it starts
    let resp = client.export(request(vec![bad])).await.unwrap().into_inner();
    let p = resp.partial_success.unwrap();
    assert_eq!(p.rejected_spans, 1);
    assert!(p.error_message.contains("before"), "{}", p.error_message);

    e.store.commit().unwrap();
    let (_, r) = e.post("/v1/traces/find", json!({"anySpan": [{"text": {"words": "damaged parcels"}}]})).await;
    assert_eq!(r["traces"][0]["traceId"], hexid(0x33, 16));
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    e.finish();
}

#[tokio::test]
async fn bad_input_gets_an_error_not_a_crash() {
    let e = env("bad", 4096);
    // OTLP: not protobuf, not JSON, not gzip, unknown type and encoding, too big before and after gzip
    let (status, ct, body) = e.otlp(b"\xff\xff\xff garbage".to_vec(), "application/x-protobuf", false).await;
    assert_eq!((status, ct.as_deref()), (StatusCode::BAD_REQUEST, Some("application/x-protobuf")));
    #[derive(prost::Message)]
    struct RpcStatus {
        #[prost(int32, tag = "1")]
        code: i32,
        #[prost(string, tag = "2")]
        message: String,
    }
    let st = RpcStatus::decode(&body[..]).unwrap();
    assert_eq!(st.code, 3);
    assert!(st.message.contains("protobuf"), "{}", st.message);
    let (status, _, body) = e.otlp(b"{\"resourceSpans\": 7}".to_vec(), "application/json", false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], 3);
    let req = Request::post("/v1/traces").header("content-type", "application/json").header("content-encoding", "gzip").body(Body::from("not gzip")).unwrap();
    assert_eq!(e.call(req).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(e.otlp(vec![], "text/plain", false).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let req = Request::post("/v1/traces").header("content-type", "application/json").header("content-encoding", "br").body(Body::from("{}")).unwrap();
    assert_eq!(e.call(req).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(e.otlp(vec![b' '; 5000], "application/json", false).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _, body) = e.otlp(vec![b' '; 1 << 20], "application/json", true).await; // 1 MB of spaces, ~1 KB gzipped
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{}", String::from_utf8_lossy(&body));
    // an empty export is fine
    assert_eq!(e.otlp(b"{}".to_vec(), "application/json", false).await.0, StatusCode::OK);

    // query API: every mistake is a 400 with a message
    for (path, body) in [
        ("/v1/search", json!({"filter": {"userID": "x"}})),
        // A plain text is the short form of {"words": ..} (ANU-100, tests/natural.rs); a number is not a text.
        ("/v1/search", json!({"filter": {"text": 5}})),
        ("/v1/search", json!({"filter": {"text": {"words": "!!!"}}})),
        ("/v1/search", json!({"limit": 1_000_000})),
        ("/v1/search", json!({"sort": "random"})),
        ("/v1/count", json!({"filter": {"attributes": {"a": [1, 2]}}})),
        ("/v1/traces/find", json!({"anySpan": {"kind": "x"}})),
        ("/v1/traces/find", json!({"anyScore": [{"min": 1}]})),
        ("/v1/aggregate", json!({"groupBy": {"time": {"bucketMs": 0}}})),
        ("/v1/aggregate", json!({"metrics": ["cost"]})),
        ("/v1/scores", json!({"scores": [{"traceId": "t", "name": "x"}]})),
        ("/v1/scores", json!({"scores": [{"traceId": "", "name": "x", "value": 1}]})),
    ] {
        let (status, r) = e.post(path, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body} -> {r}");
        assert!(r["error"].as_str().is_some_and(|m| !m.is_empty()), "{path} {body} -> {r}");
    }
    let req = Request::post("/v1/search").header("content-type", "application/json").body(Body::from("{not json")).unwrap();
    assert_eq!(e.call(req).await.0, StatusCode::BAD_REQUEST);
    e.finish();
}

#[tokio::test]
async fn store_that_cannot_write_gets_503() {
    let dir = std::env::temp_dir().join(format!("magpie-server-test-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Store::open(&dir, Options { durability: Durability::None, ..Options::default() }).unwrap().close().unwrap();
    let store = Arc::new(Store::open(&dir, Options { read_only: true, ..Options::default() }).unwrap());
    let e = Env { srv: Server::new(store.clone(), 1 << 20), app: Server::new(store.clone(), 1 << 20).http(), store, dir };
    let (status, _, body) = e.otlp(request(agent_run(0x44)).encode_to_vec(), "application/json", false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "protobuf sent as JSON: {}", String::from_utf8_lossy(&body));
    let body = serde_json::to_vec(&request(agent_run(0x44))).unwrap();
    let (status, _, resp) = e.otlp(body, "application/json", false).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(serde_json::from_slice::<Value>(&resp).unwrap()["code"], 14);
    e.finish();
}

/// The server is built with the feature `raw_value` of `serde_json` on (axum asks for it), and with it
/// `serde_json` reads an object whose first key is `$serde_json::private::RawValue` in its own way. A span that
/// comes with such a key, as an attribute and as an attribute of an event, must be stored and given back as it
/// came. Before, every read of the span gave it with no events at all (the stored events could not be read), and
/// a replay of the write log gave other attributes. The answers are compared as text: this test is built with
/// the same feature, so its own reader of `Value` would change them.
#[tokio::test]
async fn a_reserved_json_key_is_a_plain_key() {
    let e = env("reserved-key", 16 << 20);
    let key = "$serde_json::private::RawValue";
    let mut sp = span(0x21, 1, None, "chat", 0, vec![s(key, "1"), s("plain", "x")]);
    sp.events = vec![Event { name: "log".into(), time_unix_nano: T0, attributes: vec![s(key, "{\"a\":1}"), i("n", 2)], ..Default::default() }];
    let (status, _, _) = e.otlp(request(vec![sp]).encode_to_vec(), "application/x-protobuf", false).await;
    assert_eq!(status, StatusCode::OK);
    e.store.commit().unwrap();
    let (status, _, body) = e.call(Request::get(format!("/v1/traces/{}", hexid(0x21, 16))).body(Body::empty()).unwrap()).await;
    let text = String::from_utf8(body).unwrap();
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains(r#""$serde_json::private::RawValue":"1""#), "the attribute is not in the answer as it came: {text}");
    assert!(text.contains(r#""$serde_json::private::RawValue":"{\"a\":1}""#), "the attribute of the event is not in the answer as it came (are the events there at all?): {text}");
    let (_, _, body) = e.call(Request::post("/v1/count").header("content-type", "application/json").body(Body::from(r#"{"filter":{"attributes":{"$serde_json::private::RawValue":"1"}}}"#)).unwrap()).await;
    assert_eq!(String::from_utf8(body).unwrap().trim_end(), r#"{"count":1}"#);
    e.finish();
}

/// A score whose value is a JSON OBJECT is no score: 400. The server is built with the feature `raw_value` of
/// `serde_json` on (axum), and it read the body of `/v1/scores` into `serde_json::Value`s first: there the object
/// `{"$serde_json::private::RawValue": "0.5"}` became the number 0.5, and the score was stored. The same for a
/// label and for a field of the envelope.
#[tokio::test]
async fn a_score_whose_value_is_an_object_is_refused() {
    let e = env("score-object", 1 << 20);
    let post = |body: &'static str| Request::post("/v1/scores").header("content-type", "application/json").body(Body::from(body)).unwrap();
    for body in [
        r#"{"scores":[{"traceId":"t","name":"quality","value":{"$serde_json::private::RawValue":"0.5"},"at":1}]}"#,
        r#"{"scores":[{"traceId":"t","name":"quality","value":1,"label":{"$serde_json::private::RawValue":"\"x\""},"at":1}]}"#,
        r#"{"scores":[{"traceId":"t","name":"quality","value":1,"at":{"$serde_json::private::RawValue":"7"}}]}"#,
        r#"{"scores":{"$serde_json::private::RawValue":"[{\"traceId\":\"t\",\"name\":\"q\",\"value\":1,\"at\":1}]"}}"#,
        r#"{"scores":[{"$serde_json::private::RawValue":"{\"traceId\":\"t\",\"name\":\"q\",\"value\":1,\"at\":1}"}]}"#,
    ] {
        let (status, _, answer) = e.call(post(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} was taken: {}", String::from_utf8_lossy(&answer));
    }
    // A score as it must be is taken, and `at` may be left out or null.
    let (status, _, answer) = e.call(post(r#"{"scores":[{"traceId":"t","name":"quality","value":0.5,"at":1},{"traceId":"t","name":"later","value":1},{"traceId":"t","name":"null","value":1,"at":null}]}"#)).await;
    assert_eq!((status, String::from_utf8_lossy(&answer).trim_end()), (StatusCode::OK, r#"{"written":3}"#));
    e.store.commit().unwrap();
    assert_eq!(e.store.get_scores("t").unwrap().len(), 3, "a refused score was stored");
    e.finish();
}

/// A score whose key (target, name, source, author, eval id) is too long for the index: `POST /v1/scores` answers 400 with
/// the rule and none of the text, and nothing of the request is stored. The longest key that fits is replaced.
#[tokio::test]
async fn a_score_with_a_key_too_long_for_the_index_gets_400() {
    let e = env("long-score", 1 << 20);
    let post = |name: usize, value: f64| {
        let body = json!({"scores": [{"traceId": "t", "name": "ok", "value": value, "at": 1}, {"traceId": "t", "name": "n".repeat(name), "value": value, "at": 1}]});
        Request::post("/v1/scores").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
    };
    // The key: "t", the name, and three bytes between the four parts.
    let (status, _, answer) = e.call(post(65_527, 1.0)).await;
    let answer = String::from_utf8_lossy(&answer);
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(answer.contains("score: ids, name, source, author and eval id are longer than 65530 bytes together") && !answer.contains("nnnn"), "{answer}");
    e.store.commit().unwrap();
    assert_eq!(e.store.get_scores("t").unwrap().len(), 0, "a part of a refused request was stored");
    for value in [1.0, 2.0] {
        assert_eq!(e.call(post(65_526, value)).await.0, StatusCode::OK);
        e.store.commit().unwrap();
    }
    assert_eq!(e.store.get_scores("t").unwrap().iter().map(|s| s.value).collect::<Vec<_>>(), [2.0, 2.0]);
    e.finish();
}

/// A value that is nested very deep, through the server: 400, never a store that cannot read its log. The store
/// refuses `attributes` and `events` deeper than 64 levels (`InvalidSpan`, which is 400 here as every span that
/// the store refuses). An OTLP body cannot bring so deep a value: the protobuf reader stops at 100 levels of its
/// own (a list in a list is two), so a body with 70 lists in each other is refused before the store sees it. 40
/// lists are a span that is stored.
#[tokio::test]
async fn a_value_nested_too_deep_gets_400() {
    use opentelemetry_proto::tonic::common::v1::ArrayValue;
    let e = env("deep-span", 16 << 20);
    let lists = |n: usize| (0..n).fold(Av::IntValue(7), |v, _| Av::ArrayValue(ArrayValue { values: vec![AnyValue { value: Some(v) }] }));
    let (status, _, _) = e.otlp(request(vec![span(0x31, 1, None, "deep", 0, vec![kv("k", lists(70))])]).encode_to_vec(), "application/x-protobuf", false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = e.otlp(request(vec![span(0x32, 1, None, "fits", 0, vec![kv("k", lists(40))])]).encode_to_vec(), "application/x-protobuf", false).await;
    assert_eq!(status, StatusCode::OK);
    // The same in OTLP/JSON: a list in a list is three levels of JSON there, and the reader of JSON stops at 128.
    let json_lists = |n: usize| (0..n).fold(json!({"intValue": "7"}), |v, _| json!({"arrayValue": {"values": [v]}}));
    let body = |trace: u8, n: usize| {
        let mut req = serde_json::to_value(request(vec![span(trace, 1, None, "json", 0, vec![])])).unwrap();
        req["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["attributes"] = json!([{"key": "k", "value": json_lists(n)}]);
        req.to_string().into_bytes()
    };
    let (status, _, _) = e.otlp(body(0x33, 65), "application/json", false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "65 lists in OTLP/JSON");
    let (status, _, answer) = e.otlp(body(0x34, 30), "application/json", false).await;
    assert_eq!(status, StatusCode::OK, "30 lists in OTLP/JSON: {}", String::from_utf8_lossy(&answer));
    e.store.commit().unwrap();
    assert_eq!((e.store.get_trace(&hexid(0x31, 16)).unwrap().len(), e.store.get_trace(&hexid(0x32, 16)).unwrap().len()), (0, 1));
    e.finish();
}

/// The depth rule of a filter through the server, for a query and for a delete: 33 levels are a 400 with the
/// reason of the store; a text deeper than the reader of JSON reads (128 levels) is a 400 with the reason of the
/// reader; 32 levels are answered.
#[tokio::test]
async fn a_filter_nested_too_deep_gets_400() {
    let e = env("deep-filter", 1 << 20);
    let nots = |n: usize| format!("{}{{\"userId\":\"u\"}}{}", "{\"not\":".repeat(n), "}".repeat(n));
    let ands = |n: usize| format!("{}{{\"userId\":\"u\"}}{}", "{\"and\":[".repeat(n), "]}".repeat(n));
    let post = |path: &'static str, body: String| Request::post(path).header("content-type", "application/json").body(Body::from(body)).unwrap();
    let answer = |r: (StatusCode, Option<String>, Vec<u8>)| (r.0, String::from_utf8_lossy(&r.2).to_string());
    for (path, body, status, reason) in [
        ("/v1/count", format!(r#"{{"filter":{}}}"#, nots(32)), StatusCode::OK, "count"),
        ("/v1/count", format!(r#"{{"filter":{}}}"#, nots(33)), StatusCode::BAD_REQUEST, "the filter is nested deeper than 32 levels"),
        ("/v1/count", format!(r#"{{"filter":{}}}"#, nots(64)), StatusCode::BAD_REQUEST, "the filter is nested deeper than 32 levels"),
        ("/v1/count", format!(r#"{{"filter":{}}}"#, nots(200)), StatusCode::BAD_REQUEST, "recursion limit exceeded"),
        ("/v1/traces/find", format!(r#"{{"filter":{}}}"#, nots(32)), StatusCode::OK, "count"),
        ("/v1/traces/find", format!(r#"{{"filter":{}}}"#, nots(33)), StatusCode::BAD_REQUEST, "the filter is nested deeper than 32 levels"),
        ("/v1/traces/find", format!(r#"{{"filter":{}}}"#, ands(32)), StatusCode::OK, "count"),
        ("/v1/traces/find", format!(r#"{{"filter":{}}}"#, ands(33)), StatusCode::BAD_REQUEST, "the filter is nested deeper than 32 levels"),
        ("/v1/traces/delete", format!(r#"{{"filter":{}}}"#, nots(33)), StatusCode::BAD_REQUEST, "delete: the filter is nested deeper than 32 levels"),
        ("/v1/traces/delete", format!(r#"{{"filter":{}}}"#, ands(33)), StatusCode::BAD_REQUEST, "delete: the filter is nested deeper than 32 levels"),
        ("/v1/traces/delete", format!(r#"{{"filter":{}}}"#, ands(100)), StatusCode::BAD_REQUEST, "recursion limit exceeded"),
        ("/v1/traces/delete", format!(r#"{{"filter":{}}}"#, ands(32)), StatusCode::OK, "tracesDeleted"),
        ("/v1/traces/delete", format!(r#"{{"filter":{}}}"#, nots(32)), StatusCode::OK, "tracesDeleted"),
    ] {
        let (got, text) = answer(e.call(post(path, body)).await);
        assert_eq!(got, status, "{path}: {text}");
        assert!(text.contains(reason), "{path}: {text}");
    }
    e.finish();
}

/// One span of OTLP/JSON as text. `trace` and `start` are JSON values (a text with its quotes); `extra` is more
/// fields; `attrs` the items of its attributes.
fn json_span(trace: &str, id: usize, start: &str, extra: &str, attrs: &str) -> String {
    format!(r#"{{"traceId":{trace},"spanId":"{:016x}","name":"chat m","kind":3,"startTimeUnixNano":{start}{extra},"attributes":[{attrs}]}}"#, id + 1)
}

/// A request of 21 spans of one trace, each with the word `word` in its output: `odd(i)` is the text of span `i`
/// when it gives one.
fn odd_batch(trace: u8, word: &str, odd: impl Fn(usize, &dyn Fn(&str, &str, &str, &str) -> String) -> Option<String>) -> Vec<u8> {
    let spans: Vec<String> = (0..21)
        .map(|i| {
            let tr = format!("\"{}\"", hexid(trace, 16));
            let start = format!("\"{}\"", T0 + i as u64 * 1_000_000);
            let word_attr = format!(r#"{{"key":"gen_ai.completion","value":{{"stringValue":"{word} {i}"}}}}"#);
            let build = |t: &str, s: &str, extra: &str, attrs: &str| {
                let t = if t.is_empty() { tr.as_str() } else { t };
                let s = if s.is_empty() { start.as_str() } else { s };
                let attrs = if attrs.is_empty() { word_attr.clone() } else { format!("{word_attr},{attrs}") };
                json_span(t, i, s, extra, &attrs)
            };
            odd(i, &build).unwrap_or_else(|| build("", "", "", ""))
        })
        .collect();
    format!(r#"{{"resourceSpans":[{{"resource":{{"attributes":[{{"key":"service.name","value":{{"stringValue":"odd"}}}}]}},"scopeSpans":[{{"scope":{{"name":"t"}},"spans":[{}]}}]}}]}}"#, spans.join(",")).into_bytes()
}

/// One odd value in an OTLP/JSON request touches only its own span (user review F1). Before, each of these was a
/// `400` for the WHOLE request, and OTLP clients do not send a `400` again: the real JS `http/json` exporter lost
/// all 21 spans of a batch with one text cut inside an emoji, while its protobuf exporter stored all 21. Now: a
/// lone UTF-16 surrogate is U+FFFD and the answer counts it; `"NaN"`, `"Infinity"`, `"-Infinity"` and a number as a
/// text are the double (the proto3 JSON mapping; stored as protobuf stores it); a value that is wrong for its field
/// (an id that is not hex, a time that is no 64-bit count of nanoseconds, ...) refuses that one span, and the
/// answer names the span and the field, never the value.
#[tokio::test]
async fn one_odd_value_in_otlp_json_touches_only_its_span() {
    let e = env("odd-json", 16 << 20);
    let ee = &e;
    let send = |body: Vec<u8>| async move { ee.otlp(body, "application/json", false).await };
    let words = |w: &str| json!({"filter": {"text": {"words": w}}});
    let answer = |r: &(StatusCode, Option<String>, Vec<u8>)| String::from_utf8_lossy(&r.2).into_owned();

    // (a) Texts cut inside an emoji, as JSON.stringify writes them: lone halves become U+FFFD and are counted; a
    // whole pair stays.
    let body = odd_batch(0x61, "surrogate", |i, b| match i {
        7 => Some(b("", "", "", r#"{"key":"gen_ai.prompt","value":{"stringValue":"Your parcel is on its way now \ud83d"}}"#)),
        8 => Some(b("", "", r#","status":{"code":2,"message":"cut \ude00"}"#, r#"{"key":"emoji","value":{"stringValue":"\ud83d\ude00"}}"#)),
        _ => None,
    });
    let r = send(body).await;
    assert_eq!(r.0, StatusCode::OK, "{}", answer(&r));
    let resp: Value = serde_json::from_slice(&r.2).unwrap();
    assert_eq!(resp["partialSuccess"]["rejectedSpans"], "0", "{resp}");
    let msg = resp["partialSuccess"]["errorMessage"].as_str().unwrap();
    assert!(msg.contains("2 characters") && msg.contains("U+FFFD"), "{msg}");
    e.store.commit().unwrap();
    assert_eq!(e.post("/v1/count", words("surrogate")).await.1["count"], 21);
    let (_, t) = e.get(&format!("/v1/traces/{}", hexid(0x61, 16))).await;
    let by_id = |id: usize| t["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == format!("{id:016x}")).unwrap().clone();
    assert_eq!(by_id(8)["input"], "Your parcel is on its way now \u{FFFD}");
    assert_eq!((&by_id(9)["error"], &by_id(9)["attributes"]["emoji"]), (&json!("cut \u{FFFD}"), &json!("\u{1F600}")));

    // (b) The doubles that JSON has no number for, as the proto3 JSON mapping writes them (the Go Collector
    // writes NaN so), and a number as a text: stored as the same span over protobuf is stored.
    let doubles = r#"{"key":"cache.hit_ratio","value":{"doubleValue":"NaN"}},{"key":"x.inf","value":{"doubleValue":"Infinity"}},{"key":"x.ninf","value":{"doubleValue":"-Infinity"}},{"key":"x.text","value":{"doubleValue":"0.25"}}"#;
    let r = send(odd_batch(0x62, "doubles", |i, b| (i == 7).then(|| b("", "", "", doubles)))).await;
    assert_eq!((r.0, answer(&r).as_str()), (StatusCode::OK, "{}"));
    let mut sp = span(0x63, 8, None, "chat m", 0, vec![kv("cache.hit_ratio", Av::DoubleValue(f64::NAN)), kv("x.inf", Av::DoubleValue(f64::INFINITY)), kv("x.ninf", Av::DoubleValue(f64::NEG_INFINITY)), kv("x.text", Av::DoubleValue(0.25))]);
    sp.end_time_unix_nano = 0;
    assert_eq!(e.otlp(request(vec![sp]).encode_to_vec(), "application/x-protobuf", false).await.0, StatusCode::OK);
    e.store.commit().unwrap();
    assert_eq!(e.post("/v1/count", words("doubles")).await.1["count"], 21);
    let attrs = |trace: u8, span_id: String| async move {
        let (_, t) = ee.get(&format!("/v1/traces/{}", hexid(trace, 16))).await;
        let s = t["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == span_id).unwrap().clone();
        ["cache.hit_ratio", "x.inf", "x.ninf", "x.text"].map(|k| s["attributes"][k].clone())
    };
    let (json_attrs, proto_attrs) = (attrs(0x62, format!("{:016x}", 8)).await, attrs(0x63, hexid(8, 8)).await);
    assert_eq!(json_attrs, [json!("NaN"), json!("Infinity"), json!("-Infinity"), json!(0.25)]);
    assert_eq!(json_attrs, proto_attrs, "the same as over protobuf");

    // (c) Ids and times that are wrong for their field, and other values of the wrong kind: that span is refused,
    // named by its number and its field; the other 20 spans are stored. The value is never in the answer.
    let cases: [(&str, &str, &str, &str, &str, &str); 13] = [
        // (trace, start, extra fields, attributes, the field named, the value that must not show)
        (r#""zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz""#, "", "", "", "traceId", "zzzz"),
        (r#""AQIDBAUGBwgJCgsMDQ4PEA==""#, "", "", "", "traceId", "AQID"), // a base64 id: OTLP/JSON ids are hex
        ("", "", r#","parentSpanId":"qq""#, "", "parentSpanId", "qq"),
        ("", r#""32503680000000000000""#, "", "", "startTimeUnixNano", "3250368"), // above 2^64
        ("", "-5", "", "", "startTimeUnixNano", "-5"),
        ("", r#""1.5e18""#, "", "", "startTimeUnixNano", "1.5e"),
        ("", "", r#","endTimeUnixNano":"soon""#, "", "endTimeUnixNano", "soon"),
        ("", "", r#","events":[{"name":"e","timeUnixNano":"99999999999999999999"}]"#, "", "events[0].timeUnixNano", "9999"),
        ("", "", "", r#"{"key":"n","value":{"intValue":"1.5"}}"#, "attributes[1].value.intValue", "1.5"),
        ("", "", "", r#"{"key":"b","value":{"bytesValue":"not base64!"}}"#, "attributes[1].value.bytesValue", "base64!"),
        ("", "", "", r#"{"key":"t","value":{"boolValue":"yes"}}"#, "attributes[1].value.boolValue", "yes"),
        ("", "", "", r#"{"key":"d","value":{"doubleValue":"many"}}"#, "attributes[1].value.doubleValue", "many"),
        ("", "", "", r#"{"key":"l","value":{"arrayValue":{"values":[{"stringValue":"ok"},{"doubleValue":"lots"}]}}}"#, "attributes[1].value.arrayValue.values[1].doubleValue", "lots"),
    ];
    for (n, (trace, start, extra, attrs, field, value)) in cases.into_iter().enumerate() {
        let word = format!("badfield{n}");
        let r = send(odd_batch(0x70 + n as u8, &word, |i, b| (i == 7).then(|| b(trace, start, extra, attrs)))).await;
        assert_eq!(r.0, StatusCode::OK, "{field}: {}", answer(&r));
        let resp: Value = serde_json::from_slice(&r.2).unwrap();
        assert_eq!(resp["partialSuccess"]["rejectedSpans"], "1", "{field}: {resp}");
        let msg = resp["partialSuccess"]["errorMessage"].as_str().unwrap();
        assert!(msg.starts_with(&format!("1 span(s) refused. span 7: {field} is not ")), "{field}: {msg}");
        assert!(!msg.contains(value), "the answer quotes the request ({value}): {msg}");
        e.store.commit().unwrap();
        assert_eq!(e.post("/v1/count", words(&word)).await.1["count"], 20, "{field}");
    }
    // Accepted: the enum names of proto3 JSON, an int as a number, bytes as base64, null for any field.
    let accepted = r#","kind":"SPAN_KIND_CLIENT","status":{"code":"STATUS_CODE_ERROR","message":"failed"},"parentSpanId":null,"links":[{"traceId":"not read"}],"flags":"x""#;
    let r = send(odd_batch(0x64, "goodforms", |i, b| (i == 16).then(|| b("", "", accepted, r#"{"key":"n","value":{"intValue":7}},{"key":"b","value":{"bytesValue":"3q0="}},{"key":"z","value":null}"#)))).await;
    assert_eq!((r.0, answer(&r).as_str()), (StatusCode::OK, "{}"));
    e.store.commit().unwrap();
    assert_eq!(e.post("/v1/count", words("goodforms")).await.1["count"], 21);
    let (_, t) = e.get(&format!("/v1/traces/{}", hexid(0x64, 16))).await;
    let s16 = t["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == format!("{:016x}", 17)).unwrap().clone();
    assert_eq!((&s16["status"], &s16["error"], &s16["attributes"]["n"], &s16["attributes"]["b"], &s16["attributes"]["z"]), (&json!("error"), &json!("failed"), &json!(7), &json!("dead"), &Value::Null));

    // (d) A wrong value of a resource refuses the spans of that resource only.
    let good = json_span(&format!("\"{}\"", hexid(0x65, 16)), 1, &format!("\"{T0}\""), "", r#"{"key":"gen_ai.completion","value":{"stringValue":"resourcecase"}}"#);
    let body = format!(
        r#"{{"resourceSpans":[{{"resource":{{"attributes":[{{"key":"r","value":{{"doubleValue":"several"}}}}]}},"scopeSpans":[{{"spans":[{good},{good}]}}]}},{{"resource":{{}},"scopeSpans":[{{"spans":[{}]}}]}}]}}"#,
        good.replace(&format!("{:016x}", 2), &format!("{:016x}", 9))
    );
    let r = send(body.into_bytes()).await;
    let resp: Value = serde_json::from_slice(&r.2).unwrap();
    assert_eq!((r.0, &resp["partialSuccess"]["rejectedSpans"]), (StatusCode::OK, &json!("2")), "{resp}");
    let msg = resp["partialSuccess"]["errorMessage"].as_str().unwrap();
    assert!(msg.contains("span 0: resource.attributes[0].value.doubleValue") && msg.contains("span 1: resource") && !msg.contains("several"), "{msg}");
    e.store.commit().unwrap();
    assert_eq!(e.post("/v1/count", words("resourcecase")).await.1["count"], 1);

    // (e) A frame that is not OTLP is still a 400 for the request, with the place and no value: a span, a scope span
    // or a resource span that is not an object (`null` too), a request that is not an object, a list that is no list.
    for (body, says) in [
        (r#"{"resourceSpans":[{"scopeSpans":[{"spans":[{},"secret"]}]}]}"#, "spans[1] is not an object"),
        (r#"{"resourceSpans":[{"scopeSpans":[{"spans":[null]}]}]}"#, "spans[0] is not an object"),
        (r#"{"resourceSpans":[{"scopeSpans":[null]}]}"#, "scopeSpans[0] is not an object"),
        (r#"{"resourceSpans":["secret"]}"#, "resourceSpans[0] is not an object"),
        (r#"["secret"]"#, "the request is not an object"),
        (r#"{"resourceSpans":"secret"}"#, "a value of the wrong type"),
    ] {
        let r = send(body.as_bytes().to_vec()).await;
        let text = answer(&r);
        assert_eq!(r.0, StatusCode::BAD_REQUEST, "{body}: {text}");
        assert!(text.contains(says) && !text.contains("secret"), "{body}: {text}");
    }
    e.finish();
}

/// A key of the frame of an OTLP/JSON request that comes twice in one object (`resourceSpans`, `scopeSpans`, `spans`)
/// refuses the request, as the reader of `main` did (review of the branch, m2). Before this, the last list won and
/// the spans of the first were gone with a 200 and no word. No encoder writes a key twice.
#[tokio::test]
async fn a_frame_key_that_comes_twice_refuses_the_request() {
    let e = env("twice", 1 << 20);
    let span = |name: &str| format!(r#"{{"traceId":"{}","spanId":"{}","name":"{name}","startTimeUnixNano":"{T0}"}}"#, hexid(0x31, 16), hexid(1, 8));
    for (key, body) in [
        ("spans", format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}],"spans":[{}]}}]}}]}}"#, span("secret"), span("other"))),
        ("scopeSpans", format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}],"scopeSpans":[]}}]}}"#, span("secret"))),
        ("resourceSpans", format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}]}}],"resourceSpans":[]}}"#, span("secret"))),
    ] {
        let (status, _, answer) = e.otlp(body.into_bytes(), "application/json", false).await;
        let text = String::from_utf8_lossy(&answer);
        assert_eq!(status, StatusCode::BAD_REQUEST, "{key}: {text}");
        assert!(text.contains(&format!("duplicate field `{key}`")) && !text.contains("secret"), "{key}: {text}");
    }
    e.store.commit().unwrap();
    assert_eq!(e.store.span_count(), 0);
    e.finish();
}

/// The spans of four agent frameworks as their own OpenTelemetry exporters sent them (captured on 2026-12-06 with a
/// fake model and made-up words; `tests/samples/otlp-*.json`, one request per line; the shapes are in the tests of
/// `genai.rs`): a word of the prompt (`zorblax`), of the answer (`frobnitz`) and of a tool result (`quaxle`) finds the
/// spans that hold it. Before, the agent spans of Pydantic AI and Mastra had only the system prompt, and Claude Code
/// and LlamaIndex had no text at all.
#[tokio::test]
async fn the_text_of_agent_frameworks_is_found() {
    let e = env("frameworks", 16 << 20);
    let mut names = std::collections::HashMap::new();
    for sample in [
        include_str!("samples/otlp-claude-code.json"),
        include_str!("samples/otlp-pydantic-ai.json"),
        include_str!("samples/otlp-llamaindex.json"),
        include_str!("samples/otlp-mastra.json"),
    ] {
        for line in sample.lines() {
            let (status, _, resp) = e.otlp(line.as_bytes().to_vec(), "application/json", false).await;
            assert_eq!((status, String::from_utf8_lossy(&resp).as_ref()), (StatusCode::OK, "{}"));
            let v: Value = serde_json::from_str(line).unwrap();
            for s in v["resourceSpans"].as_array().unwrap().iter().flat_map(|rs| rs["scopeSpans"].as_array().unwrap()).flat_map(|ss| ss["spans"].as_array().unwrap()) {
                names.insert(s["spanId"].as_str().unwrap().to_owned(), s["name"].as_str().unwrap().to_owned());
            }
        }
    }
    e.store.commit().unwrap();
    assert_eq!(e.store.span_count(), 18 + 4 + 22 + 15);
    let found = |service: &'static str, word: &'static str| {
        let (e, names) = (&e, &names);
        async move {
            let (status, r) = e.post("/v1/search", json!({"filter": {"text": {"words": word}, "service": service}, "limit": 100})).await;
            assert_eq!(status, StatusCode::OK, "{r}");
            let mut got: Vec<&str> = r["spans"].as_array().unwrap().iter().map(|s| names[s["spanId"].as_str().unwrap()].as_str()).collect();
            got.sort();
            got
        }
    };
    let (llm, tool, agent) = ("claude_code.llm_request", "claude_code.tool", "claude_code.interaction");
    assert_eq!(found("claude-code", "zorblax").await, [agent, agent, llm]);
    assert_eq!(found("claude-code", "frobnitz").await, [llm]);
    assert_eq!(found("claude-code", "quaxle").await, [llm, tool, tool]);
    let agent = "invoke_agent zorblax_agent";
    assert_eq!(found("pyd-demo", "zorblax").await, ["chat test", "chat test", agent]);
    assert_eq!(found("pyd-demo", "frobnitz").await, ["chat test", agent]);
    assert_eq!(found("pyd-demo", "quaxle").await, ["chat test", "execute_tool lookup_part", agent]);
    let (chat, complete, query, synth) = ("FixedLLM.chat", "FixedLLM.complete", "RetrieverQueryEngine.query", "CompactAndRefine.synthesize");
    assert_eq!(found("llama-demo", "zorblax").await, [synth, chat, complete, complete, query, "VectorIndexRetriever.retrieve"]);
    assert_eq!(found("llama-demo", "frobnitz").await, [synth, chat, complete, complete, "FixedLLM.predict", query]);
    assert_eq!(found("llama-demo", "quaxle").await, [complete]);
    let (step, chat, agent, generation) = ("agent_step parcel-agent", "chat mock-model-id", "invoke_agent parcel-agent", "model_generation mock-model-id");
    let (compat, files) = ("processor_run Provider History Compat", "processor_run Unsupported File Handler");
    assert_eq!(found("fw-test2", "zorblax").await, [step, step, chat, chat, agent, generation, compat, compat, files, files]);
    assert_eq!(found("fw-test2", "frobnitz").await, [step, chat, agent, "model_chunk parcel-agent", generation]);
    assert_eq!(found("fw-test2", "quaxle").await, ["execute_tool lookupPart", compat, files]);
    e.finish();
}

/// Every JSON answer of the query API ends with one newline (D589), an error too, so that the prompt of a terminal
/// does not stand behind the answer of curl. `Content-Length` counts it, also for HEAD. The answers of a protocol
/// (OTLP) stay as they were, and `/healthz` had its newline.
#[tokio::test]
async fn a_json_answer_ends_with_a_newline() {
    let e = env("newline", 4 << 20);
    assert_eq!(e.otlp(request(agent_run(1)).encode_to_vec(), "application/x-protobuf", false).await.0, StatusCode::OK);
    e.store.commit().unwrap();
    let trace = format!("/v1/traces/{}", hexid(1, 16));
    let long = format!("/v1/traces/{}/spans/{}", hexid(1, 16), hexid(9, 8));
    for (method, path, body, status) in [
        ("GET", "/v1/version", "", 200),
        ("GET", "/v1/storage", "", 200),
        ("GET", "/v1/openapi.json", "", 200),
        ("GET", trace.as_str(), "", 200),
        ("HEAD", "/v1/version", "", 200),
        ("HEAD", trace.as_str(), "", 200),
        ("POST", "/v1/count", "{}", 200),
        ("POST", "/v1/search", r#"{"q": "refund"}"#, 200),
        ("POST", "/v1/traces/delete", r#"{"traceIds": ["nothing"]}"#, 200),
        ("POST", "/v1/search", r#"{"nope": 1}"#, 400),
        ("GET", long.as_str(), "", 404),
    ] {
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body)).unwrap();
        let resp = e.app.clone().oneshot(req).await.unwrap();
        let place = format!("{method} {path} {body}");
        assert_eq!(resp.status().as_u16(), status, "{place}");
        assert_eq!(resp.headers()["content-type"], "application/json", "{place}");
        let said: usize = resp.headers()["content-length"].to_str().unwrap().parse().unwrap();
        let got = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        if method == "HEAD" {
            assert!(got.is_empty() && said > 2, "{place}: {said}");
            continue;
        }
        assert_eq!(said, got.len(), "{place}");
        assert!(got.ends_with(b"}\n") && !got.ends_with(b"\n\n"), "{place}: {}", String::from_utf8_lossy(&got));
        serde_json::from_slice::<Value>(&got).unwrap();
    }
    // No content type: 415, an error of the API too.
    let (status, _, body) = e.call(Request::post("/v1/traces/delete").body(Body::from("{}")).unwrap()).await;
    assert!(status == StatusCode::UNSUPPORTED_MEDIA_TYPE && body.ends_with(b"}\n"), "{status} {body:?}");
    // Not these.
    assert_eq!(e.otlp(b"{}".to_vec(), "application/json", false).await.2, b"{}");
    let (status, _, body) = e.otlp(b"no".to_vec(), "application/json", false).await;
    assert!(status == StatusCode::BAD_REQUEST && body.ends_with(b"}"), "{status} {body:?}");
    assert_eq!(e.call(Request::get("/healthz").body(Body::empty()).unwrap()).await.2, b"ok\n");
    e.finish();
}
