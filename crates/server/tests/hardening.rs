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
