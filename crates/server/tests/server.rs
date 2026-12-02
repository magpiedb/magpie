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
    assert_eq!(r["spans"], json!([{"traceId": tid, "spanId": hexid(2, 8), "startedAt": 1_764_000_000_100i64}]));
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
        ("/v1/search", json!({"filter": {"text": "plain string"}})),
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
    assert_eq!(String::from_utf8(body).unwrap(), r#"{"count":1}"#);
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
    assert_eq!((status, String::from_utf8_lossy(&answer).to_string()), (StatusCode::OK, r#"{"written":3}"#.to_string()));
    e.store.commit().unwrap();
    assert_eq!(e.store.get_scores("t").unwrap().len(), 3, "a refused score was stored");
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
