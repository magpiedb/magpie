//! The web viewer (D-ui-1 to D-ui-6; before: D230): `/` and `/ui/*` are served with a strict Content-Security-Policy
//! and `nosniff`, they are public while the API they call keeps its keys, `--no-ui` removes them, `/v1/storage`
//! gives the size of the store (D231), and the built files in the binary are the build of `web/viewer/` (the
//! stamp). The pages themselves: `web/viewer/src/**/*.test.ts(x)` (Vitest) and `crates/server/e2e/viewer.mjs`.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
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
    for &ui::File { path, mime, body, .. } in ui::FILES {
        for method in ["GET", "HEAD"] {
            let (status, h, got) = get(&app, method, path, None).await;
            assert_eq!(status, StatusCode::OK, "{method} {path}");
            let header = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_owned());
            assert_eq!(header("content-type").as_deref(), Some(mime), "{path}");
            assert_eq!(header("content-security-policy").as_deref(), Some(ui::CSP), "{path}");
            assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"), "{path}");
            assert_eq!(header("x-frame-options").as_deref(), Some("DENY"), "{path}");
            assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"), "{path}");
            assert_eq!(header("cache-control").as_deref(), Some(ui::cache_control(path)), "{path}");
            assert_eq!(got, if method == "GET" { body } else { b"" }, "{method} {path}");
        }
    }
    // A hashed file may be kept by the browser; the page and the unhashed files are checked every time.
    assert_eq!(ui::cache_control("/"), "no-cache");
    assert_eq!(ui::cache_control("/ui/icon.svg"), "no-cache");
    assert!(ui::FILES.iter().filter(|f| f.path.starts_with(ui::HASHED)).all(|f| ui::cache_control(f.path).contains("immutable")));
    assert!(ui::FILES.iter().any(|f| f.path.starts_with(ui::HASHED) && f.path.ends_with(".js")), "the script is a hashed file");
    // The page loads only files that the server has, all from its own origin, and has no inline script or style.
    let page = std::str::from_utf8(ui::FILES.iter().find(|f| f.path == "/").unwrap().body).unwrap();
    for part in page.split(['"', '\'']).filter(|p| p.starts_with('/') || p.contains("://")) {
        assert!(ui::FILES.iter().any(|f| f.path == part), "index.html names {part}, which is not served");
    }
    let lower = page.to_ascii_lowercase();
    assert_eq!(lower.matches("<script").count(), lower.matches("<script type=\"module\" crossorigin src=\"/ui/a/").count(), "only scripts of the server, no inline one: {page}");
    for bad in [" style=", "<style", " on", "javascript:", "data:"] {
        assert!(!lower.contains(bad), "index.html has {bad:?}");
    }
    // Every file of the build is served, and only files of the build.
    let mut built = Vec::new();
    files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("viewer"), &mut built);
    let copies = |ext: &str| built.iter().filter(|p| p.extension().is_some_and(|e| e == ext)).count();
    assert_eq!(built.len() - copies("br") - copies("gz"), ui::FILES.len());
    assert_eq!(copies("br"), ui::FILES.iter().filter(|f| f.br.is_some()).count());
    assert_eq!(copies("gz"), ui::FILES.iter().filter(|f| f.gzip.is_some()).count());
    for (path, status) in [("/ui/nope.js", StatusCode::NOT_FOUND), ("/ui/", StatusCode::NOT_FOUND), ("/ui/a/", StatusCode::NOT_FOUND), ("/index.html", StatusCode::NOT_FOUND), ("/trace/t1", StatusCode::NOT_FOUND)] {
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
        ("GET", "/ui", StatusCode::NOT_FOUND), ("GET", "/ui/", StatusCode::NOT_FOUND), ("GET", "/ui/a/missing.js", StatusCode::NOT_FOUND),
        ("GET", "/src/main.tsx", StatusCode::NOT_FOUND), ("GET", "/index.html", StatusCode::NOT_FOUND), ("GET", "/favicon.ico", StatusCode::NOT_FOUND)];
    for &ui::File { path, .. } in ui::FILES {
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
        assert_eq!(header("cache-control").as_deref(), Some("no-cache"), "{method} {path}: an error is not kept");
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
    for &ui::File { path, .. } in ui::FILES {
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
    for &ui::File { path, .. } in ui::FILES {
        assert_eq!(get(&app, "GET", path, None).await.0, StatusCode::OK, "{path}");
    }
    for (method, path) in [("GET", "/v1/storage"), ("POST", "/v1/traces/find"), ("POST", "/v1/traces/stats"), ("GET", "/v1/traces/t1/spans"), ("GET", "/v1/traces/t1/spans/s1")] {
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
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.to_str().unwrap(), "--durability", "none"]).args(extra);
    // The start message names the viewer.
    let common::Started { child, http, line, .. } = common::start(cmd);
    (Srv(child, http), line)
}

#[test]
fn the_binary_serves_the_viewer_unless_no_ui() {
    let dir = temp("bin");
    let (on, line) = start(&dir.join("store"), &[]);
    assert_eq!(common::row(&line, "Viewer"), Some(format!("http://127.0.0.1:{}/", on.1).as_str()), "{line}");
    let (code, head, body) = http_get(on.1, "/").unwrap();
    assert_eq!(code, 200);
    assert!(head.contains("content-security-policy: default-src 'self'") && head.contains("x-content-type-options: nosniff"), "{head}");
    // The script that the page names (the others are pages that load when first opened).
    let script = ui::FILES.iter().find(|f| f.path.starts_with(ui::HASHED) && f.path.ends_with(".js") && body.contains(f.path)).expect("the page names a script").path;
    let (code, head, _) = http_get(on.1, script).unwrap();
    assert_eq!(code, 200);
    assert!(head.contains("content-type: text/javascript") && head.contains("immutable") && head.contains("require-trusted-types-for 'script'"), "{head}");
    drop(on);

    let (off, line) = start(&dir.join("store"), &["--no-ui"]);
    assert_eq!(common::row(&line, "Viewer"), Some("off (--no-ui)"), "{line}");
    for &ui::File { path, .. } in ui::FILES {
        assert_eq!(http_get(off.1, path).unwrap().0, 404, "{path}");
    }
    assert_eq!(http_get(off.1, "/v1/storage").unwrap().0, 200, "the API is still there");
    drop(off);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- the built files are the build of the sources (D-ui-2) ----

/// Every file under `dir` (names that start with a dot left out), as `web/viewer/stamp.mjs` lists them.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.file_name().unwrap().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The hash of `web/viewer/stamp.mjs` (`treeHash`): SHA-256 over every file, sorted by its relative path (`/`
/// between parts, byte order), of: the path, a zero byte, the length in decimal, a zero byte, the bytes. For the
/// sources, the folders `node_modules`, `test`, `e2e`, `coverage` and the files with `.test.` in the name or ending
/// in `.md` are left out: they are not inputs of the build.
fn tree_hash(dir: &Path, sources: bool) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for (rel, p) in hashed(dir, sources) {
        let bytes = std::fs::read(p).unwrap();
        ctx.update(format!("{rel}\0{}\0", bytes.len()).as_bytes());
        ctx.update(&bytes);
    }
    ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The files that `tree_hash` reads, by their relative path, in its order.
fn hashed(dir: &Path, sources: bool) -> Vec<(String, PathBuf)> {
    fn walk(root: &Path, dir: &Path, sources: bool, out: &mut Vec<(String, PathBuf)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                if !(sources && ["node_modules", "test", "e2e", "coverage"].contains(&name.as_str())) {
                    walk(root, &p, sources, out);
                }
            } else if !(sources && (name.contains(".test.") || name.ends_with(".md"))) {
                let rel = p.strip_prefix(root).unwrap().components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                out.push((rel, p));
            }
        }
    }
    let mut list = Vec::new();
    walk(dir, dir, sources, &mut list);
    list.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    list
}

/// A change of a source of the viewer without a new build, or a built file edited by hand, fails here. The command
/// that makes the build and the stamp again: `pnpm --dir web/viewer build` (docs/agents/commands.md).
#[test]
fn the_built_viewer_is_the_build_of_its_sources() {
    let server = Path::new(env!("CARGO_MANIFEST_DIR"));
    let stamp = std::fs::read_to_string(server.join("viewer.stamp")).expect("crates/server/viewer.stamp: build the viewer with pnpm --dir web/viewer build");
    let now = format!("sources {}\nbuild {}\n", tree_hash(&server.join("../../web/viewer"), true), tree_hash(&server.join("viewer"), false));
    assert_eq!(stamp, now, "the built viewer (crates/server/viewer/) is not the build of web/viewer/: run pnpm --dir web/viewer build, and commit both");
}

// ---- compressed answers (D-ui-8) ----

async fn get_with(app: &Router, method: &str, path: &str, accept: Option<&str>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(a) = accept {
        req = req.header("accept-encoding", a);
    }
    let resp = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    (status, headers, axum::body::to_bytes(resp.into_body(), 1 << 24).await.unwrap().to_vec())
}

fn gunzip(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(b).read_to_end(&mut out).unwrap();
    out
}

/// Every text file has a Brotli and a gzip copy that is smaller, and the gzip copy is the file. (The build decoded
/// the Brotli copy; `e2e/viewer.mjs` fetches each file with `br` and compares it with the plain file.)
#[test]
fn the_text_files_have_smaller_compressed_copies() {
    for f in ui::FILES {
        let text = ["text/", "image/svg"].iter().any(|m| f.mime.starts_with(m));
        assert_eq!((f.br.is_some(), f.gzip.is_some()), (text, text), "{}", f.path);
        if let (Some(br), Some(gz)) = (f.br, f.gzip) {
            assert!(br.len() < f.body.len() && gz.len() < f.body.len(), "{}", f.path);
            assert_eq!(gunzip(gz), f.body, "{}", f.path);
        }
    }
    let script = ui::FILES.iter().filter(|f| f.path.ends_with(".js")).max_by_key(|f| f.body.len()).unwrap();
    assert!(script.br.unwrap().len() * 3 < script.body.len(), "Brotli makes the script at least 3 times smaller");
}

/// The coding of an answer follows the request's Accept-Encoding: Brotli or gzip when taken (the higher q; Brotli on
/// a tie), else the file as it is; `Vary: Accept-Encoding` on every answer of a file that has copies; never a copy
/// of a font.
#[tokio::test]
async fn the_answer_is_compressed_as_the_request_allows() {
    let dir = temp("coding");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).with_ui().http();
    let script = ui::FILES.iter().filter(|f| f.path.ends_with(".js")).max_by_key(|f| f.body.len()).unwrap();
    let (br, gz) = (script.br.unwrap(), script.gzip.unwrap());
    let cases: &[(&str, Option<&str>, Option<&str>)] = &[
        ("GET", None, None),
        ("GET", Some(""), None),
        ("GET", Some("identity"), None),
        ("GET", Some("deflate"), None),
        ("GET", Some("gzip"), Some("gzip")),
        ("GET", Some("x-gzip"), Some("gzip")),
        ("GET", Some("br"), Some("br")),
        ("GET", Some("BR"), Some("br")),
        ("GET", Some("gzip, deflate, br, zstd"), Some("br")),
        ("GET", Some("*"), Some("br")),
        ("GET", Some("br;q=0, gzip"), Some("gzip")),
        ("GET", Some("gzip;q=0.5, br;q=0.1"), Some("gzip")),
        ("GET", Some("gzip;q=0.5, br;q=0.5"), Some("br")),
        ("GET", Some("br;q=0, gzip;q=0"), None),
        ("GET", Some("*;q=0, gzip"), Some("gzip")),
        ("GET", Some("br;q=nonsense, gzip;q=0.2"), Some("gzip")),
        ("HEAD", Some("br"), Some("br")),
    ];
    for &(method, accept, want) in cases {
        let (status, h, body) = get_with(&app, method, script.path, accept).await;
        assert_eq!(status, StatusCode::OK, "{accept:?}");
        let header = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(header("content-encoding").as_deref(), want, "{method} {accept:?}");
        assert_eq!(header("vary").as_deref(), Some("accept-encoding"), "{method} {accept:?}");
        assert_eq!(header("content-type").as_deref(), Some(script.mime));
        assert_eq!(header("content-security-policy").as_deref(), Some(ui::CSP), "the headers stay");
        assert!(header("cache-control").unwrap().contains("immutable"));
        let sent = match want {
            Some("br") => br,
            Some("gzip") => gz,
            _ => script.body,
        };
        assert_eq!(header("content-length"), Some(sent.len().to_string()), "{method} {accept:?}");
        if method == "GET" {
            assert_eq!(body, sent, "{accept:?}");
            if want == Some("gzip") {
                assert_eq!(gunzip(&body), script.body);
            }
        } else {
            assert!(body.is_empty());
        }
    }
    // Two Accept-Encoding headers count together.
    let req = Request::builder().uri(script.path).header("accept-encoding", "gzip;q=0.3").header("accept-encoding", "br;q=0.9").body(Body::empty()).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.headers().get("content-encoding").unwrap(), "br");
    // The page itself too; a font never (no copy, no Vary).
    let (_, h, body) = get_with(&app, "GET", "/", Some("gzip")).await;
    assert_eq!((h.get("content-encoding").unwrap(), h.get("vary").unwrap()), (&"gzip".parse::<axum::http::HeaderValue>().unwrap(), &"accept-encoding".parse::<axum::http::HeaderValue>().unwrap()));
    assert_eq!(gunzip(&body), ui::FILES.iter().find(|f| f.path == "/").unwrap().body);
    let font = ui::FILES.iter().find(|f| f.path.ends_with(".woff2")).unwrap();
    let (status, h, body) = get_with(&app, "GET", font.path, Some("br, gzip")).await;
    assert_eq!((status, h.get("content-encoding"), h.get("vary"), body.as_slice()), (StatusCode::OK, None, None, font.body));
    // An error of the router is not compressed either.
    let (status, h, _) = get_with(&app, "GET", "/ui/a/missing.js", Some("br")).await;
    assert_eq!((status, h.get("content-encoding")), (StatusCode::NOT_FOUND, None));
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The dependencies of the viewer are inputs of the stamp (review of 4159e69, item 7): its `package.json` and its own
/// lockfile are hashed, so a dependency update without a new build fails `the_built_viewer_is_the_build_of_its_sources`.
/// Before, the lockfile was the workspace root's, outside the hashed folder, and a change of it left the stamp good.
#[test]
fn the_stamp_covers_the_dependencies_of_the_viewer() {
    let viewer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/viewer");
    let files = hashed(&viewer, true);
    let names: Vec<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
    for f in ["package.json", "pnpm-lock.yaml", "vite.config.ts", "tsconfig.json", "index.html", "stamp.mjs", "src/main.tsx"] {
        assert!(names.contains(&f), "{f} is not an input of the stamp: {names:?}");
    }
    // A copy of the hashed files has the same hash; one more line in its lockfile changes it.
    let copy = temp("lock");
    for (rel, p) in &files {
        let to = copy.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(p, to).unwrap();
    }
    assert_eq!(tree_hash(&copy, true), tree_hash(&viewer, true));
    let lock = copy.join("pnpm-lock.yaml");
    let mut text = std::fs::read_to_string(&lock).unwrap();
    text.push_str("\n# a changed dependency\n");
    std::fs::write(&lock, text).unwrap();
    assert_ne!(tree_hash(&copy, true), tree_hash(&viewer, true), "a change of the lockfile must make the build old");
    std::fs::remove_dir_all(copy).unwrap();
}
