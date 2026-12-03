//! Hardening before the first release (ANU-84, D260..): cross-site writes, the size of a mapped OTLP request,
//! no submitted text in an error, admission before a body is read, and deadlines for slow clients.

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
/// is made, and refused when its spans with their copies are more than `--max-mapped-bytes` (default 4 times the body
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
