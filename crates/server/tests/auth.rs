//! API keys (ANU-52): a key's tenant decides the store, a missing or unknown key is a 401, a key without the right a
//! 403, a header that names another tenant is refused, the key file is read again, gRPC takes the key from its
//! metadata, and TLS on both ports.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{new_key, new_key_until, Keys};
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

const T0: u64 = 1_764_000_000_000_000_000;
const H: &str = "x-magpie-tenant";

fn opts() -> Options {
    // No write log and no commit timer: a close commits, and the tests read after `close_all`.
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-auth-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Keys `(tenant, rights)` -> the keys, in that order, and the key file text.
fn keys(list: &[(&str, &str)]) -> (Vec<String>, String) {
    let (mut keys, mut file) = (Vec::new(), String::from("# test keys\n"));
    for (tenant, rights) in list {
        let (key, line) = new_key(tenant, rights).unwrap();
        keys.push(key);
        file += &line;
        file.push('\n');
    }
    (keys, file)
}

struct Env {
    tenants: Arc<Tenants>,
    srv: Server,
    app: Router,
    dir: PathBuf,
    keys: Arc<Keys>,
}

/// One store per tenant, with the keys in `file`.
fn env(name: &str, file: &str) -> Env {
    let dir = temp(name);
    std::fs::write(dir.join("keys.jsonl"), file).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), false).unwrap());
    let tenants = Arc::new(Tenants::new(dir.join("tenants"), opts(), 10).unwrap());
    let srv = Server::with_tenants(tenants.clone(), 16 << 20).with_keys(keys.clone());
    Env { app: srv.http(), srv, tenants, dir, keys }
}

impl Env {
    fn finish(self) {
        let Env { tenants, srv, app, dir, keys } = self;
        drop((srv, app, keys));
        assert!(tenants.close_all());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

async fn call(app: &Router, key: Option<&str>, tenant: Option<&str>, req: axum::http::request::Builder, body: Body) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = match key {
        Some(k) => req.header("authorization", format!("Bearer {k}")),
        None => req,
    };
    let req = match tenant {
        Some(t) => req.header(H, t),
        None => req,
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    (status, headers, axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec())
}

async fn otlp(app: &Router, key: Option<&str>, tenant: Option<&str>, spans: Vec<Span>) -> StatusCode {
    let req = Request::post("/v1/traces").header("content-type", "application/x-protobuf");
    call(app, key, tenant, req, Body::from(request(spans).encode_to_vec())).await.0
}

async fn post(app: &Router, key: Option<&str>, tenant: Option<&str>, path: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::post(path).header("content-type", "application/json");
    let (status, _, body) = call(app, key, tenant, req, Body::from(body.to_string())).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn get(app: &Router, key: Option<&str>, path: &str) -> (StatusCode, Value) {
    let (status, _, body) = call(app, key, None, Request::get(path), Body::empty()).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// A query route: `(method, path, body)`.
type Route = (&'static str, String, Value);

async fn query(app: &Router, key: Option<&str>, (method, path, body): &Route) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = Request::builder().method(*method).uri(path).header("content-type", "application/json");
    call(app, key, None, req, if body.is_null() { Body::empty() } else { Body::from(body.to_string()) }).await
}

async fn count(app: &Router, key: &str, words: &str) -> u64 {
    let (status, r) = post(app, Some(key), None, "/v1/count", json!({"filter": {"text": {"words": words}}})).await;
    assert_eq!(status, StatusCode::OK, "{words}: {r}");
    r["count"].as_u64().unwrap()
}

fn chat(trace: u8, id: u8, prompt: &str) -> Span {
    let kv = |k: &str, v: &str| KeyValue { key: k.into(), value: Some(AnyValue { value: Some(Av::StringValue(v.into())) }), ..Default::default() };
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        name: "chat gpt-4o".into(),
        kind: 3,
        start_time_unix_nano: T0 + id as u64 * 1_000_000,
        end_time_unix_nano: T0 + (id as u64 + 100) * 1_000_000,
        attributes: vec![kv("gen_ai.operation.name", "chat"), kv("gen_ai.prompt", prompt), kv("session.id", "s1")],
        ..Default::default()
    }
}

fn request(spans: Vec<Span>) -> ExportTraceServiceRequest {
    ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans, ..Default::default() }], ..Default::default() }] }
}

fn hexid(b: u8, n: usize) -> String {
    format!("{b:02x}").repeat(n)
}

#[tokio::test]
async fn a_key_reads_and_writes_only_its_own_tenant() {
    let (k, file) = keys(&[("acme", "read,write"), ("globex", "read,write")]);
    let (acme, globex) = (k[0].as_str(), k[1].as_str());
    let e = env("own", &file);
    let app = &e.app;
    // The same trace id from both keys: two tenants, two traces.
    assert_eq!(otlp(app, Some(acme), None, vec![chat(0x11, 1, "refund for acme")]).await, StatusCode::OK);
    assert_eq!(otlp(app, Some(globex), None, vec![chat(0x11, 1, "invoice for globex")]).await, StatusCode::OK);
    // A header that names the key's own tenant is fine; one that names another tenant is refused, and writes nothing.
    assert_eq!(otlp(app, Some(acme), Some("acme"), vec![chat(0x11, 2, "acme again")]).await, StatusCode::OK);
    assert_eq!(otlp(app, Some(acme), Some("globex"), vec![chat(0x11, 3, "acme into globex")]).await, StatusCode::FORBIDDEN);
    let (status, r) = post(app, Some(globex), Some("acme"), "/v1/count", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{r}");
    assert!(r["error"].as_str().unwrap().contains("is not the tenant of this API key"), "{r}");
    let (status, _) = post(app, Some(acme), Some("globex"), "/v1/scores", json!({"scores": [{"traceId": hexid(0x11, 16), "name": "x", "value": 1.0}]})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, r) = post(app, Some(acme), None, "/v1/scores", json!({"scores": [{"traceId": hexid(0x11, 16), "name": "helpful", "value": 1.0}]})).await;
    assert_eq!((status, &r["written"]), (StatusCode::OK, &json!(1)));
    assert!(e.tenants.close_all());

    assert_eq!((count(app, acme, "acme").await, count(app, acme, "globex").await, count(app, acme, "invoice").await), (2, 0, 0));
    assert_eq!((count(app, globex, "globex").await, count(app, globex, "acme").await, count(app, globex, "refund").await), (1, 0, 0));
    let (_, r) = get(app, Some(acme), &format!("/v1/traces/{}", hexid(0x11, 16))).await;
    assert_eq!((r["spans"].as_array().unwrap().len(), &r["spans"][0]["input"]), (2, &json!("refund for acme")));
    let (_, r) = get(app, Some(globex), &format!("/v1/traces/{}", hexid(0x11, 16))).await;
    assert_eq!((r["spans"].as_array().unwrap().len(), &r["spans"][0]["input"]), (1, &json!("invoice for globex")));
    let (_, r) = get(app, Some(acme), &format!("/v1/traces/{}/scores", hexid(0x11, 16))).await;
    assert_eq!(r["scores"].as_array().unwrap().len(), 1);
    let (_, r) = get(app, Some(globex), &format!("/v1/traces/{}/scores", hexid(0x11, 16))).await;
    assert_eq!(r["scores"], json!([]));
    let mut dirs: Vec<_> = std::fs::read_dir(e.dir.join("tenants")).unwrap().map(|d| d.unwrap().file_name()).collect();
    dirs.sort();
    assert_eq!(dirs, ["acme", "globex"], "the refused writes made no store");
    e.finish();
}

#[tokio::test]
async fn no_key_or_a_wrong_key_is_401_and_a_missing_right_is_403() {
    let (k, file) = keys(&[("acme", "read,write"), ("acme", "read"), ("acme", "write")]);
    let (rw, read, write) = (k[0].as_str(), k[1].as_str(), k[2].as_str());
    let e = env("rights", &file);
    let app = &e.app;
    let id = hexid(0x11, 16);
    let score = json!({"scores": [{"traceId": id, "name": "x", "value": 1.0}]});
    let reads: [Route; 16] = [
        ("POST", "/v1/sessions/find".to_string(), json!({})),
        ("POST", "/v1/contracts/check".into(), json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {"kind": "tool_call"}}]}})),
        ("POST", "/v1/contracts/verify".into(), json!({"contract": {"version": 1, "scope": {}, "mode": "forbid", "predicate": {"steps": [{"span": {}}]}}, "knownFailures": ["t1"], "knownSuccesses": []})),
        ("GET", "/v1/sessions/s1".into(), Value::Null),
        ("POST", "/v1/search".into(), json!({})),
        ("POST", "/v1/count".into(), json!({})),
        ("POST", "/v1/traces/find".into(), json!({})),
        ("POST", "/v1/aggregate".into(), json!({})),
        ("GET", format!("/v1/traces/{id}"), Value::Null),
        ("GET", format!("/v1/traces/{id}/scores"), Value::Null),
        ("GET", format!("/v1/traces/{id}/spans?limit=5"), Value::Null),
        ("GET", format!("/v1/traces/{id}/spans/{}", hexid(1, 8)), Value::Null),
        ("POST", "/v1/export".into(), json!({})),
        ("POST", "/v1/export/scores".into(), json!({})),
        ("GET", "/v1/mask".into(), Value::Null),
        ("GET", "/v1/version".into(), Value::Null),
    ];
    assert_eq!(otlp(app, Some(write), None, vec![chat(0x11, 1, "hello")]).await, StatusCode::OK);
    assert_eq!(post(app, Some(write), None, "/v1/scores", score.clone()).await.0, StatusCode::OK);
    assert!(e.tenants.close_all());

    let wrong = new_key("acme", "read,write").unwrap().0; // a real key, not in the file
    for bad in [None, Some(wrong.as_str()), Some("")] {
        assert_eq!(otlp(app, bad, None, vec![chat(0x11, 2, "x")]).await, StatusCode::UNAUTHORIZED, "{bad:?}");
        assert_eq!(post(app, bad, None, "/v1/scores", score.clone()).await.0, StatusCode::UNAUTHORIZED);
        for r in &reads {
            let (status, headers, body) = query(app, bad, r).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{bad:?} {r:?}");
            assert_eq!(headers["www-authenticate"], "Bearer");
            assert!(serde_json::from_slice::<Value>(&body).unwrap()["error"].is_string());
        }
    }
    // only "Bearer <key>" (the scheme in any case, spaces around the key are fine)
    for (value, want) in [
        (format!("Basic {rw}"), StatusCode::UNAUTHORIZED),
        (rw.to_string(), StatusCode::UNAUTHORIZED),
        ("Bearer".into(), StatusCode::UNAUTHORIZED),
        (format!("Bearer {rw}x"), StatusCode::UNAUTHORIZED),
        (format!("bearer  {rw} "), StatusCode::OK),
    ] {
        let req = Request::post("/v1/count").header("authorization", &value).header("content-type", "application/json");
        assert_eq!(e.app.clone().oneshot(req.body(Body::from("{}")).unwrap()).await.unwrap().status(), want, "{value:?}");
    }
    // OTLP errors keep the OTLP shape: a google.rpc.Status in the content type of the request
    let req = Request::post("/v1/traces").header("content-type", "application/json");
    let (status, headers, body) = call(app, None, None, req, Body::from("{}")).await;
    assert_eq!((status, &headers["content-type"]), (StatusCode::UNAUTHORIZED, &"application/json".parse().unwrap()));
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], 3);
    // /healthz needs no key
    assert_eq!(get(app, None, "/healthz").await.0, StatusCode::OK);

    // A read-only key cannot write; a write-only key cannot read.
    assert_eq!(otlp(app, Some(read), None, vec![chat(0x11, 3, "x")]).await, StatusCode::FORBIDDEN);
    let (status, r) = post(app, Some(read), None, "/v1/scores", score.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(r["error"], "this API key may not write");
    for r in &reads {
        assert_eq!(query(app, Some(write), r).await.0, StatusCode::FORBIDDEN, "{r:?}");
        assert_eq!(query(app, Some(read), r).await.0, StatusCode::OK, "{r:?}");
        assert_eq!(query(app, Some(rw), r).await.0, StatusCode::OK, "{r:?}");
    }
    assert_eq!(otlp(app, Some(rw), None, vec![chat(0x11, 4, "x")]).await, StatusCode::OK);
    assert!(e.tenants.close_all());
    let (_, r) = post(app, Some(read), None, "/v1/count", json!({})).await;
    assert_eq!(r["count"], 2, "spans 1 and 4: only keys with the write right wrote");
    e.finish();
}

#[tokio::test]
async fn the_key_file_is_read_again() {
    let (k, file) = keys(&[("acme", "read")]);
    let (b, line_b) = new_key("acme", "read").unwrap();
    let a = k[0].as_str();
    let e = env("reload", &file);
    let app = &e.app;
    let path = e.dir.join("keys.jsonl");
    let status = |key: String| async move { post(app, Some(&key), None, "/v1/count", json!({})).await.0 };
    assert_eq!(status(a.into()).await, StatusCode::NOT_FOUND); // known key, tenant with no data yet
    assert_eq!(status(b.clone()).await, StatusCode::UNAUTHORIZED);
    assert_eq!(e.keys.reload(), Ok(None), "no change");

    std::fs::write(&path, format!("{file}{line_b}\n")).unwrap();
    assert_eq!(e.keys.reload(), Ok(Some(2)));
    assert_eq!(status(b.clone()).await, StatusCode::NOT_FOUND);

    // A bad file keeps the keys from before, and is reported once.
    std::fs::write(&path, format!("{file}{line_b}\nnot json\n")).unwrap();
    let err = e.keys.reload().unwrap_err();
    assert!(err.contains("line 4") && err.contains("keys.jsonl"), "{err}"); // line 1 is a comment
    assert!(!err.contains(&b) && !err.contains(a), "an error never holds a key");
    assert_eq!(e.keys.reload(), Ok(None));
    assert_eq!((status(a.into()).await, status(b.clone()).await), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    std::fs::remove_file(&path).unwrap();
    assert!(e.keys.reload().is_err());
    assert_eq!(e.keys.len(), 2);

    // A removed key stops working.
    std::fs::write(&path, format!("{line_b}\n")).unwrap();
    assert_eq!(e.keys.reload(), Ok(Some(1)));
    assert_eq!((status(a.into()).await, status(b).await), (StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND));
    e.finish();
}

/// Serves `srv` over gRPC on a free port as the binary does (`serve::grpc`), with `tls` if given. Returns the address
/// and a stop handle.
async fn serve_grpc(srv: &Server, tls: Option<Arc<tokio_rustls::rustls::ServerConfig>>) -> (std::net::SocketAddr, tokio::sync::oneshot::Sender<()>, tokio::task::JoinHandle<Result<(), ()>>) {
    use magpie_server::serve;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let router = tonic::service::Routes::new(srv.grpc()).prepare().into_axum_router();
    let (first, age) = (std::time::Duration::from_secs(30), std::time::Duration::from_secs(600));
    let stopped = async {
        let _ = stopped.await;
    };
    let server = tokio::spawn(async move {
        match tls {
            None => serve::grpc(serve::Capped::new(listener, 64), router, first, age, stopped).await,
            Some(t) => serve::grpc(magpie_server::tls::TlsListener::new(listener, t).unwrap(), router, first, age, stopped).await,
        }
        Ok(())
    });
    (addr, stop, server)
}

fn grpc_request(key: Option<&str>, tenant: Option<&str>, span: Span) -> tonic::Request<ExportTraceServiceRequest> {
    let mut req = tonic::Request::new(request(vec![span]));
    if let Some(k) = key {
        req.metadata_mut().insert("authorization", format!("Bearer {k}").parse().unwrap());
    }
    if let Some(t) = tenant {
        req.metadata_mut().insert(H, t.parse().unwrap());
    }
    req
}

#[tokio::test]
async fn grpc_takes_the_key_from_metadata() {
    let (k, file) = keys(&[("acme", "read,write"), ("acme", "read"), ("globex", "read")]);
    let (acme, read, globex) = (k[0].as_str(), k[1].as_str(), k[2].as_str());
    let e = env("grpc", &file);
    let (addr, stop, server) = serve_grpc(&e.srv, None).await;
    let mut client = TraceServiceClient::connect(format!("http://{addr}")).await.unwrap();
    let wrong = new_key("acme", "write").unwrap().0;
    for (key, tenant, code) in [
        (None, None, tonic::Code::Unauthenticated),
        (Some(wrong.as_str()), None, tonic::Code::Unauthenticated),
        (Some(read), None, tonic::Code::PermissionDenied),
        (Some(acme), Some("globex"), tonic::Code::PermissionDenied),
    ] {
        let err = client.export(grpc_request(key, tenant, chat(0x33, 9, "refused"))).await.unwrap_err();
        assert_eq!(err.code(), code, "{key:?} {tenant:?}: {err}");
    }
    client.export(grpc_request(Some(acme), None, chat(0x33, 1, "grpc parcel"))).await.unwrap();
    client.export(grpc_request(Some(acme), Some("acme"), chat(0x33, 2, "grpc parcel two"))).await.unwrap();
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();

    assert!(e.tenants.close_all());
    assert_eq!((count(&e.app, acme, "parcel").await, count(&e.app, acme, "refused").await), (2, 0));
    assert_eq!(post(&e.app, Some(globex), None, "/v1/count", json!({})).await.0, StatusCode::NOT_FOUND, "nothing went to globex");
    e.finish();
}

#[tokio::test]
async fn one_store_takes_keys_of_tenant_default() {
    let dir = temp("one");
    let (k, file) = keys(&[("default", "read,write")]);
    let key = k[0].as_str();
    std::fs::write(dir.join("keys.jsonl"), &file).unwrap();
    // a key of another tenant: the server would keep its data with everyone else's
    std::fs::write(dir.join("acme.jsonl"), new_key("acme", "read").unwrap().1).unwrap();
    assert!(Keys::open(dir.join("acme.jsonl"), true).err().unwrap().contains("one store"));
    assert!(Keys::open(dir.join("acme.jsonl"), false).is_ok());

    let store = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).http();
    assert_eq!(otlp(&app, None, None, vec![chat(1, 1, "lonely")]).await, StatusCode::UNAUTHORIZED);
    assert_eq!(otlp(&app, Some(key), None, vec![chat(1, 1, "lonely")]).await, StatusCode::OK);
    assert_eq!(otlp(&app, Some(key), Some("default"), vec![chat(1, 2, "lonely too")]).await, StatusCode::OK);
    assert_eq!(otlp(&app, Some(key), Some("acme"), vec![chat(1, 3, "x")]).await, StatusCode::FORBIDDEN);
    store.commit().unwrap();
    assert_eq!(count(&app, key, "lonely").await, 2);
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A test CA and a server certificate for localhost and 127.0.0.1 that it signed, made with the `openssl` command.
/// Returns the CA certificate (PEM) and the paths of the server's certificate and key. (A rustls client refuses a
/// server certificate that says it is a CA, `CaUsedAsEndEntity`, so there are two.)
fn certs(dir: &Path) -> (Vec<u8>, PathBuf, PathBuf) {
    let run = |args: &[&str]| {
        let out = std::process::Command::new("openssl").args(args).current_dir(dir).output().expect("the openssl command is needed for this test");
        assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    std::fs::write(dir.join("ext.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n").unwrap();
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=magpie-test-ca"]);
    run(&["req", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "leaf.csr", "-subj", "/CN=localhost"]);
    run(&["x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-set_serial", "1", "-days", "2", "-extfile", "ext.cnf", "-out", "cert.pem"]);
    (std::fs::read(dir.join("ca.pem")).unwrap(), dir.join("cert.pem"), dir.join("key.pem"))
}

#[tokio::test]
async fn tls_on_both_ports() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, ServerName};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    let (k, file) = keys(&[("acme", "read,write")]);
    let key = k[0].as_str();
    let e = env("tls", &file);
    let (ca, cert, private) = certs(&e.dir);
    let tls = magpie_server::tls::load(&cert, &private).unwrap();
    assert!(magpie_server::tls::load(&cert, &cert).err().unwrap().contains("no private key"));

    // HTTP
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = magpie_server::tls::TlsListener::new(tcp, tls.http).unwrap();
    let (stop_http, http_stopped) = tokio::sync::oneshot::channel::<()>();
    let app = e.app.clone();
    let http = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = http_stopped.await;
            })
            .await
    });
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(&ca).unwrap()).unwrap();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()));
    let https = |auth: String| {
        let connector = connector.clone();
        async move {
            let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let mut s = connector.connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap();
            let req = format!("POST /v1/count HTTP/1.1\r\nhost: localhost\r\ncontent-type: application/json\r\ncontent-length: 2\r\n{auth}connection: close\r\n\r\n{{}}");
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out
        }
    };
    let r = https(String::new()).await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let r = https(format!("authorization: Bearer {key}\r\n")).await;
    assert!(r.starts_with("HTTP/1.1 404") && r.contains("has no data"), "{r}"); // the key worked: acme has no store yet
    // a client that does not trust the CA gets no connection
    let untrusting = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(RootCertStore::empty()).with_no_client_auth()));
    assert!(untrusting.connect(ServerName::try_from("localhost").unwrap(), tokio::net::TcpStream::connect(addr).await.unwrap()).await.is_err());

    // gRPC
    let (gaddr, stop_grpc, grpc) = serve_grpc(&e.srv, Some(tls.grpc)).await;
    let tls_client = tonic::transport::ClientTlsConfig::new().ca_certificate(tonic::transport::Certificate::from_pem(&ca)).domain_name("localhost");
    let channel = tonic::transport::Channel::from_shared(format!("https://{gaddr}")).unwrap().tls_config(tls_client).unwrap().connect().await.unwrap();
    let mut client = TraceServiceClient::new(channel);
    assert_eq!(client.export(grpc_request(None, None, chat(0x44, 1, "x"))).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    client.export(grpc_request(Some(key), None, chat(0x44, 1, "secret parcel"))).await.unwrap();
    drop(client);
    stop_grpc.send(()).unwrap();
    grpc.await.unwrap().unwrap();
    assert!(e.tenants.close_all());
    let r = https(format!("authorization: Bearer {key}\r\n")).await;
    assert!(r.starts_with("HTTP/1.1 200") && r.ends_with("{\"count\":1}\n"), "{r}");
    stop_http.send(()).unwrap();
    http.await.unwrap().unwrap();
    e.finish();
}

/// A wrong method on a path of the API is `405`, with or without keys and with or without a key (user review F5).
/// With keys it was `500 "server bug: GET /v1/count has no right in auth.rs ROUTES"`: anyone who could reach the
/// port made 5xx answers (and a browser's preflight got a 500), and the text named a source file. A path that no
/// route has stays `404`; no handler runs for a wrong method.
#[tokio::test]
async fn a_wrong_method_is_405_with_keys_too() {
    let (k, file) = keys(&[("acme", "read,write")]);
    let e = env("method", &file);
    let dir = temp("method-nokeys");
    let open = Arc::new(Store::open(dir.join("store"), opts()).unwrap());
    let plain = Server::new(open.clone(), 1 << 20).http();
    let id = hexid(0x11, 16);
    for (method, path) in [
        ("GET", "/v1/count".to_string()),
        ("GET", "/v1/search".into()),
        ("PUT", "/v1/traces".into()),
        ("GET", "/v1/traces".into()),
        ("OPTIONS", "/v1/count".into()),
        ("DELETE", format!("/v1/traces/{id}")),
        ("POST", format!("/v1/traces/{id}")),
        ("PATCH", "/v1/mask".into()),
    ] {
        for (app, key, what) in [(&e.app, None, "keys, no key"), (&e.app, Some(k[0].as_str()), "keys, a key"), (&plain, None, "no keys")] {
            let req = Request::builder().method(method).uri(&path).header("content-type", "application/json");
            let (status, headers, body) = call(app, key, None, req, Body::from("{}")).await;
            let text = String::from_utf8_lossy(&body);
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{what}: {method} {path}: {text}");
            assert!(headers.get("allow").is_some(), "{what}: {method} {path}: no Allow header");
            assert!(!text.contains("auth.rs") && !text.contains("server bug"), "{what}: {text}");
            if (method, path.as_str()) == ("GET", "/v1/traces") {
                // The same help with keys as without (it tells nothing about a key): where to send a list query.
                assert!(text.contains("POST /v1/traces/find"), "{what}: GET /v1/traces: {text}");
                assert_eq!(headers["allow"], "POST", "{what}");
            }
        }
    }
    // No route at all: 404 in both.
    for (app, key) in [(&e.app, Some(k[0].as_str())), (&plain, None)] {
        assert_eq!(call(app, key, None, Request::get("/v1/nothing"), Body::empty()).await.0, StatusCode::NOT_FOUND);
    }
    drop(plain);
    Arc::try_unwrap(open).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    e.finish();
}

/// ANU-104: a key with an end date works before it and gets a 401 that says it expired after it, on every route
/// (queries, OTLP, gRPC is the same check). A line with no `expires` (an old key file) still works.
#[tokio::test]
async fn a_key_with_an_end_date_is_refused_after_it() {
    let (old, old_line) = new_key("acme", "read,write").unwrap();
    let (ended, ended_line) = new_key_until("acme", "read,write", Some("2020-01-01")).unwrap();
    let (later, later_line) = new_key_until("acme", "read,write", Some("2999-12-31T23:59:59Z")).unwrap();
    assert!(ended_line.contains(r#""expires": "2020-01-01T00:00:00Z""#), "{ended_line}");
    assert!(!old_line.contains("expires"), "{old_line}");
    let e = env("expires", &format!("{old_line}\n{ended_line}\n{later_line}\n"));
    assert_eq!(e.keys.expired(), 1);
    let app = &e.app;
    for key in [&old, &later] {
        assert_eq!(otlp(app, Some(key), None, vec![chat(1, 1, "parcel")]).await, StatusCode::OK);
        assert_eq!(post(app, Some(key), None, "/v1/count", json!({})).await.0, StatusCode::OK);
    }
    let (status, headers, body) = query(app, Some(&ended), &("POST", "/v1/count".into(), json!({}))).await;
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("this API key expired at 2020-01-01T00:00:00Z") && body.contains("magpie-server keygen"), "{body}");
    assert!(!body.contains(&ended), "the answer never holds the key");
    assert!(headers.get("www-authenticate").is_some());
    assert_eq!(otlp(app, Some(&ended), None, vec![chat(1, 2, "parcel")]).await, StatusCode::UNAUTHORIZED);
    // A bad end date refuses the file, as any bad line.
    let bad = temp("expires-bad");
    std::fs::write(bad.join("keys.jsonl"), format!("{}\n", old_line.replace(r#""sha256""#, r#""expires": "tomorrow", "sha256""#))).unwrap();
    assert!(Keys::open(bad.join("keys.jsonl"), false).is_err());
    std::fs::remove_dir_all(bad).unwrap();
    e.finish();
}

/// ANU-98, D391: `Basic base64(name:key)` is the key as `Bearer`, on the two OTLP trace routes only. A read key,
/// an ended key, an empty or unknown password are refused as `Bearer` would refuse them; any other route needs `Bearer`.
#[tokio::test]
async fn basic_is_the_key_on_the_trace_routes_only() {
    let (k, file) = keys(&[("acme", "write"), ("acme", "read")]);
    let (ended, ended_line) = new_key_until("acme", "write", Some("2020-01-01")).unwrap();
    let e = env("basic", &format!("{file}{ended_line}\n"));
    let app = &e.app;
    let basic = |user: &str, pass: &str| format!("Basic {}", b64(&format!("{user}:{pass}")));
    let send = |path: &'static str, auth: String| async move {
        let req = Request::post(path).header("content-type", "application/x-protobuf").header("authorization", auth);
        let resp = app.clone().oneshot(req.body(Body::from(request(vec![chat(3, 1, "basic parcel")]).encode_to_vec())).unwrap()).await.unwrap();
        resp.status()
    };
    for path in ["/v1/traces", "/api/public/otel/v1/traces"] {
        assert_eq!(send(path, basic("pk-lf-anything", &k[0])).await, StatusCode::OK, "{path}");
        assert_eq!(send(path, basic("", &k[0])).await, StatusCode::OK, "{path}: the name is not read");
        assert_eq!(send(path, basic("pk", &k[1])).await, StatusCode::FORBIDDEN, "{path}: a read key");
        assert_eq!(send(path, basic("pk", &ended)).await, StatusCode::UNAUTHORIZED, "{path}: an ended key");
        assert_eq!(send(path, basic("pk", "")).await, StatusCode::UNAUTHORIZED, "{path}: no password");
        assert_eq!(send(path, basic(&k[0], "sk-lf-x")).await, StatusCode::UNAUTHORIZED, "{path}: the key as the name");
        assert_eq!(send(path, "Basic !!!".into()).await, StatusCode::UNAUTHORIZED, "{path}: not base64");
    }
    // Queries, scores and logs read Bearer only.
    for (path, body) in [("/v1/count", "{}"), ("/v1/scores", r#"{"scores":[]}"#)] {
        let req = Request::post(path).header("content-type", "application/json").header("authorization", basic("pk", &k[1]));
        let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let req = Request::post("/v1/logs").header("content-type", "application/x-protobuf").header("authorization", basic("pk", &k[0]));
    assert_eq!(app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::UNAUTHORIZED, "/v1/logs");
    assert!(e.tenants.close_all()); // a close commits
    assert_eq!(count(app, &k[1], "basic parcel").await, 1, "the same span, stored once, in the key's tenant");
    e.finish();
}

/// Standard base64 with padding (the form of an HTTP Basic header).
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
