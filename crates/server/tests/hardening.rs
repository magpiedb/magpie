//! Hardening before the first release (ANU-84, D260..): cross-site writes, the size of a mapped OTLP request,
//! no submitted text in an error, admission before a body is read, and deadlines for slow clients.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::Server;
use tower::ServiceExt;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-hardening-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One store, no keys: the setup in which a cross-site POST deleted traces (ANU-83's builder).
fn one_store(dir: &std::path::Path) -> (Arc<Store>, Router) {
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_ui().http();
    (store, app)
}

fn close(store: Arc<Store>, app: Router, dir: PathBuf) {
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// `(method, path, content type, body)` -> status and body. `headers`: more headers, `host` among them.
async fn call(app: &Router, method: &str, path: &str, content_type: Option<&str>, body: &str, headers: &[(&str, &str)]) -> (StatusCode, String) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(ct) = content_type {
        req = req.header("content-type", ct);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_owned())).unwrap()).await.unwrap();
    let status = resp.status();
    (status, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned())
}

const HOST: (&str, &str) = ("host", "127.0.0.1:4318");

/// Every route that writes, with a body it takes.
const WRITES: [(&str, &str, &str); 4] = [
    ("/v1/traces/delete", "application/json", r#"{"traceIds": ["0123456789abcdef0123456789abcdef"]}"#),
    ("/v1/purge", "application/json", ""),
    ("/v1/scores", "application/json", r#"{"scores": [{"traceId": "0123456789abcdef0123456789abcdef", "name": "q", "value": 1}]}"#),
    ("/v1/traces", "application/json", r#"{"resourceSpans": []}"#),
];

/// A page of another site cannot make the server write (D260). A browser sends `Sec-Fetch-Site` and `Origin`
/// with a POST; curl and the SDKs send neither, and keep working; the viewer (same origin) keeps working.
#[tokio::test]
async fn a_page_of_another_site_cannot_write() {
    let dir = temp("cross-site");
    let (store, app) = one_store(&dir);
    for (path, ct, body) in WRITES {
        for headers in [
            vec![HOST, ("origin", "https://evil.example")],
            vec![HOST, ("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")],
            vec![HOST, ("sec-fetch-site", "cross-site")],
            vec![HOST, ("sec-fetch-site", "same-site"), ("origin", "http://other.127.0.0.1:4318")],
            vec![HOST, ("origin", "null")],
            vec![HOST, ("origin", "http://127.0.0.1:4319")],
        ] {
            let (status, text) = call(&app, "POST", path, Some(ct), body, &headers).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path} {headers:?}: {text}");
            assert!(text.contains("CROSS_SITE"), "{path}: {text}");
        }
        // The same origin, with and without Sec-Fetch-Site; no browser header at all (curl, SDKs).
        for headers in [
            vec![HOST, ("origin", "http://127.0.0.1:4318")],
            vec![HOST, ("origin", "http://127.0.0.1:4318"), ("sec-fetch-site", "same-origin")],
            vec![HOST, ("sec-fetch-site", "same-origin")],
            vec![HOST],
            vec![],
        ] {
            let (status, text) = call(&app, "POST", path, Some(ct), body, &headers).await;
            assert_eq!(status, StatusCode::OK, "{path} {headers:?}: {text}");
        }
    }
    // A read over POST from another site is refused too (it cannot be read there anyway); a GET is not: a link
    // from another site to the viewer must open it.
    let evil = [HOST, ("origin", "https://evil.example"), ("sec-fetch-site", "cross-site")];
    assert_eq!(call(&app, "POST", "/v1/count", Some("application/json"), "{}", &evil).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, "GET", "/v1/storage", None, "", &evil).await.0, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/", None, "", &evil).await.0, StatusCode::OK);
    close(store, app, dir);
}

/// A browser form can send only `text/plain`, `application/x-www-form-urlencoded` and `multipart/form-data`
/// without asking first (a CORS preflight). The JSON write routes take `application/json` only (D260).
#[tokio::test]
async fn a_json_write_needs_the_json_content_type() {
    let dir = temp("content-type");
    let (store, app) = one_store(&dir);
    for (path, _, body) in &WRITES[..3] {
        for ct in [None, Some("text/plain"), Some("application/x-www-form-urlencoded"), Some("multipart/form-data; boundary=x")] {
            let (status, text) = call(&app, "POST", path, ct, body, &[]).await;
            assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{path} {ct:?}: {text}");
        }
        assert_eq!(call(&app, "POST", path, Some("application/json; charset=utf-8"), body, &[]).await.0, StatusCode::OK, "{path}");
    }
    close(store, app, dir);
}

/// An OTLP/JSON request: `spans` spans in its first scope, `scopes` scopes in all, one resource attribute `resource`.
fn otlp(spans: usize, scopes: usize, resource: &str) -> String {
    let span = |i: usize| {
        serde_json::json!({"traceId": format!("{:032x}", i + 1), "spanId": format!("{:016x}", i + 1), "name": "audit", "startTimeUnixNano": "1700000000000000000"})
    };
    let mut scope_spans = vec![serde_json::json!({"spans": (0..spans).map(span).collect::<Vec<_>>()})];
    scope_spans.extend((1..scopes).map(|_| serde_json::json!({})));
    serde_json::json!({"resourceSpans": [{"resource": {"attributes": [{"key": "audit.resource", "value": {"stringValue": resource}}]}, "scopeSpans": scope_spans}]})
        .to_string()
}

/// The same request as protobuf, for gRPC.
fn otlp_proto(spans: usize, scopes: usize, resource: &str) -> opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest {
    magpiedb::internals::read_json(otlp(spans, scopes, resource).as_bytes()).unwrap()
}

/// A gRPC server of `srv` on a free port: its address, and a sender that stops it.
async fn grpc(srv: &Server) -> (std::net::SocketAddr, tokio::sync::oneshot::Sender<()>, tokio::task::JoinHandle<Result<(), tonic::transport::Error>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(tonic::transport::Server::builder().add_service(srv.grpc()).serve_with_incoming_shutdown(
        tonic::transport::server::TcpIncoming::from(listener),
        async {
            let _ = stopped.await;
        },
    ));
    (addr, stop, server)
}

/// The audit's request (ANU-84 item 1): 100 spans and one resource attribute of 8 KiB are 30 KB on the wire, under a
/// body limit of 64 KiB, and the resource is copied into every span: 800 KiB. A request is measured before any copy
/// is made, and refused when its spans with their copies are more than `--max-mapped-bytes` (default 2 times the body
/// limit) or more than `--max-spans-per-request` (D261). HTTP 413, gRPC RESOURCE_EXHAUSTED: do not send it again.
#[tokio::test]
async fn a_small_request_that_maps_to_much_is_refused() {
    use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
    let dir = temp("mapped");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let srv = Server::new(store.clone(), 64 << 10);
    let app = srv.http();
    let r = "R".repeat(8 << 10);
    let body = otlp(100, 1, &r);
    assert!(body.len() < 64 << 10, "{}", body.len());
    let (status, text) = call(&app, "POST", "/v1/traces", Some("application/json"), &body, &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    assert!(text.contains("MAPPED_TOO_LARGE") && !text.contains("RRRR"), "{text}");
    // The copy per scope counts too: no span, 40 empty scopes.
    let (status, text) = call(&app, "POST", "/v1/traces", Some("application/json"), &otlp(0, 40, &r), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    // gRPC: the same answer as RESOURCE_EXHAUSTED.
    let (addr, stop, server) = grpc(&srv).await;
    let mut client = TraceServiceClient::connect(format!("http://{addr}")).await.unwrap();
    let e = client.export(otlp_proto(100, 1, &r)).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::ResourceExhausted, "{e:?}");
    assert!(e.message().contains("MAPPED_TOO_LARGE"), "{e:?}");
    // Under the limit: 10 spans with that resource are taken, on both doors.
    assert_eq!(call(&app, "POST", "/v1/traces", Some("application/json"), &otlp(10, 1, &r), &[]).await.0, StatusCode::OK);
    client.export(otlp_proto(10, 1, &r)).await.unwrap();
    store.commit().unwrap();
    assert_eq!(store.span_count(), 10, "nothing of a refused request is written");
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    close(store, app, dir);
}

/// `--max-spans-per-request`: more spans than that in one request is a 413 (gRPC RESOURCE_EXHAUSTED) before mapping.
#[tokio::test]
async fn too_many_spans_in_one_request_are_refused() {
    let dir = temp("spans");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_request_caps(10, u64::MAX).http();
    let (status, text) = call(&app, "POST", "/v1/traces", Some("application/json"), &otlp(11, 1, ""), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    assert!(text.contains("TOO_MANY_SPANS"), "{text}");
    assert_eq!(call(&app, "POST", "/v1/traces", Some("application/json"), &otlp(10, 1, ""), &[]).await.0, StatusCode::OK);
    close(store, app, dir);
}

/// An OTLP line of an import is measured as a live request is, with a quarter of the import's memory limit as its
/// cap (D261): the audit's request in a file is a skipped line, the next line is imported.
#[test]
fn an_otlp_line_of_an_import_is_measured_too() {
    use magpie_server::import::{self, Format, Input};
    let dir = temp("import");
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let text = format!("{}\n{}\n", otlp(100, 1, &"R".repeat(8 << 10)), otlp(2, 1, "small"));
    let opts = import::Options::new(Format::Otlp, 1 << 20, dir.join("tmp"));
    let input = Input { name: "in.ndjson".into(), reader: Box::new(std::io::Cursor::new(text.into_bytes())), bytes: None };
    let report = import::import(&store, vec![input], &opts, &mut |_| {}).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (2, 1), "{:?}", report.first_problems);
    assert!(report.first_problems[0].reason.contains("MAPPED_TOO_LARGE"), "{:?}", report.first_problems);
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A marker in every place of a request that an error could quote back (ANU-84 item 3, D262). The text of a client
/// can be private (a prompt, an email, a name): an answer and a log line give a fixed code, a line and column or an
/// index, and the SHA-256 and length of what was cut out, never the text.
const M: &str = "MARKER-7f3a@example.test";

fn no_marker(what: &str, text: &str) {
    assert!(!text.contains("MARKER") && !text.contains("7f3a") && !text.contains("∴∵"), "{what}: the text came back: {text}");
}

#[tokio::test]
async fn an_error_never_quotes_the_request() {
    let dir = temp("echo");
    let (store, app) = one_store(&dir);
    let json = Some("application/json");
    let cases: Vec<(&str, String, Option<&str>, String)> = vec![
        ("POST", "/v1/scores".into(), json, format!(r#"{{"scores": ["{M}"]}}"#)),
        ("POST", "/v1/scores".into(), json, format!(r#"{{"scores": [{{"traceId": "t", "name": "q", "value": "{M}"}}]}}"#)),
        ("POST", "/v1/scores".into(), json, format!(r#"{{"scores": [{{"traceId": "t", "name": "{M}\u001f", "value": 1}}]}}"#)),
        ("POST", "/v1/search".into(), json, format!(r#"{{"sort": "{M}"}}"#)),
        ("POST", "/v1/count".into(), json, format!(r#"{{"{M}": 1}}"#)),
        ("POST", "/v1/count".into(), json, r#"{"filter": {"text": {"words": "∴∵ ∴∵"}}}"#.into()),
        ("POST", "/v1/count".into(), json, format!(r#"{{"filter": {{"attributes": {{"{M}": [1]}}}}}}"#)),
        ("POST", "/v1/count".into(), json, format!(r#"{{"filter": {{"attributes": {{"x": {{"{M}": 1}}}}}}}}"#)),
        ("POST", "/v1/count".into(), json, format!(r#"{{"filter": {{"attributes": "{M}"}}}}"#)),
        ("POST", "/v1/aggregate".into(), json, format!(r#"{{"groupBy": {{"field": "{M}"}}}}"#)),
        ("POST", "/v1/traces/delete".into(), json, format!(r#"{{"{M}": 1}}"#)),
        ("POST", "/v1/traces/delete".into(), json, format!(r#"{{"userId": ["{M}"]}}"#)),
        ("POST", "/v1/traces".into(), json, format!(r#"{{"resourceSpans": "{M}"}}"#)),
        ("POST", "/v1/traces".into(), Some("text/MARKER-7f3a"), "{}".into()),
        ("GET", format!("/v1/traces/t/spans?{M}=1"), None, String::new()),
        ("GET", format!("/v1/traces/t/spans?limit={M}"), None, String::new()),
    ];
    for (method, path, ct, body) in &cases {
        let (status, text) = call(&app, method, path, *ct, body, &[]).await;
        assert!(status.is_client_error(), "{path} {body}: {status} {text}");
        no_marker(&format!("{path} {body}"), &text);
    }
    let (status, text) = call(&app, "POST", "/v1/traces", json, "{}", &[("content-encoding", M)]).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    no_marker("content-encoding", &text);
    // What was cut out is named by its hash and length.
    let (_, text) = call(&app, "POST", "/v1/scores", json, &cases[1].3, &[]).await;
    assert!(text.contains("score 0: a value of the wrong type, expected f64 (detail sha256="), "{text}");
    let (_, text) = call(&app, "POST", "/v1/search", json, &cases[3].3, &[]).await;
    assert!(text.contains("at line 1 column") && text.contains("sha256="), "{text}");
    // A refused OTLP span is named by its number in the request, not by its name.
    let refused = format!(r#"{{"resourceSpans": [{{"scopeSpans": [{{"spans": [{{"name": "{M}"}}]}}]}}]}}"#);
    let (status, text) = call(&app, "POST", "/v1/traces", json, &refused, &[]).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("rejectedSpans") && text.contains("span 0"), "{text}");
    no_marker("partial success", &text);
    // gRPC: the same partial success.
    let srv = Server::new(store.clone(), 1 << 20);
    let (addr, stop, server) = grpc(&srv).await;
    let mut client = opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient::connect(format!("http://{addr}")).await.unwrap();
    let req: opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest = magpiedb::internals::read_json(refused.as_bytes()).unwrap();
    let p = client.export(req).await.unwrap().into_inner().partial_success.unwrap();
    assert_eq!(p.rejected_spans, 1);
    no_marker("gRPC partial success", &p.error_message);
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    close(store, app, dir);
}

/// With keys: a tenant header that is not the key's tenant is refused without quoting it.
#[tokio::test]
async fn a_refused_tenant_header_is_not_quoted() {
    let dir = temp("echo-keys");
    let (key, line) = magpie_server::auth::new_key("acme", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.join("keys.jsonl"), false).unwrap());
    let tenants = Arc::new(magpie_server::tenants::Tenants::new(dir.join("tenants"), Options { durability: Durability::None, ..Options::default() }, 2).unwrap());
    let app = Server::with_tenants(tenants.clone(), 1 << 20).with_keys(keys).http();
    let auth = format!("Bearer {key}");
    let (status, text) = call(&app, "POST", "/v1/count", Some("application/json"), "{}", &[("authorization", &auth), ("x-magpie-tenant", M)]).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    no_marker("tenant header", &text);
    drop(app);
    assert!(tenants.close_all());
    std::fs::remove_dir_all(dir).unwrap();
}

/// The problems of an import (its report on stdout, its last line on stderr) quote no line, also with `--mask`: the
/// audit's line had a private email in `startedAt`, and the email came back in both.
#[test]
fn an_import_problem_never_quotes_the_line() {
    use magpie_server::import::{self, Format, Input};
    let dir = temp("echo-import");
    let lines = |format| match format {
        Format::Magpie => vec![
            format!(r#"{{"traceId": "t", "spanId": "s", "kind": "agent_run", "startedAt": "{M}"}}"#),
            format!(r#"{{"traceId": "{M}", "spanId": "s", "kind": "agent_run", "startedAt": 5, "endedAt": 1}}"#),
            format!(r#"{{"{M}": 1}}"#),
            format!(r#"{{"traceId": "t", "name": "q", "value": "{M}", "at": 1}}"#),
        ],
        Format::Otlp => vec![format!(r#"{{"resourceSpans": [{{"scopeSpans": [{{"spans": [{{"name": "{M}"}}]}}]}}]}}"#), format!(r#"{{"resourceSpans": "{M}"}}"#)],
        Format::Langsmith => vec![format!(r#"{{"id": "r1", "trace_id": "r1", "name": "x", "run_type": "llm", "start_time": "{M}"}}"#)],
    };
    for format in [Format::Magpie, Format::Otlp, Format::Langsmith] {
        let store = Store::open(dir.join(format.name()), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
        let text = lines(format).join("\n") + "\n";
        let opts = import::Options::new(format, 1 << 20, dir.join("tmp"));
        let input = Input { name: "in.ndjson".into(), reader: Box::new(std::io::Cursor::new(text.into_bytes())), bytes: None };
        let report = import::import(&store, vec![input], &opts, &mut |_| {}).unwrap();
        assert!(!report.first_problems.is_empty(), "{}", format.name());
        no_marker(format.name(), &serde_json::to_string(&report).unwrap());
        store.close().unwrap();
    }
    // The command, with a mask policy: stdout (the report) and stderr.
    std::fs::write(dir.join("mask.json"), r#"{"rules": [{"builtin": "email"}]}"#).unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["import", "--dir", dir.join("cli").to_str().unwrap(), "--format", "magpie", "--mask", dir.join("mask.json").to_str().unwrap(), "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(format!("{}\n", lines(Format::Magpie)[0]).as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "nothing was imported");
    no_marker("import stdout", &String::from_utf8_lossy(&out.stdout));
    no_marker("import stderr", &String::from_utf8_lossy(&out.stderr));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A body that sends `first` and then nothing, forever: a slow client, or one that wants to hold the server's memory.
fn endless(first: &'static [u8]) -> Body {
    use tokio_stream::StreamExt;
    Body::from_stream(tokio_stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from_static(first))]).chain(tokio_stream::pending()))
}

/// 16 writes at a time and 64 that wait (D263). An export takes its place before its body is read: 80 exports whose
/// bodies never end hold every place, and the next one gets `429` at once, without a read of its body. Before, an
/// export read its whole body first and only then waited: the 81st waited too, and every waiting body was in memory.
/// Scores share the places.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_takes_its_place_before_its_body_is_read() {
    let dir = temp("admission");
    let (store, app) = one_store(&dir);
    let post = |path: &str| Request::post(path).header("content-type", "application/json").body(endless(b"{")).unwrap();
    let held: Vec<_> = (0..80).map(|_| tokio::spawn(app.clone().oneshot(post("/v1/traces")))).collect();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    for path in ["/v1/traces", "/v1/scores"] {
        let resp = tokio::time::timeout(std::time::Duration::from_secs(5), app.clone().oneshot(post(path))).await;
        let resp = resp.unwrap_or_else(|_| panic!("{path}: no answer in 5 s: it waits for its body")).unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
        assert_eq!(resp.headers().get("retry-after").map(|v| v.to_str().unwrap()), Some("1"), "{path}");
        let text = String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap()).into_owned();
        assert!(text.contains("BUSY"), "{path}: {text}");
    }
    for h in held {
        h.abort();
        let _ = h.await;
    }
    // The places are free again.
    let ok = Request::post("/v1/traces").header("content-type", "application/json").body(Body::from(r#"{"resourceSpans": []}"#)).unwrap();
    assert_eq!(app.clone().oneshot(ok).await.unwrap().status(), StatusCode::OK);
    close(store, app, dir);
}

/// A gRPC codec of bytes as they are: a body that is not protobuf, or a stream of them that never ends.
#[derive(Clone, Copy, Default)]
struct Raw;

impl tonic::codec::Codec for Raw {
    type Encode = Vec<u8>;
    type Decode = Vec<u8>;
    type Encoder = Raw;
    type Decoder = Raw;
    fn encoder(&mut self) -> Raw {
        Raw
    }
    fn decoder(&mut self) -> Raw {
        Raw
    }
}

impl tonic::codec::Encoder for Raw {
    type Item = Vec<u8>;
    type Error = tonic::Status;
    fn encode(&mut self, item: Vec<u8>, buf: &mut tonic::codec::EncodeBuf<'_>) -> Result<(), tonic::Status> {
        prost::bytes::BufMut::put_slice(buf, &item);
        Ok(())
    }
}

impl tonic::codec::Decoder for Raw {
    type Item = Vec<u8>;
    type Error = tonic::Status;
    fn decode(&mut self, buf: &mut tonic::codec::DecodeBuf<'_>) -> Result<Option<Vec<u8>>, tonic::Status> {
        use prost::bytes::Buf;
        let v = buf.chunk().to_vec();
        buf.advance(v.len());
        Ok(Some(v))
    }
}

const EXPORT: &str = "/opentelemetry.proto.collector.trace.v1.TraceService/Export";

/// One Export call with a raw body, and the key if given. `endless`: the body sends `body` and never ends.
async fn raw_export(channel: tonic::transport::Channel, key: Option<&str>, body: Vec<u8>, endless: bool) -> Result<(), tonic::Status> {
    use tokio_stream::StreamExt;
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready().await.unwrap();
    let path = axum::http::uri::PathAndQuery::from_static(EXPORT);
    let auth = |md: &mut tonic::metadata::MetadataMap| {
        if let Some(k) = key {
            md.insert("authorization", format!("Bearer {k}").parse().unwrap());
        }
    };
    if endless {
        let mut req = tonic::Request::new(tokio_stream::iter([body]).chain(tokio_stream::pending()));
        auth(req.metadata_mut());
        grpc.client_streaming(req, path, Raw).await.map(drop)
    } else {
        let mut req = tonic::Request::new(body);
        auth(req.metadata_mut());
        grpc.unary(req, path, Raw).await.map(drop)
    }
}

/// gRPC checks the key, and takes a place, before tonic decodes the body (D263). Before: a body that was not
/// protobuf, sent with no key, got INTERNAL (a decode error) and not UNAUTHENTICATED; a body that never ends, with no
/// key, got no answer; and the waiting requests held their decoded bodies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn grpc_checks_the_key_and_takes_a_place_before_it_decodes() {
    use std::time::Duration;
    let dir = temp("grpc-admission");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let (key, line) = magpie_server::auth::new_key("default", "write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let srv = Server::new(store.clone(), 1 << 20).with_keys(keys);
    let (addr, stop, server) = grpc(&srv).await;
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
    let within = |f| async move { tokio::time::timeout(Duration::from_secs(5), f).await.expect("no answer in 5 s") };

    let e = within(raw_export(channel.clone(), None, vec![0xff], false)).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::Unauthenticated, "{e:?}");
    let e = within(raw_export(channel.clone(), None, vec![0x0a, 0x00], true)).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::Unauthenticated, "{e:?}");

    let held: Vec<_> = (0..80)
        .map(|_| {
            let (channel, key) = (channel.clone(), key.clone());
            tokio::spawn(async move { raw_export(channel, Some(&key), vec![0x0a, 0x00], true).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let e = within(raw_export(channel.clone(), Some(&key), vec![0x0a, 0x00], true)).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::Unavailable, "{e:?}");
    assert!(e.message().contains("BUSY"), "{e:?}");
    for h in held {
        h.abort();
        let _ = h.await;
    }
    // The places are free again: a whole export is taken.
    within(raw_export(channel.clone(), Some(&key), vec![], false)).await.unwrap();
    drop(channel);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    // Each request is a task of its own, and the stop of the server does not wait for the task of a client that went
    // away: on a busy machine one of the 80 can hold the store for a moment more.
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&store) > 1 && std::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// HTTP with keys: a write with no key, or with a key that may not write, is refused before its body is read (the key
/// is checked before the handler, `auth::http`): a body that never ends gets its 401 or 403 at once.
#[tokio::test]
async fn http_refuses_a_write_with_no_key_before_its_body() {
    let dir = temp("http-key-first");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let (read, line) = magpie_server::auth::new_key("default", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(magpie_server::auth::Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).http();
    for path in ["/v1/traces", "/v1/scores"] {
        for (key, want) in [(None, StatusCode::UNAUTHORIZED), (Some(&read), StatusCode::FORBIDDEN)] {
            let mut req = Request::post(path).header("content-type", "application/json");
            if let Some(k) = key {
                req = req.header("authorization", format!("Bearer {k}"));
            }
            let resp = tokio::time::timeout(std::time::Duration::from_secs(5), app.clone().oneshot(req.body(endless(b"{")).unwrap())).await;
            assert_eq!(resp.expect("no answer in 5 s").unwrap().status(), want, "{path}");
        }
    }
    close(store, app, dir);
}

// ---- slow and idle clients, on the real binary (D264) ----

/// The binary with `extra` flags, on ports it chooses (`common::start`); killed (SIGINT) when dropped.
struct Bin {
    child: std::process::Child,
    http: u16,
    grpc: u16,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::process::Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        let _ = self.child.wait();
    }
}

fn start(dir: &std::path::Path, extra: &[&str]) -> Bin {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.to_str().unwrap(), "--durability", "none", "--no-ui"]).args(extra);
    let common::Started { child, http, grpc, .. } = common::start(cmd);
    Bin { child, http, grpc }
}

/// The race of a port that the test chooses, made sure: a test saw a port free (bind port 0, read it, close it), and
/// another process took it before the server bound it. Given that port, the server ends at its start ("Address
/// already in use"; seen twice on a busy machine in `deep.rs`). `common::start` gives the server no port: both
/// addresses are `127.0.0.1:0`, the server chooses its own and the test reads them from its start line.
#[test]
fn a_port_taken_before_the_bind_does_not_stop_the_start() {
    let dir = std::env::temp_dir().join(format!("magpie-hardening-port-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // The other process: it holds the port the test saw free (this listener is never closed before the end).
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let seen_free = other.local_addr().unwrap().port();
    let store = dir.join("store");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["--dir", store.to_str().unwrap(), "--durability", "none", "--no-ui"])
        .args(["--http-addr", &format!("127.0.0.1:{seen_free}"), "--grpc-addr", "127.0.0.1:0"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("cannot listen") && err.contains("Address already in use"), "{err}");

    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", store.to_str().unwrap(), "--durability", "none", "--no-ui"]);
    let started = common::start(cmd);
    let addr = |flag: &str| started.args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect::<Vec<_>>();
    assert_eq!((addr("--http-addr"), addr("--grpc-addr")), (vec!["127.0.0.1:0".to_owned()], vec!["127.0.0.1:0".to_owned()]), "{:?}", started.args);
    let bin = Bin { child: started.child, http: started.http, grpc: started.grpc };
    assert_ne!(bin.http, seen_free);
    let (head, _) = send_and_wait(bin.http, "GET /healthz HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n", std::time::Duration::from_secs(30));
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", bin.grpc)).is_ok(), "the gRPC port of the start line");
    drop((bin, other));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The ports during a start (F171): the server takes them before it opens its store, so no other program can take one
/// meanwhile, and no client can connect until the store is ready: a probe that only connects (the Helm chart) must not
/// see a server that cannot answer yet. Linux refuses the connection; macOS does not answer it, so the client waits. The
/// start of this test hangs at a bucket that never answers.
#[test]
fn a_port_is_taken_but_closed_until_the_store_is_ready() {
    use std::io::ErrorKind;
    let dir = tempfile::tempdir().unwrap();
    let bucket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    bucket.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", bucket.local_addr().unwrap());
    // With no SO_REUSEADDR: this bind fails while any other socket has the address, also one that does not listen.
    let bind = |port: u16| {
        let s = tokio::net::TcpSocket::new_v4().unwrap();
        s.bind(std::net::SocketAddr::from(([127, 0, 0, 1], port))).map(|()| s.local_addr().unwrap().port()).map_err(|e| e.kind())
    };
    // A port that another process takes before the server has it: once more (its stderr says it).
    for round in 0.. {
        let port = bind(0).unwrap();
        let log = dir.path().join("stderr.txt");
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
            .args(["--dir", dir.path().join("store").to_str().unwrap(), "--s3", "s3://magpie-test/start", "--s3-endpoint", &endpoint])
            .args(["--http-addr", &format!("127.0.0.1:{port}"), "--grpc-addr", "127.0.0.1:0"])
            .envs([("AWS_ACCESS_KEY_ID", "test"), ("AWS_SECRET_ACCESS_KEY", "test"), ("AWS_REGION", "us-east-1")])
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let t = std::time::Instant::now();
        // The first request of the start to the bucket, or the end of the server.
        let held = loop {
            if let Ok((conn, _)) = bucket.accept() {
                break Some(conn);
            }
            if child.try_wait().unwrap().is_some() || t.elapsed() > std::time::Duration::from_secs(60) {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let client = || std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), std::time::Duration::from_secs(3)).map(drop).map_err(|e| e.kind());
        let seen = held.is_some().then(|| (bind(port), client()));
        let _ = child.kill();
        let _ = child.wait();
        if let Some((taken, client)) = seen {
            assert_eq!(taken, Err(ErrorKind::AddrInUse), "the server starts and has not taken its port");
            assert_eq!(client, Err(if cfg!(target_os = "macos") { ErrorKind::TimedOut } else { ErrorKind::ConnectionRefused }), "the port is open before the store is");
            return;
        }
        let err = std::fs::read_to_string(&log).unwrap();
        assert!(round < 5 && err.contains("cannot listen"), "{err}");
    }
}

/// Sends `head` on a new connection and reads until the server closes it, for at most `wait`. Returns what came back
/// and whether the server closed the connection in that time.
fn send_and_wait(port: u16, head: &str, wait: std::time::Duration) -> (String, bool) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    s.set_read_timeout(Some(wait)).unwrap();
    let mut out = Vec::new();
    let closed = match s.read_to_end(&mut out) {
        Ok(_) => true,
        Err(e) => matches!(e.kind(), std::io::ErrorKind::ConnectionReset),
    };
    (String::from_utf8_lossy(&out).into_owned(), closed)
}

/// HTTP: headers that never end, an idle keep-alive connection, and a body that never ends are each ended by the
/// server (`--header-timeout`, `--body-timeout`; D264). Before: the audit held a request with a body of 1 of 2 bytes
/// for 35 s and then got 200, and reused an idle connection after 35 s.
#[test]
fn slow_and_idle_http_clients_are_cut_off() {
    use std::time::{Duration, Instant};
    let dir = temp("slow-http");
    let bin = start(&dir.join("store"), &["--header-timeout", "1s", "--body-timeout", "1s"]);
    let wait = Duration::from_secs(5);
    // Headers that never end: the connection is closed.
    let t = Instant::now();
    let (_, closed) = send_and_wait(bin.http, "POST /v1/count HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: appl", wait);
    assert!(closed && t.elapsed() < Duration::from_secs(4), "slow headers: closed {closed} after {:?}", t.elapsed());
    // An idle connection after a request.
    let (out, closed) = send_and_wait(bin.http, "GET /healthz HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n", wait);
    assert!(out.starts_with("HTTP/1.1 200") && closed, "idle keep-alive: closed {closed}: {out}");
    // A body that never ends, and the connection is closed. A query and a score: 408. An OTLP export: 503 with
    // Retry-After, a code the OTLP spec says to send again (it drops a 408: the second review of ANU-84, item 5).
    for (path, want) in [("/v1/count", "HTTP/1.1 408"), ("/v1/scores", "HTTP/1.1 408"), ("/v1/traces", "HTTP/1.1 503")] {
        let t = Instant::now();
        let head = format!("POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{{");
        let (out, closed) = send_and_wait(bin.http, &head, wait);
        assert!(out.starts_with(want) && out.contains("BODY_TIMEOUT") && closed, "{path}: closed {closed} after {:?}: {out}", t.elapsed());
        assert!(out.to_ascii_lowercase().contains("connection: close"), "{path}: {out}");
        if path == "/v1/traces" {
            assert!(out.to_ascii_lowercase().contains("retry-after: 1"), "{out}");
        }
    }
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

/// `--max-connections` (D264): a connection over the cap is not served until another one closes.
#[test]
fn connections_over_the_cap_wait() {
    use std::io::{Read, Write};
    use std::time::Duration;
    let dir = temp("max-conns");
    let bin = start(&dir.join("store"), &["--max-connections", "3", "--header-timeout", "30s"]);
    // The start check above used one connection and closed it. Three idle connections take the cap.
    let idle: Vec<_> = (0..3).map(|_| std::net::TcpStream::connect(("127.0.0.1", bin.http)).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut fourth = std::net::TcpStream::connect(("127.0.0.1", bin.http)).unwrap(); // the kernel takes it; the server does not
    fourth.write_all(b"GET /healthz HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n").unwrap();
    fourth.set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
    let mut out = Vec::new();
    assert!(fourth.read_to_end(&mut out).is_err() && out.is_empty(), "over the cap, served: {}", String::from_utf8_lossy(&out));
    drop(idle);
    fourth.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    fourth.read_to_end(&mut out).unwrap();
    assert!(String::from_utf8_lossy(&out).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&out));
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

/// gRPC (D264): an export whose body never ends is ended by the server within `--body-timeout` (a status OTLP clients
/// send again); a connection that sends nothing is closed after `--header-timeout`, and one that sends half of the
/// HTTP/2 preface after `--grpc-max-connection-age` (and 1 s). Before: each stayed open (the probe in F78).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_and_idle_grpc_clients_are_cut_off() {
    use std::time::{Duration, Instant};
    let dir = temp("slow-grpc");
    let bin = start(&dir.join("store"), &["--body-timeout", "1s", "--header-timeout", "1s", "--grpc-max-connection-age", "2s"]);
    let channel = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().connect().await.unwrap();
    let t = Instant::now();
    let e = tokio::time::timeout(Duration::from_secs(5), raw_export(channel, None, vec![0x0a, 0x00], true)).await.expect("no answer in 5 s").unwrap_err();
    assert!(matches!(e.code(), tonic::Code::Cancelled | tonic::Code::DeadlineExceeded | tonic::Code::Unavailable), "{e:?} after {:?}", t.elapsed());
    let port = bin.grpc;
    // Nothing: closed by the first-byte deadline, before the age (3 s). Half a preface: by the age.
    for (what, sent, within) in [("nothing", "", Duration::from_millis(2500)), ("half a preface", "PRI * HTTP/2.0\r\n", Duration::from_secs(5))] {
        let t = Instant::now();
        let (_, closed) = tokio::task::spawn_blocking(move || send_and_wait(port, sent, Duration::from_secs(6))).await.unwrap();
        assert!(closed && t.elapsed() < within, "a gRPC connection that sent {what}: closed {closed} after {:?}", t.elapsed());
    }
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the second review of ANU-84 ----

/// One gRPC message in its frame: not compressed, its length, the bytes.
fn grpc_frame(msg: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8];
    f.extend_from_slice(&(msg.len() as u32).to_be_bytes());
    f.extend_from_slice(msg);
    f
}

/// An Export call as raw HTTP/2 (curl, with no TLS), with `headers` as they are: what a page of a browser can send
/// that a gRPC client never does. The head and the body of the answer.
fn curl_grpc(port: u16, headers: &[&str], body: &[u8]) -> String {
    use std::io::Write;
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-s", "-i", "--http2-prior-knowledge", "--max-time", "10", "-X", "POST"]);
    for h in headers {
        cmd.args(["-H", h]);
    }
    cmd.args(["--data-binary", "@-", &format!("http://127.0.0.1:{port}{EXPORT}")]);
    let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().expect("curl");
    child.stdin.take().unwrap().write_all(body).unwrap();
    String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
}

/// The gRPC door refuses what a page of another site can send (item 1 of the second review; D265): a content type
/// that is not `application/grpc` (`text/plain` needs no CORS preflight, and a browser can send any bytes), and
/// `Sec-Fetch-Site` or `Origin` of another site, as on the HTTP port. A gRPC client (an SDK) sends neither, and
/// writes. Before: `text/plain` with `Origin: https://evil.example` wrote the span (`grpc-status: 0`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_grpc_door_refuses_a_page_of_another_site() {
    use prost::Message;
    let dir = temp("grpc-cross-site");
    let (store, app) = one_store(&dir);
    let srv = Server::new(store.clone(), 1 << 20);
    let (addr, stop, server) = grpc(&srv).await;
    let frame = grpc_frame(&otlp_proto(1, 1, "").encode_to_vec());
    let cases: [&[&str]; 5] = [
        &["content-type: text/plain", "origin: https://evil.example", "sec-fetch-site: cross-site"],
        &["content-type: text/plain"],
        &["content-type: application/x-www-form-urlencoded"],
        &["content-type: application/grpc", "origin: https://evil.example"],
        &["content-type: application/grpc", "sec-fetch-site: cross-site"],
    ];
    for headers in cases {
        let (port, frame) = (addr.port(), frame.clone());
        let out = tokio::task::spawn_blocking(move || curl_grpc(port, headers, &frame)).await.unwrap();
        let refused = out.starts_with("HTTP/2 415") || out.contains("grpc-status: 7");
        assert!(refused, "{headers:?}: {out}");
        store.commit().unwrap();
        assert_eq!(store.span_count(), 0, "{headers:?}: a span was written: {out}");
    }
    // A gRPC client: the content type of gRPC, no browser header.
    let port = addr.port();
    let out = tokio::task::spawn_blocking(move || curl_grpc(port, &["content-type: application/grpc", "te: trailers"], &frame)).await.unwrap();
    store.commit().unwrap();
    assert_eq!(store.span_count(), 1, "{out}");
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    close(store, app, dir);
}

/// One HTTP/1.1 request on a new connection, with `headers` (a `host` among them, or none): the status code and the
/// answer.
fn http1(port: u16, method: &str, path: &str, headers: &[&str], body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    for h in headers {
        req += h;
        req += "\r\n";
    }
    write!(s, "{req}\r\n{body}").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    (out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), out)
}

/// DNS rebinding (item 3 of the second review; D266): a page of `rebind.example`, whose name the attacker points at
/// 127.0.0.1, is the same origin as the server for the browser, so the cross-site rule lets it pass. With no keys on
/// a loopback address, the server answers only to `localhost` and loopback addresses (`Host`, gRPC `:authority`), on
/// every route; `--allowed-host` adds a name. Before: the score was written (`200 {"written":1}`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebound_host_name_is_refused_with_no_keys() {
    let dir = temp("rebind");
    let bin = start(&dir.join("store"), &["--allowed-host", "magpie.test"]);
    let p = bin.http;
    let score = r#"{"scores": [{"traceId": "t", "name": "q", "value": 1}]}"#;
    let json = "content-type: application/json";
    let (code, out) = http1(p, "POST", "/v1/scores", &["host: rebind.example", "origin: http://rebind.example", "sec-fetch-site: same-origin", json], score);
    assert_eq!(code, 403, "{out}");
    assert!(out.contains("HOST_NOT_ALLOWED") && !out.contains("rebind"), "{out}");
    for host in ["rebind.example", "rebind.example:4318", "127.0.0.1.rebind.example", "localhost.rebind.example", "[::1].rebind.example", "127.0.0.1:x"] {
        let h = format!("host: {host}");
        assert_eq!(http1(p, "GET", "/v1/storage", &[&h], "").0, 403, "{host}");
    }
    assert_eq!(http1(p, "GET", "/v1/storage", &[], "").0, 403, "no host");
    for host in [format!("127.0.0.1:{p}"), format!("localhost:{p}"), "LOCALHOST".into(), format!("[::1]:{p}"), "127.0.0.2".into(), format!("magpie.test:{p}")] {
        let h = format!("host: {host}");
        assert_eq!(http1(p, "GET", "/v1/storage", &[&h], "").0, 200, "{host}");
    }
    assert_eq!(http1(p, "POST", "/v1/scores", &["host: localhost", json], score).0, 200);
    // gRPC: the authority of HTTP/2.
    let rebound = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().origin("http://rebind.example".parse().unwrap());
    let e = raw_export(rebound.connect().await.unwrap(), None, vec![], false).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::PermissionDenied, "{e:?}");
    let local = tonic::transport::Endpoint::from_shared(format!("http://localhost:{}", bin.grpc)).unwrap();
    raw_export(local.connect().await.unwrap(), None, vec![], false).await.unwrap();
    drop(bin);

    // With keys a page has no key: no check of the name.
    let (key, line) = magpie_server::auth::new_key("default", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let bin = start(&dir.join("store"), &["--auth", "keys", "--keys-file", dir.join("keys.jsonl").to_str().unwrap()]);
    let auth = format!("authorization: Bearer {key}");
    assert_eq!(http1(bin.http, "GET", "/v1/storage", &["host: rebind.example", &auth], "").0, 200);
    assert_eq!(http1(bin.http, "GET", "/v1/storage", &["host: rebind.example"], "").0, 401);
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

/// base64url with no padding (the cursor's encoding).
fn b64url(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, x)| n | (*x as u32) << (16 - 8 * i));
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The echoes the second review found (item 6; D267): a number where a filter wants an object, a cursor whose
/// decoded list is a text of the client, and a gRPC `grpc-encoding` header that tonic quoted. Every message of the
/// engine now passes a list of known shapes, and one that is not on it gives a fixed reason and its hash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_value_comes_back_in_a_query_error_or_a_grpc_status() {
    let dir = temp("echo2");
    let (store, app) = one_store(&dir);
    let json = Some("application/json");
    let cursor = b64url(format!(r#"{{"list":"{M}","sort":"newest","time":1,"id":"a","n":1}}"#).as_bytes());
    let cases = [
        ("/v1/count", r#"{"filter": {"attributes": 987654321012345}}"#.to_string()),
        ("/v1/count", r#"{"filter": {"attributes": [987654321012345]}}"#.to_string()),
        ("/v1/search", format!(r#"{{"cursor": "{cursor}"}}"#)),
        ("/v1/aggregate", r#"{"groupBy": {"time": {"bucketMs": 1000}}, "thenBy": {"time": {"bucketMs": 987654321012345}}}"#.to_string()),
        ("/v1/aggregate", r#"{"percentiles": [{"p": 98.7654321012345}]}"#.to_string()),
        ("/v1/aggregate", r#"{"metrics": ["inputTokens"], "sort": {"by": {"percentile": 987654321012345}}}"#.to_string()),
    ];
    for (path, body) in &cases {
        let (status, text) = call(&app, "POST", path, json, body, &[]).await;
        assert!(status.is_client_error(), "{path} {body}: {status} {text}");
        no_marker(&format!("{path} {body}"), &text);
        assert!(!text.contains("987654321012345") && !text.contains("98.765"), "{path} {body}: {text}");
    }
    // gRPC: an encoding that is not known.
    let srv = Server::new(store.clone(), 1 << 20);
    let (addr, stop, server) = grpc(&srv).await;
    let port = addr.port();
    let out = tokio::task::spawn_blocking(move || {
        let enc = format!("grpc-encoding: {M}");
        curl_grpc(port, &["content-type: application/grpc", "te: trailers", &enc], &[1, 0, 0, 0, 0])
    })
    .await
    .unwrap();
    assert!(out.contains("grpc-status: 12"), "{out}");
    no_marker("grpc-encoding", &out);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    close(store, app, dir);
}

/// A number in a LangSmith run's `start_time` came back in the import's report and on its stderr (item 6).
#[test]
fn a_number_of_an_import_line_does_not_come_back() {
    let dir = temp("echo2-import");
    let line = r#"{"id": "r1", "trace_id": "r1", "name": "x", "run_type": "llm", "start_time": 987654321012345}"#;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["import", "--dir", dir.join("store").to_str().unwrap(), "--format", "langsmith", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(format!("{line}\n").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "nothing was imported");
    for text in [String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)] {
        assert!(!text.contains("987654321012345"), "{text}");
        assert!(text.contains("start_time"), "the field is still named: {text}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A gRPC message over `--max-body-bytes` is RESOURCE_EXHAUSTED, which the OTLP spec says not to send again (item 7
/// of the second review; D268): on the wire, and after gzip. Before: OUT_OF_RANGE on the wire, which OTLP clients
/// retry for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_grpc_message_is_resource_exhausted() {
    let dir = temp("grpc-size");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let srv = Server::new(store.clone(), 64 << 10);
    let (addr, stop, server) = grpc(&srv).await;
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
    let e = raw_export(channel.clone(), None, vec![0u8; (64 << 10) + 1], false).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::ResourceExhausted, "on the wire: {e:?}");
    let mut grpc_client = tonic::client::Grpc::new(channel.clone()).send_compressed(tonic::codec::CompressionEncoding::Gzip);
    grpc_client.ready().await.unwrap();
    let e = grpc_client.unary(tonic::Request::new(vec![0u8; (64 << 10) + 1]), axum::http::uri::PathAndQuery::from_static(EXPORT), Raw).await.map(drop).unwrap_err();
    assert_eq!(e.code(), tonic::Code::ResourceExhausted, "after gzip: {e:?}");
    // At the limit: taken (an empty request is 0 bytes; the limit is of the message).
    raw_export(channel, None, vec![], false).await.unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop(srv);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// One span with `n` attributes that have no key and no value: 2 bytes each in protobuf, some tens of bytes once
/// decoded, and one key once mapped. Every check after the decode lets it pass.
fn empty_attributes(n: usize) -> opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest {
    let mut req = otlp_proto(1, 1, "");
    req.resource_spans[0].scope_spans[0].spans[0].attributes = vec![Default::default(); n];
    req
}

/// `spans` spans with `per` empty attributes each: every list within `--max-list-items`, many messages in all.
fn spread_attributes(spans: usize, per: usize) -> opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest {
    let mut req = otlp_proto(spans, 1, "");
    for s in &mut req.resource_spans[0].scope_spans[0].spans {
        s.attributes = vec![Default::default(); per];
    }
    req
}

/// The decode of a request is measured before it is made (item 2 of the second review; D269): every message in the
/// protobuf (spans, attributes, values, events, links, resources, scopes) is counted with no allocation, and a JSON
/// body by its objects; a request whose decode would take more than `--ingest-memory-mb` is refused (413
/// DECODE_TOO_LARGE, gRPC RESOURCE_EXHAUSTED), and the ones that fit share that budget. Here the budget is 8 MiB and
/// the request has 20 spans of 10,000 empty attributes (400 KB of protobuf; each list within the list cap of D271,
/// which a list of 200,000 meets first). Before: decoded, then taken (200).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_decodes_to_much_is_refused_before_its_decode() {
    use prost::Message;
    let dir = temp("decode");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let srv = Server::new(store.clone(), 16 << 20).with_ingest_memory(8 << 20);
    let app = srv.http();
    let req = spread_attributes(20, 10_000);
    let proto = req.encode_to_vec();
    assert!(proto.len() < 500_000, "{}", proto.len());
    let call_bytes = |ct: &'static str, body: Vec<u8>| {
        let app = app.clone();
        async move {
            let r = Request::post("/v1/traces").header("content-type", ct).body(Body::from(body)).unwrap();
            let resp = app.oneshot(r).await.unwrap();
            let status = resp.status();
            (status, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned())
        }
    };
    let (status, text) = call_bytes("application/x-protobuf", proto.clone()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "protobuf: {text}");
    assert!(text.contains("DECODE_TOO_LARGE"), "{text}");
    let json = serde_json::to_vec(&req).unwrap();
    let (status, text) = call_bytes("application/json", json).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "json: {text}");
    assert!(text.contains("DECODE_TOO_LARGE"), "{text}");
    // Many empty spans (the shape of the 2.27 GB body of F78, smaller): refused by their count before the decode.
    let mut spans = otlp_proto(1, 1, "");
    spans.resource_spans[0].scope_spans[0].spans = vec![Default::default(); 200_000];
    let (status, text) = call_bytes("application/x-protobuf", spans.encode_to_vec()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");
    assert!(text.contains("TOO_MANY_SPANS"), "{text}");
    // A small request is taken.
    let (status, text) = call_bytes("application/x-protobuf", otlp_proto(1, 1, "").encode_to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    // Scores: a body of 10,000 empty objects (a list within the cap; 1 KiB each is over the budget of 8 MiB).
    let scores = format!(r#"{{"scores": [{}]}}"#, vec!["{}"; 10_000].join(","));
    let (status, text) = call(&app, "POST", "/v1/scores", Some("application/json"), &scores, &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "scores: {text}");
    assert!(text.contains("DECODE_TOO_LARGE"), "{text}");
    // gRPC.
    let (addr, stop, server) = grpc(&srv).await;
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
    let e = raw_export(channel.clone(), None, proto, false).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::ResourceExhausted, "{e:?}");
    assert!(e.message().contains("DECODE_TOO_LARGE"), "{e:?}");
    raw_export(channel, None, empty_attributes(10).encode_to_vec(), false).await.unwrap();
    store.commit().unwrap();
    assert_eq!(store.span_count(), 1, "only the small requests are written (one span id, twice)");
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop((srv, app));
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// An OTLP line of an import is measured before it is decoded too, with a quarter of the import's memory limit.
#[test]
fn an_import_line_that_decodes_to_much_is_skipped() {
    use magpie_server::import::{self, Format, Input};
    let dir = temp("decode-import");
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let text = format!("{}\n{}\n", serde_json::to_string(&empty_attributes(5_000)).unwrap(), otlp(2, 1, "small"));
    let opts = import::Options::new(Format::Otlp, 1 << 20, dir.join("tmp"));
    let input = Input { name: "in.ndjson".into(), reader: Box::new(std::io::Cursor::new(text.into_bytes())), bytes: None };
    let report = import::import(&store, vec![input], &opts, &mut |_| {}).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (2, 1), "{:?}", report.first_problems);
    assert!(report.first_problems[0].reason.contains("DECODE_TOO_LARGE"), "{:?}", report.first_problems);
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// F78, macOS only, run by hand (`-- --ignored --nocapture`): a plain decode with prost of a request with one list of
/// 1,000,000 empty attributes, dropped, ten times on one thread. The footprint grows by about the list each time: the
/// system allocator keeps the freed block and does not use it again. Not a test of the server: the source of a
/// number in F78.
#[test]
#[ignore]
fn the_allocator_keeps_a_freed_long_list() {
    use prost::Message;
    let footprint = || {
        let out = std::process::Command::new("footprint").args(["-p", &std::process::id().to_string()]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().find(|l| l.contains("Footprint")).unwrap_or("").to_string()
    };
    let body = empty_attributes(1_000_000).encode_to_vec();
    eprintln!("before: {}", footprint());
    for i in 1..=10 {
        drop(opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest::decode(&body[..]).unwrap());
        if i % 5 == 0 {
            eprintln!("after {i} decodes: {}", footprint());
        }
    }
}

/// The age of a gRPC connection closes it gracefully (item 4 of the second review; D270): an export in progress at
/// that moment ends, and is written. Here the age is 1 s and the export's message arrives at 2.5 s. Before: tonic
/// closed the connection by force at the age and 1 s, with no GOAWAY, and the client got UNKNOWN "transport error",
/// which the OTLP spec says not to send again: the batch was lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_export_in_progress_outlives_the_connection_age() {
    use prost::Message;
    let dir = temp("grpc-age");
    let bin = start(&dir.join("store"), &["--grpc-max-connection-age", "1s", "--durability", "os"]);
    let channel = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().connect().await.unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(1);
    let msg = otlp_proto(1, 1, "").encode_to_vec();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        tx.send(msg).await.unwrap();
    });
    let mut grpc_client = tonic::client::Grpc::new(channel.clone());
    grpc_client.ready().await.unwrap();
    let r = grpc_client
        .client_streaming(tonic::Request::new(tokio_stream::wrappers::ReceiverStream::new(rx)), axum::http::uri::PathAndQuery::from_static(EXPORT), Raw)
        .await;
    assert!(r.is_ok(), "the export in progress at the age: {:?}", r.err());
    // The channel opens a new connection by itself: the next export is taken too.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    raw_export(channel, None, otlp_proto(2, 1, "").encode_to_vec(), false).await.unwrap();
    // Both are in the store, after the next commit (0.5 s; longer on a machine busy with disk flushes: up to 30 s).
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (code, out) = http1(bin.http, "POST", "/v1/count", &["host: 127.0.0.1", "content-type: application/json"], "{}");
        assert_eq!(code, 200, "{out}");
        if out.contains(r#"{"count":2}"#) {
            break;
        }
        assert!(std::time::Instant::now() < end, "an accepted export is not in the store after 30 s: {out}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the cap on the length of one list (D271) ----

/// One request of each shape whose one list has `n` items: attributes of a span, of the resource, of the scope, of an
/// event; events and links of a span; values of an array and of a kvlist in an attribute, and of an array in an array.
fn long_lists(n: usize) -> Vec<(&'static str, opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest)> {
    use opentelemetry_proto::tonic::common::v1::{any_value::Value as V, AnyValue, ArrayValue, InstrumentationScope, KeyValue, KeyValueList};
    use opentelemetry_proto::tonic::resource::v1::Resource;
    use opentelemetry_proto::tonic::trace::v1::span::{Event, Link};
    let kv = |v: V| KeyValue { key: "a".into(), value: Some(AnyValue { value: Some(v) }), ..Default::default() };
    let with = |f: &dyn Fn(&mut opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest)| {
        let mut r = otlp_proto(1, 1, "");
        f(&mut r);
        r
    };
    vec![
        ("span attributes", empty_attributes(n)),
        ("resource attributes", with(&|r| r.resource_spans[0].resource = Some(Resource { attributes: vec![KeyValue::default(); n], ..Default::default() }))),
        ("scope attributes", with(&|r| r.resource_spans[0].scope_spans[0].scope = Some(InstrumentationScope { attributes: vec![KeyValue::default(); n], ..Default::default() }))),
        ("events", with(&|r| r.resource_spans[0].scope_spans[0].spans[0].events = vec![Event::default(); n])),
        ("links", with(&|r| r.resource_spans[0].scope_spans[0].spans[0].links = vec![Link::default(); n])),
        ("event attributes", with(&|r| r.resource_spans[0].scope_spans[0].spans[0].events = vec![Event { attributes: vec![KeyValue::default(); n], ..Default::default() }])),
        ("array values", with(&|r| r.resource_spans[0].scope_spans[0].spans[0].attributes = vec![kv(V::ArrayValue(ArrayValue { values: vec![AnyValue::default(); n] }))])),
        ("kvlist values", with(&|r| r.resource_spans[0].scope_spans[0].spans[0].attributes = vec![kv(V::KvlistValue(KeyValueList { values: vec![KeyValue::default(); n] }))])),
        ("nested array values", with(&|r| {
            let inner = AnyValue { value: Some(V::ArrayValue(ArrayValue { values: vec![AnyValue::default(); n] })) };
            r.resource_spans[0].scope_spans[0].spans[0].attributes = vec![kv(V::ArrayValue(ArrayValue { values: vec![inner] }))];
        })),
    ]
}

/// A list of more than `--max-list-items` (default 10,000) items is refused before the decode (D271), on HTTP
/// (protobuf and JSON) and gRPC: 413 / RESOURCE_EXHAUSTED `LIST_TOO_LONG`, which the OTLP spec says not to send again.
/// The requests of F78 that the decode budget took (one span with 3,500,000 and with 1,000,000 empty attributes) are
/// among them. A list of 10,000 is taken; the spans of a scope have their own cap (`--max-spans-per-request`).
/// Before: each of these was decoded and taken (200).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_over_the_cap_is_refused_before_its_decode() {
    use prost::Message;
    let dir = temp("list-cap");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let srv = Server::new(store.clone(), 16 << 20);
    let app = srv.http();
    let post = |ct: &'static str, body: Vec<u8>| {
        let app = app.clone();
        async move {
            let resp = app.oneshot(Request::post("/v1/traces").header("content-type", ct).body(Body::from(body)).unwrap()).await.unwrap();
            let status = resp.status();
            (status, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned())
        }
    };
    let (addr, stop, server) = grpc(&srv).await;
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
    for n in [3_500_000, 1_000_000] {
        let body = empty_attributes(n).encode_to_vec();
        let (status, text) = post("application/x-protobuf", body.clone()).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{n}: {text}");
        assert!(text.contains("LIST_TOO_LONG"), "{n}: {text}");
        let e = raw_export(channel.clone(), None, body, false).await.unwrap_err();
        assert_eq!(e.code(), tonic::Code::ResourceExhausted, "{n}: {e:?}");
        assert!(e.message().contains("LIST_TOO_LONG"), "{n}: {e:?}");
    }
    for (what, req) in long_lists(10_001) {
        let (status, text) = post("application/x-protobuf", req.encode_to_vec()).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{what}: {text}");
        assert!(text.contains("LIST_TOO_LONG"), "{what}: {text}");
        let (status, text) = post("application/json", serde_json::to_vec(&req).unwrap()).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{what}, JSON: {text}");
        let e = raw_export(channel.clone(), None, req.encode_to_vec(), false).await.unwrap_err();
        assert_eq!(e.code(), tonic::Code::ResourceExhausted, "{what}: {e:?}");
    }
    for (what, req) in long_lists(10_000) {
        let (status, text) = post("application/x-protobuf", req.encode_to_vec()).await;
        assert_eq!(status, StatusCode::OK, "{what}: {text}");
    }
    // 20,000 spans in one scope: under --max-spans-per-request, not a list over the cap (protobuf and JSON).
    let (status, text) = post("application/x-protobuf", otlp_proto(20_000, 1, "").encode_to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, text) = post("application/json", otlp(20_000, 1, "").into_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    drop((srv, app));
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The cap on an OTLP line of an import, and on the JSON bodies of the query API: an `or` of many filters, the
/// `traceIds` of a delete, a `words` text of many words, the scores of one write (D271).
#[tokio::test]
async fn the_list_cap_holds_for_imports_and_the_json_api() {
    use magpie_server::import::{self, Format, Input};
    let dir = temp("list-cap-api");
    let store = Store::open(dir.join("import"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let text = format!("{}\n{}\n", serde_json::to_string(&empty_attributes(10_001)).unwrap(), otlp(2, 1, "small"));
    let input = Input { name: "in.ndjson".into(), reader: Box::new(std::io::Cursor::new(text.into_bytes())), bytes: None };
    let report = import::import(&store, vec![input], &import::Options::new(Format::Otlp, 64 << 20, dir.join("tmp")), &mut |_| {}).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (2, 1), "{:?}", report.first_problems);
    assert!(report.first_problems[0].reason.contains("LIST_TOO_LONG"), "{:?}", report.first_problems);
    store.close().unwrap();

    let (store, app) = one_store(&dir);
    let json = Some("application/json");
    let many = |item: &str, n: usize| vec![item; n].join(",");
    let words = vec!["w"; 10_001].join(" ");
    let escaped = vec!["w"; 10_001].join("\\n");
    for (path, body) in [
        ("/v1/count", format!(r#"{{"filter": {{"or": [{}]}}}}"#, many("{}", 10_001))),
        ("/v1/traces/delete", format!(r#"{{"traceIds": [{}]}}"#, many(r#""t""#, 10_001))),
        ("/v1/count", format!(r#"{{"filter": {{"text": {{"words": "{words}"}}}}}}"#)),
        ("/v1/count", format!(r#"{{"filter": {{"text": {{"words": "{escaped}"}}}}}}"#)),
        ("/v1/scores", format!(r#"{{"scores": [{}]}}"#, many(r#"{"traceId": "t", "name": "q", "value": 1}"#, 10_001))),
        // The array form of a request (serde reads a struct also from an array of its fields): counted the same.
        ("/v1/count", format!(r#"[{{"or": [{}]}}]"#, many("{}", 10_001))),
        ("/v1/traces/delete", format!(r#"[[{}]]"#, many(r#""t""#, 10_001))),
        ("/v1/scores", format!(r#"[[{}]]"#, many(r#"{"traceId": "t", "name": "q", "value": 1}"#, 10_001))),
    ] {
        let (status, text) = call(&app, "POST", path, json, &body, &[]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}: {text}");
        assert!(text.contains("LIST_TOO_LONG"), "{path}: {text}");
    }
    let ok = format!(r#"{{"traceIds": [{}]}}"#, many(r#""t""#, 10_000));
    assert_eq!(call(&app, "POST", "/v1/traces/delete", json, &ok, &[]).await.0, StatusCode::OK);
    close(store, app, dir);
}

/// The host check as the Docker image runs it (`--allowed-host localhost` on `0.0.0.0`; here on 127.0.0.1): an IP
/// address as the host always passes (a Kubernetes probe sends the pod's IP; a rebound page always sends its own name,
/// never an IP), and with keys there is no check (D274; the third review, item 3). A service name with no keys needs
/// `--allowed-host`. Before: `Host: 10.1.2.3` got 403, also with a valid key, and gRPC got PERMISSION_DENIED.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ip_address_passes_the_host_check_and_keys_turn_it_off() {
    let dir = temp("host-ip");
    let bin = start(&dir.join("store"), &["--allowed-host", "localhost"]);
    for host in ["10.1.2.3:4318", "10.1.2.3", "[fd00::1]:4318", "192.168.0.7"] {
        let h = format!("host: {host}");
        assert_eq!(http1(bin.http, "GET", "/healthz", &[&h], "").0, 200, "{host}");
        assert_eq!(http1(bin.http, "GET", "/v1/storage", &[&h], "").0, 200, "{host}");
    }
    assert_eq!(http1(bin.http, "GET", "/v1/storage", &["host: magpie:4318"], "").0, 403, "a service name with no keys");
    let by_ip = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().origin("http://10.1.2.3:4317".parse().unwrap());
    raw_export(by_ip.connect().await.unwrap(), None, vec![], false).await.unwrap();
    drop(bin);
    let bin = start(&dir.join("store"), &["--allowed-host", "localhost", "--allowed-host", "magpie"]);
    assert_eq!(http1(bin.http, "GET", "/v1/storage", &["host: magpie:4318"], "").0, 200, "a listed service name");
    drop(bin);
    // With keys: no check, also with --allowed-host (the image gives it always).
    let (key, line) = magpie_server::auth::new_key("default", "read,write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let bin = start(&dir.join("store"), &["--allowed-host", "localhost", "--auth", "keys", "--keys-file", dir.join("keys.jsonl").to_str().unwrap()]);
    let auth = format!("authorization: Bearer {key}");
    for host in ["magpie:4318", "magpie.observability.svc.cluster.local:4318"] {
        let h = format!("host: {host}");
        assert_eq!(http1(bin.http, "GET", "/v1/storage", &[&h, &auth], "").0, 200, "{host} with a key");
    }
    let named = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().origin("http://magpie:4317".parse().unwrap());
    raw_export(named.connect().await.unwrap(), Some(&key), vec![], false).await.unwrap();
    drop(bin);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the third review of ANU-84 ----

/// A protobuf field of length-delimited bytes: its tag and its bytes.
fn pb(tag: u32, inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |mut n: u64| {
        while n >= 0x80 {
            out.push((n as u8) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    };
    put(((tag as u64) << 3) | 2);
    put(inner.len() as u64);
    out.extend_from_slice(inner);
    out
}

/// A request whose span has one attribute whose value holds `copies` copies of `array_value`, each with `per`
/// empty values: prost merges the copies into one list of `copies * per` values.
fn repeated_array_value(copies: usize, per: usize) -> Vec<u8> {
    let values: Vec<u8> = pb(1, &[]).repeat(per);
    let any: Vec<u8> = pb(5, &values).repeat(copies);
    let kv = [pb(1, b"k"), pb(2, &any)].concat();
    let span = [pb(1, &[1; 16]), pb(2, &[1; 8]), pb(5, b"s"), pb(9, &kv)].concat();
    pb(1, &pb(2, &pb(2, &span)))
}

/// A field that holds one message (`AnyValue.array_value`, `ResourceSpans.resource`, ...) and comes more than once
/// is refused with 400 before the decode (D273; the third review, item 2a): prost would merge the copies, so their
/// lists join past `--max-list-items` while each copy is under it. No OTLP encoder sends a field twice. Before: the
/// reviewer's request of 350 copies of 10,000 values (3,500,000 in one decoded list) got 200, and 16 of them left
/// 1.7 GB on macOS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_field_of_one_message_that_comes_twice_is_refused() {
    let dir = temp("repeat-single");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let srv = Server::new(store.clone(), 16 << 20);
    let app = srv.http();
    let attrs: Vec<u8> = pb(1, &[]).repeat(10_000);
    let resource_twice = pb(1, &[pb(1, &attrs).repeat(100), pb(2, &[])].concat());
    for (what, body) in [("array_value x350", repeated_array_value(350, 10_000)), ("array_value x2", repeated_array_value(2, 6_000)), ("resource x100", resource_twice)] {
        let r = Request::post("/v1/traces").header("content-type", "application/x-protobuf").body(Body::from(body.clone())).unwrap();
        let resp = app.clone().oneshot(r).await.unwrap();
        let status = resp.status();
        let text = String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned();
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {text}");
        assert!(text.contains("comes twice"), "{what}: {text}");
        let (addr, stop, server) = grpc(&srv).await;
        let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}")).unwrap().connect().await.unwrap();
        let e = raw_export(channel, None, body, false).await.unwrap_err();
        assert_eq!(e.code(), tonic::Code::InvalidArgument, "{what}: {e:?}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
    // One copy is taken.
    let r = Request::post("/v1/traces").header("content-type", "application/x-protobuf").body(Body::from(repeated_array_value(1, 10_000))).unwrap();
    assert_eq!(app.clone().oneshot(r).await.unwrap().status(), StatusCode::OK);
    drop((srv, app));
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The JSON count (D272, D273; the third review, items 1 and 2b), on the server: the reviewer's OTLP/JSON body of 2
/// MB with 30 nested `arrayValue`s (it took the server to 1.04 GB with 200) and a score body of 16 MB of zeros (298
/// MB, then 400) are refused before the decode; an array under a `"spans"` key that is not the spans of a scope (in
/// an attribute, in a score) counts for the list cap. Before: 200, 400 after the decode, and the arrays not counted.
#[tokio::test]
async fn the_json_count_holds_for_nested_values_scores_and_other_spans() {
    let dir = temp("json-count");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), magpie_server::MAX_BODY).http(); // the default body limit
    let json = Some("application/json");
    let zeros = |n: usize| format!("[{}]", vec!["0"; n].join(","));
    let lists = |k: usize| format!("[{}]", vec![zeros(10_000); k].join(","));
    let objects = |k: usize| format!("[{}]", vec![format!(r#"{{"z":{}}}"#, zeros(10_000)); k].join(",")); // OTLP/JSON refuses lists of lists (D275)
    let with_value = |v: &str| {
        format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":[{{"key":"k","value":{v}}}]}}]}}]}}]}}"#)
    };
    let mut nested = format!(r#"{{"zz":{}}}"#, objects(100));
    for _ in 0..30 {
        nested = format!(r#"{{"arrayValue":{{"values":[{nested}]}}}}"#);
    }
    let (status, text) = call(&app, "POST", "/v1/traces", json, &with_value(&nested), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "nested: {text}");
    assert!(text.contains("DECODE_TOO_LARGE"), "{text}");
    let scores = format!(r#"{{"scores":[{{"traceId":"t","name":"n","value":1,"x":{}}}]}}"#, lists(800));
    let (status, text) = call(&app, "POST", "/v1/scores", json, &scores, &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "scores: {text}");
    assert!(text.contains("DECODE_TOO_LARGE"), "{text}");
    for (path, body) in [
        ("/v1/traces", with_value(&format!(r#"{{"spans":{}}}"#, zeros(10_001)))),
        ("/v1/scores", format!(r#"{{"scores":[{{"traceId":"t","name":"n","value":1,"spans":{}}}]}}"#, zeros(10_001))),
    ] {
        let (status, text) = call(&app, "POST", path, json, &body, &[]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}: {text}");
        assert!(text.contains("LIST_TOO_LONG"), "{path}: {text}");
    }
    close(store, app, dir);
}

// ---- the re-check of 0cd08d6 (D275) ----

/// POST an OTLP/JSON body to `/v1/traces` of `app`: the status and the text of the answer.
async fn post_json(app: &axum::Router, body: String) -> (StatusCode, String) {
    let resp = app.clone().oneshot(Request::post("/v1/traces").header("content-type", "application/json").body(Body::from(body)).unwrap()).await.unwrap();
    let status = resp.status();
    (status, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned())
}

/// The re-check's bodies in the array form of a struct (serde reads a struct also from an array of its fields; the
/// count did not follow it): 30 nested `arrayValue`s written as `[[..]]` in an attribute `["k", value]` (2 MB; it took
/// the server to 1.04 GB, then 200) and a body of 16 MiB of spans written as `[]` (counted 391 MB, 2.4 GB held, then
/// 413 after the decode). An array directly in an array is refused with 400 before the decode (D275): no OTLP encoder
/// writes one. Also on an import line. Before: 200, 413 after the decode, and the import took the line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_array_form_of_a_struct_is_refused_before_its_decode() {
    use magpie_server::import::{self, Format, Input};
    let dir = temp("array-form");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts.clone()).unwrap());
    let app = Server::new(store.clone(), magpie_server::MAX_BODY).http(); // the default body limit
    let zeros = format!("[{}]", vec![format!("[{}]", vec!["0"; 10_000].join(",")); 100].join(","));
    let mut v = format!(r#"{{"zz":{zeros}}}"#);
    for _ in 0..30 {
        v = format!(r#"{{"arrayValue":[[{v}]]}}"#);
    }
    let attrs = |a: &str| format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":{a}}}]}}]}}]}}"#);
    let empty = format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, vec!["[]"; 5_592_000].join(","));
    assert!(empty.len() <= 16 << 20);
    for (what, body) in [("30 nested arrayValues [[..]]", attrs(&format!(r#"[["k",{v}]]"#))), ("5,592,000 spans []", empty)] {
        let (status, text) = post_json(&app, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {text}");
        assert!(text.contains("an array directly in an array"), "{what}: {text}");
    }
    // The same attribute as an object is taken.
    let (status, text) = post_json(&app, attrs(r#"[{"key":"k","value":{"arrayValue":{"values":[{"intValue":"1"}]}}}]"#)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();

    let store = Store::open(dir.join("import"), opts).unwrap();
    let text = format!("{}\n{}\n", attrs(r#"[["k",{"intValue":"1"}]]"#), otlp(2, 1, "small"));
    let input = Input { name: "in.ndjson".into(), reader: Box::new(std::io::Cursor::new(text.into_bytes())), bytes: None };
    let report = import::import(&store, vec![input], &import::Options::new(Format::Otlp, 64 << 20, dir.join("tmp")), &mut |_| {}).unwrap();
    assert_eq!((report.spans, report.skipped_lines), (2, 1), "{:?}", report.first_problems);
    assert!(report.first_problems[0].reason.contains("an array directly in an array"), "{:?}", report.first_problems);
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The spans of an OTLP/JSON body are counted before the decode, as for protobuf (the re-check, item 2: the JSON count
/// was always 0, and 16 requests of 800,000 empty spans of 2.4 MB took the server to 3.2 GB). A body of 100,001 spans
/// with a field the decode refuses tells the two apart: 413 `TOO_MANY_SPANS` before the decode, 400 after it. Before:
/// 400 (decoded).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_spans_are_counted_before_the_decode() {
    let dir = temp("json-spans");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), 16 << 20).http();
    let spans = |n: usize, tail: &str| format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]{tail}}}]}}]}}"#, vec!["{}"; n].join(","));
    for (n, tail) in [(100_001, r#","schemaUrl":5"#), (800_000, "")] {
        let (status, text) = post_json(&app, spans(n, tail)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{n}: {text}");
        assert!(text.contains("TOO_MANY_SPANS"), "{n}: {text}");
    }
    // Spread over scopes and resources, they add up.
    let parts = format!(r#"{{"resourceSpans":[{}]}}"#, vec![format!(r#"{{"scopeSpans":[{0},{0}]}}"#, format!(r#"{{"spans":[{}]}}"#, vec!["{}"; 25_001].join(","))); 2].join(","));
    let (status, text) = post_json(&app, parts).await;
    assert!(status == StatusCode::PAYLOAD_TOO_LARGE && text.contains("TOO_MANY_SPANS"), "{status}: {text}");
    // At the cap, the decode answers. (`schemaUrl` is not read since D-ur-3, so its wrong type is no error any more:
    // the 100,000 empty spans are read, and each is refused alone for its ids.)
    let (status, text) = post_json(&app, spans(100_000, r#","schemaUrl":5"#)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains(r#""rejectedSpans":"100000""#), "{}", &text[..text.len().min(300)]);
    close(store, app, dir);
}

/// An ordinary dense batch near the body limit fits the decode budget (the re-check, item 3; D275): the reviewer's
/// 15 MiB of 8,872 spans with 40 small int attributes each was counted at 658 MB (41 times its bytes; the decode takes
/// 2.6 times) and got 413 `DECODE_TOO_LARGE`, which an exporter drops. Each object now costs what it becomes (an
/// attribute a `KeyValue`, an `AnyValue` nothing more). Before: 413.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_json_batch_near_the_body_limit_is_taken() {
    let dir = temp("dense-json");
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), 16 << 20).http();
    let attrs = (0..40).map(|j| format!(r#"{{"key":"a{j}","value":{{"intValue":"{j}"}}}}"#)).collect::<Vec<_>>().join(",");
    let (mut spans, mut size) = (Vec::new(), 0);
    while size < 15 << 20 {
        let n = spans.len() + 1;
        let s = format!(r#"{{"traceId":"{n:032x}","spanId":"{n:016x}","name":"op","kind":2,"startTimeUnixNano":"1733200000000000000","endTimeUnixNano":"1733200000123000000","attributes":[{attrs}]}}"#);
        size += s.len() + 1;
        spans.push(s);
    }
    let n = spans.len();
    let body = format!(r#"{{"resourceSpans":[{{"resource":{{"attributes":[{{"key":"service.name","value":{{"stringValue":"svc"}}}}]}},"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, spans.join(","));
    assert!(n == 8_872 && body.len() > 15 << 20, "{n} spans, {} bytes", body.len());
    let (status, text) = post_json(&app, body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    store.commit().unwrap();
    assert_eq!(store.span_count(), n as u64);
    close(store, app, dir);
}
