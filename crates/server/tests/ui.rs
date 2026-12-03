//! The web viewer (ANU-83, D230): `/` and `/ui/*` are served with a strict Content-Security-Policy and `nosniff`,
//! they are public while the API they call keeps its keys, `--no-ui` removes them, and `/v1/storage` gives the size
//! of the store (D231). The pages themselves: `crates/server/ui/test/view.test.mjs` (Node).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::{ui, Server};
use serde_json::Value;
use tower::ServiceExt;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store(dir: &Path) -> Arc<Store> {
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let span = |id: &str| -> Span { serde_json::from_value(serde_json::json!({"traceId": "t1", "spanId": id, "kind": "agent_run", "startedAt": 1764000000000i64, "input": "<script>alert(1)</script>"})).unwrap() };
    store.write([span("s1"), span("s2")]).unwrap();
    store.commit().unwrap();
    Arc::new(store)
}

async fn get(app: &Router, method: &str, path: &str, key: Option<&str>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let resp = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    (status, headers, axum::body::to_bytes(resp.into_body(), 1 << 24).await.unwrap().to_vec())
}

#[tokio::test]
async fn every_file_has_its_type_and_the_security_headers() {
    let dir = temp("files");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).with_ui().http();
    assert!(ui::CSP.contains("default-src 'self'") && ui::CSP.contains("frame-ancestors 'none'") && ui::CSP.contains("object-src 'none'"));
    assert!(!ui::CSP.contains("unsafe"), "no unsafe-inline, no unsafe-eval");
    for &(path, mime, body) in ui::FILES {
        for method in ["GET", "HEAD"] {
            let (status, h, got) = get(&app, method, path, None).await;
            assert_eq!(status, StatusCode::OK, "{method} {path}");
            let header = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_owned());
            assert_eq!(header("content-type").as_deref(), Some(mime), "{path}");
            assert_eq!(header("content-security-policy").as_deref(), Some(ui::CSP), "{path}");
            assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"), "{path}");
            assert_eq!(header("x-frame-options").as_deref(), Some("DENY"), "{path}");
            assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"), "{path}");
            assert_eq!(header("cache-control").as_deref(), Some("no-cache"), "{path}");
            assert_eq!(got, if method == "GET" { body.as_bytes() } else { b"" }, "{method} {path}");
        }
    }
    // The page loads only files that the server has, all from its own origin.
    let page = ui::FILES[0].2;
    for part in page.split(['"', '\'']).filter(|p| p.starts_with('/') || p.contains("://")) {
        assert!(ui::FILES.iter().any(|f| f.0 == part), "index.html names {part}, which is not served");
    }
    for (path, status) in [("/ui/nope.js", StatusCode::NOT_FOUND), ("/ui/", StatusCode::NOT_FOUND), ("/index.html", StatusCode::NOT_FOUND)] {
        assert_eq!(get(&app, "GET", path, None).await.0, status, "{path}");
    }
    // /v1/storage: the size of the store, for the viewer's store panel.
    let (status, _, body) = get(&app, "GET", "/v1/storage", None).await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((v["mode"].as_str(), v["spans"].as_u64(), v["traces"].as_u64()), (Some("local"), Some(2), Some(1)), "{v}");
    assert_eq!(v["diskBytes"].as_u64(), Some(store.disk_bytes().unwrap()));
    assert!(v["diskBytes"].as_u64().unwrap() > 0);
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The headers are on every answer of the viewer's paths, also the errors the router makes: a method the file does
/// not take (405), a path it does not have (404).
#[tokio::test]
async fn every_ui_answer_has_the_security_headers() {
    let dir = temp("errors");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).with_ui().http();
    let mut cases = vec![("GET", "/ui/missing.js", StatusCode::NOT_FOUND), ("HEAD", "/ui/missing.js", StatusCode::NOT_FOUND),
        ("GET", "/ui", StatusCode::NOT_FOUND), ("GET", "/ui/", StatusCode::NOT_FOUND), ("GET", "/ui/test/view.test.mjs", StatusCode::NOT_FOUND),
        ("GET", "/index.html", StatusCode::NOT_FOUND), ("GET", "/favicon.ico", StatusCode::NOT_FOUND)];
    for &(path, _, _) in ui::FILES {
        for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            cases.push((method, path, StatusCode::METHOD_NOT_ALLOWED));
        }
    }
    for (method, path, status) in cases {
        let (got, h, body) = get(&app, method, path, None).await;
        assert_eq!(got, status, "{method} {path}");
        let header = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(header("content-security-policy").as_deref(), Some(ui::CSP), "{method} {path}");
        assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"), "{method} {path}");
        assert_eq!(header("x-frame-options").as_deref(), Some("DENY"), "{method} {path}");
        assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"), "{method} {path}");
        assert!(body.is_empty(), "{method} {path}: an error has no body");
    }
    // The API is as before.
    assert_eq!(get(&app, "GET", "/v1/storage", None).await.0, StatusCode::OK);
    assert_eq!(get(&app, "GET", "/healthz", None).await.0, StatusCode::OK);
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn without_the_viewer_there_is_no_page() {
    let dir = temp("off");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).http();
    for &(path, _, _) in ui::FILES {
        assert_eq!(get(&app, "GET", path, None).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(get(&app, "GET", "/healthz", None).await.0, StatusCode::OK);
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// With `--auth keys`: the files are public (they hold no data), every route of the API still needs a key.
#[tokio::test]
async fn the_files_are_public_and_the_api_still_needs_a_key() {
    let dir = temp("keys");
    let store = store(&dir);
    let (key, line) = new_key("default", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).with_ui().http();
    for &(path, _, _) in ui::FILES {
        assert_eq!(get(&app, "GET", path, None).await.0, StatusCode::OK, "{path}");
    }
    for (method, path) in [("GET", "/v1/storage"), ("POST", "/v1/traces/find"), ("GET", "/v1/traces/t1/spans"), ("GET", "/v1/traces/t1/spans/s1")] {
        let (status, h, _) = get(&app, method, path, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(h.get("www-authenticate").unwrap(), "Bearer");
        assert_eq!(get(&app, method, path, Some("mgp_wrong")).await.0, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(get(&app, method, path, Some(&key)).await.0, StatusCode::OK, "{method} {path}");
    }
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// With tenants, `/v1/storage` is about the request's tenant's store, as every other query (D231).
#[tokio::test]
async fn storage_of_a_tenant() {
    let dir = temp("tenants");
    let opts = Options { durability: Durability::None, commit_interval: Some(Duration::from_millis(20)), ..Options::default() };
    let tenants = Arc::new(magpie_server::tenants::Tenants::new(dir.join("tenants"), opts, 4).unwrap());
    let app = Server::with_tenants(tenants.clone(), 1 << 20).with_ui().http();
    let call = |method: &str, path: &str, tenant: Option<&str>, body: &str| {
        let mut req = Request::builder().method(method).uri(path).header("content-type", "application/json");
        if let Some(t) = tenant {
            req = req.header("x-magpie-tenant", t);
        }
        let (app, req) = (app.clone(), req.body(Body::from(body.to_owned())).unwrap());
        async move {
            let resp = app.oneshot(req).await.unwrap();
            let status = resp.status();
            (status, serde_json::from_slice::<Value>(&axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap()).unwrap_or(Value::Null))
        }
    };
    assert_eq!(call("GET", "/v1/storage", None, "").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call("GET", "/v1/storage", Some("acme"), "").await.0, StatusCode::NOT_FOUND, "a tenant with no store");
    assert!(!dir.join("tenants/acme").exists(), "a query makes no folder");
    let otlp = r#"{"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174",
        "name": "invoke_agent", "startTimeUnixNano": "1764000000000000000", "endTimeUnixNano": "1764000001000000000"}]}]}]}"#;
    assert_eq!(call("POST", "/v1/traces", Some("acme"), otlp).await.0, StatusCode::OK);
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let (status, v) = call("GET", "/v1/storage", Some("acme"), "").await;
        assert_eq!(status, StatusCode::OK, "{v}");
        if v["spans"] == 1 {
            assert_eq!((v["traces"].as_u64(), v["mode"].as_str()), (Some(1), Some("local")), "{v}");
            assert!(v["diskBytes"].as_u64().unwrap() > 0, "{v}");
            break;
        }
        assert!(Instant::now() < end, "the span was not committed: {v}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(call("GET", "/v1/storage", Some("other"), "").await.0, StatusCode::NOT_FOUND, "another tenant sees nothing");
    drop(app);
    assert!(tokio::task::spawn_blocking(move || tenants.close_all()).await.unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the real binary: on by default, off with --no-ui ----

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").expect("a free port").local_addr().expect("address").port()
}

/// One HTTP/1.1 GET on a new connection: the status, the head and the body.
fn http_get(port: u16, path: &str) -> std::io::Result<(u16, String, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    write!(s, "GET {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n\r\n")?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let code = raw.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    Ok((code, head.to_ascii_lowercase(), body.to_owned()))
}

struct Srv(Child, u16);

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = Command::new("kill").args(["-INT", &self.0.id().to_string()]).status();
        let _ = self.0.wait();
    }
}

fn start(dir: &Path, extra: &[&str]) -> (Srv, String) {
    let (port, grpc) = (free_port(), free_port());
    let mut child = Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["--dir", dir.to_str().unwrap(), "--durability", "none"])
        .args(["--http-addr", &format!("127.0.0.1:{port}"), "--grpc-addr", &format!("127.0.0.1:{grpc}")])
        .args(extra)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while !http_get(port, "/healthz").is_ok_and(|r| r.0 == 200) {
        assert!(child.try_wait().unwrap().is_none(), "the server ended");
        assert!(Instant::now() < end, "the server did not start in 60 s");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The first line on stderr is the start line: it names the viewer.
    let mut first = Vec::new();
    let mut err = child.stderr.take().unwrap();
    let mut b = [0u8; 1];
    while err.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
        first.push(b[0]);
    }
    std::thread::spawn(move || std::io::copy(&mut err, &mut std::io::sink()));
    (Srv(child, port), String::from_utf8_lossy(&first).into_owned())
}

#[test]
fn the_binary_serves_the_viewer_unless_no_ui() {
    let dir = temp("bin");
    let (on, line) = start(&dir.join("store"), &[]);
    assert!(line.contains(&format!("Viewer: http://127.0.0.1:{}/", on.1)), "{line}");
    let (code, head, body) = http_get(on.1, "/").unwrap();
    assert_eq!(code, 200);
    assert!(head.contains("content-security-policy: default-src 'self'") && head.contains("x-content-type-options: nosniff"), "{head}");
    assert!(body.contains("/ui/app.mjs"));
    assert_eq!(http_get(on.1, "/ui/view.mjs").unwrap().0, 200);
    drop(on);

    let (off, line) = start(&dir.join("store"), &["--no-ui"]);
    assert!(line.contains("No viewer (--no-ui)"), "{line}");
    for path in ["/", "/ui/app.mjs", "/ui/view.mjs", "/ui/app.css"] {
        assert_eq!(http_get(off.1, path).unwrap().0, 404, "{path}");
    }
    assert_eq!(http_get(off.1, "/v1/storage").unwrap().0, 200, "the API is still there");
    drop(off);
    std::fs::remove_dir_all(dir).unwrap();
}
