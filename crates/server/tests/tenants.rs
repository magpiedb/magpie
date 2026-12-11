//! One store per tenant (`Server::with_tenants`): a tenant never sees another tenant's data, a request must name a
//! valid tenant, and stores open on demand and close at the limit and when idle.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

const T0: u64 = 1_764_000_000_000_000_000;
const H: &str = "x-magpie-tenant";

struct Env {
    tenants: Arc<Tenants>,
    srv: Server,
    app: Router,
    dir: PathBuf,
}

fn env(name: &str, max_open: usize) -> Env {
    let dir = std::env::temp_dir().join(format!("magpie-server-tenants-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // No write log and no commit timer: a close commits, and the tests read after `close_all`.
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let tenants = Arc::new(Tenants::new(&dir, opts, max_open).unwrap());
    let srv = Server::with_tenants(tenants.clone(), 16 << 20);
    Env { app: srv.http(), srv, tenants, dir }
}

impl Env {
    fn finish(self) {
        let Env { tenants, srv, app, dir } = self;
        drop((srv, app));
        assert!(tenants.close_all());
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn call(&self, tenant: Option<&[u8]>, req: axum::http::request::Builder, body: Body) -> (StatusCode, Value) {
        let req = match tenant {
            Some(t) => req.header(H, t),
            None => req,
        };
        let resp = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn otlp(&self, tenant: Option<&str>, spans: Vec<Span>) -> StatusCode {
        let req = Request::post("/v1/traces").header("content-type", "application/x-protobuf");
        self.call(tenant.map(str::as_bytes), req, Body::from(request(spans).encode_to_vec())).await.0
    }

    async fn post(&self, tenant: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::post(path).header("content-type", "application/json");
        self.call(Some(tenant.as_bytes()), req, Body::from(body.to_string())).await
    }

    async fn get(&self, tenant: &str, path: &str) -> (StatusCode, Value) {
        self.call(Some(tenant.as_bytes()), Request::get(path), Body::empty()).await
    }

    async fn count(&self, tenant: &str, words: &str) -> u64 {
        let (status, r) = self.post(tenant, "/v1/count", json!({"filter": {"text": {"words": words}}})).await;
        assert_eq!(status, StatusCode::OK, "{tenant} {words}: {r}");
        r["count"].as_u64().unwrap()
    }
}

/// A model call with a prompt and a reply.
fn chat(trace: u8, id: u8, prompt: &str, reply: &str) -> Span {
    let kv = |k: &str, v: &str| KeyValue { key: k.into(), value: Some(AnyValue { value: Some(Av::StringValue(v.into())) }), ..Default::default() };
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        name: "chat gpt-4o".into(),
        kind: 3,
        start_time_unix_nano: T0 + id as u64 * 1_000_000,
        end_time_unix_nano: T0 + (id as u64 + 100) * 1_000_000,
        attributes: vec![kv("gen_ai.operation.name", "chat"), kv("gen_ai.request.model", "gpt-4o"), kv("gen_ai.prompt", prompt), kv("gen_ai.completion", reply)],
        ..Default::default()
    }
}

fn request(spans: Vec<Span>) -> ExportTraceServiceRequest {
    let service = KeyValue { key: "service.name".into(), value: Some(AnyValue { value: Some(Av::StringValue("bot".into())) }), ..Default::default() };
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource { attributes: vec![service], ..Default::default() }),
            scope_spans: vec![ScopeSpans { spans, ..Default::default() }],
            ..Default::default()
        }],
    }
}

fn hexid(b: u8, n: usize) -> String {
    format!("{b:02x}").repeat(n)
}

#[tokio::test]
async fn a_tenant_sees_only_its_own_data() {
    let e = env("own", 10);
    // The same trace and span ids in two tenants: each keeps its own span (one shared store keyed on the ids alone
    // would keep one of them; bench/tenants `shared`).
    assert_eq!(e.otlp(Some("acme"), vec![chat(0x11, 1, "refund for acme", "done"), chat(0x11, 2, "acme again", "ok")]).await, StatusCode::OK);
    assert_eq!(e.otlp(Some("globex"), vec![chat(0x11, 1, "invoice for globex", "sent"), chat(0x22, 1, "globex weather", "rain")]).await, StatusCode::OK);
    let (status, r) = e.post("acme", "/v1/scores", json!({"scores": [{"traceId": hexid(0x11, 16), "name": "helpful", "value": 1.0}]})).await;
    assert_eq!((status, &r["written"]), (StatusCode::OK, &json!(1)));
    assert!(e.tenants.close_all()); // commits both
    assert_eq!(e.tenants.open_count(), 0);

    assert_eq!((e.count("acme", "acme").await, e.count("acme", "globex").await, e.count("acme", "invoice").await), (2, 0, 0));
    assert_eq!((e.count("globex", "globex").await, e.count("globex", "acme").await, e.count("globex", "refund").await), (2, 0, 0));
    let (_, r) = e.post("acme", "/v1/count", json!({})).await;
    assert_eq!(r["count"], 2);
    let (_, r) = e.post("globex", "/v1/search", json!({"filter": {"text": {"words": "for"}}})).await;
    assert_eq!(r["spans"], json!([{"traceId": hexid(0x11, 16), "spanId": hexid(1, 8), "startedAt": 1_764_000_000_001i64, "startedAtIso": "2025-11-24T16:00:00.001Z"}]));

    let (status, r) = e.get("acme", &format!("/v1/traces/{}", hexid(0x11, 16))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((r["spans"].as_array().unwrap().len(), &r["spans"][0]["input"]), (2, &json!("refund for acme")));
    let (_, r) = e.get("globex", &format!("/v1/traces/{}", hexid(0x11, 16))).await;
    assert_eq!((r["spans"].as_array().unwrap().len(), &r["spans"][0]["input"]), (1, &json!("invoice for globex")));
    assert_eq!(e.get("acme", &format!("/v1/traces/{}", hexid(0x22, 16))).await.0, StatusCode::NOT_FOUND);

    let (_, r) = e.post("acme", "/v1/traces/find", json!({})).await;
    assert_eq!(r["count"], 1);
    let (_, r) = e.post("globex", "/v1/traces/find", json!({})).await;
    assert_eq!(r["count"], 2);
    let (_, r) = e.post("globex", "/v1/aggregate", json!({"metrics": ["totalTokens"]})).await;
    assert_eq!(r["rows"][0]["count"], 2);
    let (_, r) = e.get("acme", &format!("/v1/traces/{}/scores", hexid(0x11, 16))).await;
    assert_eq!(r["scores"].as_array().unwrap().len(), 1);
    let (_, r) = e.get("globex", &format!("/v1/traces/{}/scores", hexid(0x11, 16))).await;
    assert_eq!(r["scores"], json!([]));
    assert!(e.dir.join("acme").is_dir() && e.dir.join("globex").is_dir());
    e.finish();
}

#[tokio::test]
async fn requests_must_name_a_valid_tenant() {
    let e = env("names", 10);
    let count = |t: Option<&'static [u8]>| e.call(t, Request::post("/v1/count").header("content-type", "application/json"), Body::from("{}"));
    // no tenant
    assert_eq!(e.otlp(None, vec![chat(1, 1, "hi", "ho")]).await, StatusCode::BAD_REQUEST);
    let (status, r) = count(None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(r["error"].as_str().unwrap().contains(H), "{r}");
    // ids that are not a plain folder name, or that differ only in case
    let long = "a".repeat(65);
    for bad in ["", "Acme", "../acme", "a/b", "a.b", "a b", long.as_str()] {
        assert_eq!(e.otlp(Some(bad), vec![chat(1, 1, "hi", "ho")]).await, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert_eq!(count(Some(b"\xff")).await.0, StatusCode::BAD_REQUEST); // not UTF-8
    assert_eq!(std::fs::read_dir(&e.dir).unwrap().count(), 0, "no folder for a refused id");
    // a read of a tenant with no data: 404, and no folder is made
    let (status, r) = e.post("nobody", "/v1/count", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{r}");
    assert!(!e.dir.join("nobody").exists());
    e.finish();

    // a server with one store refuses the header: the caller would think its data is apart
    let dir = std::env::temp_dir().join(format!("magpie-server-tenants-one-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let app = Server::new(store.clone(), 1 << 20).http();
    let req = Request::post("/v1/count").header(H, "acme").header("content-type", "application/json").body(Body::from("{}")).unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let req = Request::post("/v1/count").header("content-type", "application/json").body(Body::from("{}")).unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn stores_close_at_the_limit_and_when_idle() {
    let e = env("limit", 2);
    for (i, t) in ["a", "b", "c"].into_iter().enumerate() {
        assert_eq!(e.otlp(Some(t), vec![chat(i as u8 + 1, 1, &format!("word{t}"), "x")]).await, StatusCode::OK);
        assert!(e.tenants.open_count() <= 2);
    }
    assert_eq!(e.tenants.open_count(), 2); // "a" was closed (committed) to open "c"
    assert_eq!(e.count("a", "worda").await, 1); // opens "a" again, closes "b"
    assert_eq!(e.tenants.open_count(), 2);
    assert_eq!(e.tenants.sweep(Duration::from_secs(3600)), 0); // used just now
    assert_eq!(e.tenants.sweep(Duration::ZERO), 2);
    assert_eq!(e.tenants.open_count(), 0);
    // everything written before the closes is there
    assert_eq!((e.count("b", "wordb").await, e.count("c", "wordc").await, e.count("c", "worda").await), (1, 1, 0));
    e.finish();
}

#[tokio::test]
async fn grpc_names_the_tenant_in_metadata() {
    let e = env("grpc", 10);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(tonic::transport::Server::builder().add_service(e.srv.grpc()).serve_with_incoming_shutdown(
        tonic::transport::server::TcpIncoming::from(listener),
        async {
            let _ = stopped.await;
        },
    ));
    let mut client = TraceServiceClient::connect(format!("http://{addr}")).await.unwrap();
    let mut req = tonic::Request::new(request(vec![chat(0x33, 1, "grpc parcel", "ok")]));
    req.metadata_mut().insert(H, "acme".parse().unwrap());
    client.export(req).await.unwrap();
    let err = client.export(request(vec![chat(0x33, 2, "no tenant", "x")])).await.unwrap_err();
    assert_eq!(err.code(), tonic::Code::InvalidArgument, "{err}");
    let mut req = tonic::Request::new(request(vec![chat(0x33, 3, "x", "y")]));
    req.metadata_mut().insert(H, "Acme".parse().unwrap());
    assert_eq!(client.export(req).await.unwrap_err().code(), tonic::Code::InvalidArgument);
    drop(client);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();

    assert!(e.tenants.close_all());
    assert_eq!(e.count("acme", "parcel").await, 1);
    assert_eq!(e.post("globex", "/v1/count", json!({})).await.0, StatusCode::NOT_FOUND);
    e.finish();
}

/// `--retention`: every tenant store gets the retention, also the store of a tenant with no requests (`open_all`,
/// which the server calls every hour). And the flag's time spans.
#[tokio::test]
async fn retention_reaches_tenants_with_no_requests() {
    let hours = |n: u64| Duration::from_secs(n * 3600);
    assert_eq!([magpie_server::duration("30d"), magpie_server::duration("12h"), magpie_server::duration("90m"), magpie_server::duration("45s")], [
        Ok(hours(720)),
        Ok(hours(12)),
        Ok(Duration::from_secs(5400)),
        Ok(Duration::from_secs(45)),
    ]);
    for bad in ["", "30", "d", "0d", "-1h", "1.5h", "30 d", "1w", "99999999999999999999d", "18446744073709551615d"] {
        assert!(magpie_server::duration(bad).is_err(), "{bad:?}");
    }

    let dir = std::env::temp_dir().join(format!("magpie-server-tenants-retention-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // Two tenants written some time ago by a server with no retention: a span from 3 hours ago and one from now.
    for id in ["acme", "zeta"] {
        let st = Store::open(dir.join(id), opts.clone()).unwrap();
        st.write([("old", now - 3 * 3_600_000 - 1), ("new", now)].map(|(t, at)| magpiedb::Span::new(t, "r", "agent_run", at))).unwrap();
        st.close().unwrap();
    }
    std::fs::create_dir(dir.join("Not A Tenant")).unwrap();
    let tenants = Arc::new(Tenants::new(&dir, Options { retention: Some(hours(2)), ..opts }, 1).unwrap());
    assert_eq!(tenants.open_count(), 0);
    let srv = Server::with_tenants(tenants.clone(), 16 << 20);
    let e = Env { app: srv.http(), srv, tenants, dir };
    // One store open at a time here: the first one closes when the second opens. If its drop was not done by then,
    // the next round does it: the server asks every hour, this test until the old spans are gone.
    let t = std::time::Instant::now();
    loop {
        assert_eq!(e.tenants.open_all(), 2);
        let mut left = Vec::new();
        for id in ["acme", "zeta"] {
            let (status, r) = e.post(id, "/v1/count", json!({})).await;
            assert_eq!(status, StatusCode::OK, "{id}: {r}");
            left.push(r["count"].as_u64().unwrap());
        }
        if left == [1, 1] {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "old spans are still there: {left:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    e.finish();
}

/// ANU-121. `--tenant-settings`: each tenant has its own retention over the server's value, also "forever", and
/// also when the server has none. The round of the server (`visit`) reaches the tenants with no requests, and
/// opens only the stores that have something to drop. `GET /v1/storage` of each tenant shows what is left, and no
/// answer holds a value of the file.
#[tokio::test]
async fn each_tenant_has_its_own_retention() {
    let hours = |n: u64| Duration::from_secs(n * 3600);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let ids = ["short", "plain", "forever"];
    // (the server's retention, the spans left in short, plain, forever, the stores the round opens)
    for (default, left, opened) in [(Some(hours(24)), [1, 2, 3], 2), (None, [1, 3, 3], 1)] {
        let dir = std::env::temp_dir().join(format!("magpie-server-tenants-own-retention-{}-{}", default.is_some(), std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
        // Written some time ago by a server with no retention: spans from 30 hours ago, 3 hours ago and now.
        for id in ids {
            let st = Store::open(dir.join("t").join(id), opts.clone()).unwrap();
            st.write([("h30", now - 30 * 3_600_000 - 1), ("h3", now - 3 * 3_600_000 - 1), ("new", now)].map(|(t, at)| magpiedb::Span::new(t, "r", "agent_run", at))).unwrap();
            st.close().unwrap();
        }
        let file = dir.join("settings.json");
        std::fs::write(&file, r#"{"tenants": {"short": {"retention": "2h"}, "forever": {"retention": "forever"}, "not-there-yet": {"retention": "1h"}}}"#).unwrap();
        let settings = Arc::new(magpie_server::tenant_settings::Settings::open(file).unwrap());
        let tenants = Arc::new(Tenants::new(dir.join("t"), Options { retention: default, ..opts }, 1).unwrap().with_settings(settings));
        let srv = Server::with_tenants(tenants.clone(), 16 << 20);
        let e = Env { app: srv.http(), srv, tenants, dir };
        // One store open at a time: as `retention_reaches_tenants_with_no_requests`, until the old spans are gone.
        let t = std::time::Instant::now();
        loop {
            assert_eq!(e.tenants.visit(), opened, "the round opens only the tenants with a retention");
            let mut seen = Vec::new();
            for id in ids {
                let (status, r) = e.get(id, "/v1/storage").await;
                assert_eq!(status, StatusCode::OK, "{id}: {r}");
                let text = r.to_string();
                assert!(!text.contains("2h") && !text.contains("forever") && !text.contains("retention"), "{id}: a value of the settings file is in an answer: {text}");
                let (status, c) = e.post(id, "/v1/count", json!({})).await;
                assert_eq!((status, c["count"].as_u64()), (StatusCode::OK, r["spans"].as_u64()), "{id}");
                seen.push(r["spans"].as_u64().unwrap());
            }
            if seen == left {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "the server keeps {default:?}: spans left {seen:?}, expected {left:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // The old span of each tenant that is left is the right one.
        for (id, want) in [("short", 0), ("plain", u64::from(default.is_none())), ("forever", 1)] {
            let (_, r) = e.get(id, "/v1/traces/h30").await;
            assert_eq!(r["spans"].as_array().map_or(0, |a| a.len()) as u64, want, "{id}: {r}");
        }
        assert!(!e.dir.join("t").join("not-there-yet").exists(), "a tenant of the file with no data gets no folder");
        e.finish();
    }
}

/// ANU-88. A `503` says when to send again (`Retry-After: 1`), as a `429` does: the limit of open stores, the limit
/// of threads, a store that does not open now. Here: the folder of the tenant is a file, so its store does not open.
#[tokio::test]
async fn a_503_of_a_tenant_store_has_retry_after() {
    let e = env("retry-after", 2);
    std::fs::write(e.dir.join("acme"), b"not a store").unwrap();
    let otlp = Request::post("/v1/traces").header("content-type", "application/x-protobuf").header(H, "acme").body(Body::from(request(vec![]).encode_to_vec())).unwrap();
    let query = Request::post("/v1/count").header("content-type", "application/json").header(H, "acme").body(Body::from("{}")).unwrap();
    for req in [otlp, query] {
        let resp = e.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(resp.headers().get("retry-after").map(|v| v.to_str().unwrap()), Some("1"));
    }
    e.finish();
}

/// A child process of this process, made by `fork`, that only waits: it has a copy of every file this process has
/// open, also of the lock files of the open stores, as any child has from its start to its `exec` (a `Command` that
/// another thread starts; here the wait makes that moment long). Ended by the drop (also of a failed assert), and
/// by itself after `secs`.
#[cfg(unix)]
struct Child(libc::pid_t);

#[cfg(unix)]
impl Child {
    fn start(secs: u32) -> Child {
        // SAFETY: the child calls only `sleep` and `_exit`, which are safe in the child of a process with threads.
        match unsafe { libc::fork() } {
            0 => unsafe {
                libc::sleep(secs);
                libc::_exit(0)
            },
            -1 => panic!("fork: {}", std::io::Error::last_os_error()),
            pid => Child(pid),
        }
    }
}

#[cfg(unix)]
impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: the pid of this test's own child, waited for once.
        unsafe {
            libc::kill(self.0, libc::SIGKILL);
            libc::waitpid(self.0, std::ptr::null_mut(), 0);
        }
    }
}

/// CI of aa0bf27a, `tests/auth.rs`: right after `close_all`, the next request of the tenant got `503` "another
/// writer has this store open", while another test of the same file ran `openssl`. The child had copies of the lock
/// files of the store, and a lock of the system stays while any copy of its file is open. A closed store must free
/// its locks anyway: here the child holds its copies for the whole test.
#[cfg(unix)]
#[tokio::test]
async fn a_closed_tenant_store_opens_again_while_a_child_process_has_copies_of_its_files() {
    let e = env("child", 4);
    assert_eq!(e.otlp(Some("acme"), vec![chat(1, 1, "refund please", "done")]).await, StatusCode::OK);
    let child = Child::start(20);
    assert!(e.tenants.close_all());
    assert_eq!(e.count("acme", "refund").await, 1, "the store opened again");
    drop(child);
    e.finish();
}
