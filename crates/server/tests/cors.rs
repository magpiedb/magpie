//! Opt-in CORS (`--cors-origin`, D420 to D423): a browser app on an allowed origin may call the API; every
//! other origin, and a server with no flag, answers as before (no CORS header; the cross-site rule of D260).

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::cors::Cors;
use magpie_server::Server;
use tower::ServiceExt;

const APP: &str = "https://dash.example.com";
const EVIL: &str = "https://evil.example";

struct Setup {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    read: String,
    write: String,
}

/// A store with one trace, and a key file with a read key and a write key.
fn setup() -> (Setup, Arc<Keys>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let mut span = Span::new("t1", "s1", "agent_run", 1000);
    span.input = "please refund my order".into();
    store.write(vec![span]).unwrap();
    store.commit().unwrap();
    let (read, rl) = new_key("default", "read").unwrap();
    let (write, wl) = new_key("default", "read,write").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{rl}\n{wl}\n")).unwrap();
    let keys = Arc::new(Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    (Setup { _dir: dir, store, read: format!("Bearer {read}"), write: format!("Bearer {write}") }, keys)
}

async fn send(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::builder().method(method).uri(path).header("host", "127.0.0.1:4318");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let (status, h) = (resp.status(), resp.headers().clone());
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, h, String::from_utf8_lossy(&body).into_owned())
}

/// What a browser sends before a POST with a key and JSON, from a page of `origin`.
fn preflight(origin: &str) -> Vec<(&str, &str)> {
    vec![("origin", origin), ("access-control-request-method", "POST"), ("access-control-request-headers", "authorization,content-type"), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "cors")]
}

/// The headers of the request itself, from a page of `origin`.
fn from<'a>(origin: &'a str, key: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![("origin", origin), ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "cors"), ("authorization", key), ("content-type", "application/json")]
}

fn vary(h: &HeaderMap) -> Vec<String> {
    h.get_all("vary").iter().flat_map(|v| v.to_str().unwrap().split(',').map(|s| s.trim().to_ascii_lowercase()).collect::<Vec<_>>()).collect()
}

fn cors_headers(h: &HeaderMap) -> Vec<String> {
    h.keys().map(|k| k.as_str().to_string()).filter(|k| k.starts_with("access-control-")).collect()
}

#[tokio::test]
async fn an_allowed_origin_gets_its_preflight_and_its_answer() {
    let (s, keys) = setup();
    let app = Server::new(s.store.clone(), 1 << 20).with_keys(keys).with_cors(Cors::new(&[APP.into()], true).unwrap()).http();
    // The preflight: before the key check (no key in it), 204 with what the browser asked about. No credentials.
    let (status, h, body) = send(&app, "OPTIONS", "/v1/traces/find", &preflight(APP), "").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(h["access-control-allow-origin"], APP);
    assert_eq!(h["access-control-allow-methods"], "GET, HEAD, POST");
    let allowed = h["access-control-allow-headers"].to_str().unwrap();
    // `mcp-protocol-version`: a browser MCP client sends it after `initialize` (the MCP route is on the list).
    for name in ["authorization", "content-type", "x-magpie-tenant", "mcp-protocol-version"] {
        assert!(allowed.contains(name), "{allowed}");
    }
    assert_eq!(h["access-control-max-age"], "600");
    assert!(h.get("access-control-allow-credentials").is_none(), "never credentials (D421)");
    assert!(h.get("access-control-allow-private-network").is_none(), "only when the browser asks");
    for v in ["origin", "access-control-request-method", "access-control-request-headers"] {
        assert!(vary(&h).contains(&v.to_string()), "{:?}", vary(&h));
    }
    // A preflight of the paused Private Network Access asks for one more header.
    let mut pna = preflight(APP);
    pna.push(("access-control-request-private-network", "true"));
    let (status, h, _) = send(&app, "OPTIONS", "/v1/traces/find", &pna, "").await;
    assert_eq!((status, h["access-control-allow-private-network"].to_str().unwrap()), (StatusCode::NO_CONTENT, "true"));

    // The request itself: read with a read key, from the page.
    let (status, h, body) = send(&app, "POST", "/v1/traces/find", &from(APP, &s.read), r#"{"q": "refund"}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"traceId\":\"t1\""), "{body}");
    assert_eq!(h["access-control-allow-origin"], APP);
    assert!(h["access-control-expose-headers"].to_str().unwrap().contains("retry-after"));
    assert!(h.get("access-control-allow-credentials").is_none());
    assert_eq!(vary(&h), ["origin"]);
    // A GET too, and an error: the page can read why (401 with no key, 403 for a read key that writes).
    let (status, h, _) = send(&app, "GET", "/v1/traces/t1", &from(APP, &s.read), "").await;
    assert_eq!((status, h["access-control-allow-origin"].to_str().unwrap()), (StatusCode::OK, APP));
    let (status, h, body) = send(&app, "POST", "/v1/traces/find", &[("origin", APP), ("sec-fetch-site", "cross-site"), ("content-type", "application/json")], "{}").await;
    assert_eq!((status, h["access-control-allow-origin"].to_str().unwrap()), (StatusCode::UNAUTHORIZED, APP), "{body}");
    assert!(h["access-control-expose-headers"].to_str().unwrap().contains("www-authenticate"));
    let (status, h, body) = send(&app, "POST", "/v1/scores", &from(APP, &s.read), r#"{"scores": [{"traceId": "t1", "name": "q", "value": 1}]}"#).await;
    assert_eq!((status, h["access-control-allow-origin"].to_str().unwrap()), (StatusCode::FORBIDDEN, APP), "{body}");
    assert!(body.contains("may not write"), "the key's check, not the cross-site rule: {body}");
}

/// With keys, a write from an allowed origin is decided by the key: it passes the cross-site rule (D260).
#[tokio::test]
async fn a_write_from_an_allowed_origin_is_decided_by_the_key() {
    let (s, keys) = setup();
    let app = Server::new(s.store.clone(), 1 << 20).with_keys(keys).with_cors(Cors::new(&[APP.into()], true).unwrap()).http();
    let (status, _, body) = send(&app, "POST", "/v1/scores", &from(APP, &s.write), r#"{"scores": [{"traceId": "t1", "name": "q", "value": 1}]}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Another origin keeps the refusal, with the same key.
    let (status, h, body) = send(&app, "POST", "/v1/scores", &from(EVIL, &s.write), r#"{"scores": [{"traceId": "t1", "name": "q", "value": 2}]}"#).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("CROSS_SITE"), "{body}");
    assert!(cors_headers(&h).is_empty(), "{:?}", cors_headers(&h));
}

#[tokio::test]
async fn an_unknown_origin_is_answered_as_before() {
    let (s, keys) = setup();
    let app = Server::new(s.store.clone(), 1 << 20).with_keys(keys).with_cors(Cors::new(&[APP.into()], true).unwrap()).http();
    for origin in [EVIL, "https://dash.example.com.evil.example", "http://dash.example.com", "https://dash.example.com:8443", "null"] {
        let (status, h, _) = send(&app, "OPTIONS", "/v1/traces/find", &preflight(origin), "").await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{origin}: the preflight fails, as with no flag");
        assert!(cors_headers(&h).is_empty(), "{origin}: {:?}", cors_headers(&h));
        assert!(vary(&h).contains(&"origin".to_string()), "{origin}");
        // A read sent anyway (a form, a no-cors fetch): the browser keeps the answer from the page (no CORS header).
        let (status, h, _) = send(&app, "POST", "/v1/traces/find", &from(origin, &s.read), "{}").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{origin}: the cross-site rule");
        assert!(cors_headers(&h).is_empty(), "{origin}");
    }
    // A request with no Origin (curl, an SDK): as before, with `Vary: Origin`.
    let (status, h, _) = send(&app, "POST", "/v1/traces/find", &[("authorization", &s.read), ("content-type", "application/json")], "{}").await;
    assert_eq!(status, StatusCode::OK);
    assert!(cors_headers(&h).is_empty());
    assert_eq!(vary(&h), ["origin"]);
}

/// No flag: not one CORS header and no `Vary`, as before; an allowed origin of another server means nothing here.
#[tokio::test]
async fn no_flag_no_cors_header() {
    let (s, keys) = setup();
    let app = Server::new(s.store.clone(), 1 << 20).with_keys(keys).with_ui().with_mcp().http();
    for (method, path, headers) in [
        ("OPTIONS", "/v1/traces/find", preflight(APP)),
        ("POST", "/v1/traces/find", from(APP, &s.read)),
        ("GET", "/v1/traces/t1", from(APP, &s.read)),
        ("GET", "/healthz", vec![("origin", APP)]),
        ("GET", "/", vec![("origin", APP)]),
        ("POST", "/v1/traces/find", vec![("authorization", s.read.as_str()), ("content-type", "application/json")]),
    ] {
        let (status, h, _) = send(&app, method, path, &headers, "{}").await;
        assert!(cors_headers(&h).is_empty(), "{method} {path}: {:?}", cors_headers(&h));
        assert!(!vary(&h).contains(&"origin".to_string()), "{method} {path}");
        if method == "OPTIONS" {
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        }
    }
    let (status, _, body) = send(&app, "POST", "/v1/traces/find", &from(APP, &s.read), "{}").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the cross-site rule, as before: {body}");
}

/// With no keys (`--cors-allow-no-keys`) an allowed origin may only read: a route with the write right keeps the
/// cross-site refusal (D422).
#[tokio::test]
async fn with_no_keys_an_allowed_origin_may_only_read() {
    let (s, _) = setup();
    // Also when the caller of the library says "keys" to `Cors::new` (the binary passes the truth): the server's own
    // keys count.
    for told_keys in [false, true] {
        only_reads(&s, Server::new(s.store.clone(), 1 << 20).with_cors(Cors::new(&[APP.into()], told_keys).unwrap()).http()).await;
    }
}

async fn only_reads(s: &Setup, app: axum::Router) {
    let page = [("origin", APP), ("sec-fetch-site", "cross-site"), ("content-type", "application/json")];
    let (status, h, body) = send(&app, "POST", "/v1/traces/find", &page, "{}").await;
    assert_eq!((status, h["access-control-allow-origin"].to_str().unwrap()), (StatusCode::OK, APP), "{body}");
    for (path, body) in [
        ("/v1/scores", r#"{"scores": [{"traceId": "t1", "name": "q", "value": 1}]}"#),
        ("/v1/traces/delete", r#"{"traceIds": ["t1"]}"#),
        ("/v1/purge", ""),
        ("/v1/traces", "{}"),
        ("/v1/logs", "{}"),
        ("/v1/metrics", "{}"),
        ("/api/public/otel/v1/traces", "{}"),
    ] {
        // The preflight is answered (so the page can read the refusal), the write is refused before any handler.
        let (status, _, _) = send(&app, "OPTIONS", path, &preflight(APP), "").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{path}");
        let (status, h, answer) = send(&app, "POST", path, &page, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {answer}");
        assert!(answer.contains("CROSS_SITE"), "{path}: {answer}");
        assert_eq!(h["access-control-allow-origin"], APP, "{path}");
    }
    // Nothing was written or deleted.
    let (status, _, body) = send(&app, "GET", "/v1/traces/t1/scores", &page, "").await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "{\"scores\":[]}\n"));
    assert_eq!(s.store.trace_count(), 1);
}

// ---- the binary: the flag, its start rules, a real preflight over TCP ----

/// The binary with `args` (a store in `dir`): its exit code and stderr when it does not start.
fn refused(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn the_flag_refuses_what_is_not_safe() {
    let dir = tempfile::tempdir().unwrap();
    let e = refused(dir.path(), &["--cors-origin", APP]);
    assert!(e.contains("--cors-origin needs --auth keys") && e.contains("--cors-allow-no-keys"), "{e}");
    for bad in ["*", "https://*.example.com", "null", "https://dash.example.com/app", "dash.example.com"] {
        let e = refused(dir.path(), &["--cors-origin", bad, "--cors-allow-no-keys"]);
        assert!(e.contains("Give an exact origin"), "{bad}: {e}");
    }
    let e = refused(dir.path(), &["--cors-allow-no-keys"]);
    assert!(e.contains("--cors-allow-no-keys is for --cors-origin"), "{e}");
    let (_, line) = new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{line}\n")).unwrap();
    let keys = dir.path().join("keys.jsonl");
    let e = refused(dir.path(), &["--cors-origin", APP, "--cors-allow-no-keys", "--auth", "keys", "--keys-file", keys.to_str().unwrap()]);
    assert!(e.contains("is for a server with no keys"), "{e}");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["--tenants-dir", dir.path().join("tenants").to_str().unwrap(), "--auth", "trusted-header", "--cors-origin", APP])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("does not work with --auth trusted-header"));
}

/// One HTTP/1.1 request on a new connection: the status and the whole answer (headers in lower case).
fn http1(port: u16, method: &str, path: &str, headers: &[&str], body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    for h in headers {
        req += h;
        req += "\r\n";
    }
    write!(s, "{req}\r\n{body}").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    (out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), out.to_ascii_lowercase())
}

#[test]
fn the_binary_answers_a_real_preflight() {
    let dir = tempfile::tempdir().unwrap();
    let (key, line) = new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), format!("{line}\n")).unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none", "--auth", "keys", "--keys-file", dir.path().join("keys.jsonl").to_str().unwrap()]);
    cmd.args(["--cors-origin", "https://Dash.Example.com/", "--cors-origin", "http://localhost:5173"]);
    let mut started = common::start(cmd);
    let pre = ["origin: http://localhost:5173", "access-control-request-method: POST", "access-control-request-headers: authorization, content-type"];
    let (status, answer) = http1(started.http, "OPTIONS", "/v1/traces/find", &pre, "");
    assert_eq!(status, 204, "{answer}");
    assert!(answer.contains("access-control-allow-origin: http://localhost:5173\r\n"), "{answer}");
    let (status, answer) = http1(started.http, "OPTIONS", "/v1/traces/find", &["origin: https://dash.example.com", "access-control-request-method: POST"], "");
    assert_eq!(status, 204, "the flag's origin is written as a browser writes it: {answer}");
    let auth = format!("authorization: Bearer {key}");
    let (status, answer) = http1(started.http, "POST", "/v1/traces/find", &["origin: http://localhost:5173", "sec-fetch-site: same-site", &auth, "content-type: application/json"], "{}");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("access-control-allow-origin: http://localhost:5173\r\n") && answer.contains("vary: origin"), "{answer}");
    let (status, answer) = http1(started.http, "OPTIONS", "/v1/traces/find", &["origin: https://evil.example", "access-control-request-method: POST"], "");
    assert_eq!(status, 405, "{answer}");
    assert!(!answer.contains("access-control-"), "{answer}");
    let _ = std::process::Command::new("kill").args(["-INT", &started.child.id().to_string()]).status();
    let _ = started.child.wait();
    let err = started.err.join().unwrap();
    assert!(err.contains("CORS: pages of https://dash.example.com, http://localhost:5173 may call the HTTP API, with the key their code sends"), "{err}");
}
