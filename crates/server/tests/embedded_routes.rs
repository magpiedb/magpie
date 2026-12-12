//! Routes of the program that embeds the server (ANU-129, H9): `Server::with_route` serves them behind the same
//! host check, cross-site rule, body limit, CORS, metrics and key check as the open routes; with tenants the key's
//! tenant is set for them. A route of the server's own is refused with a panic. (`route_access` and its agreement
//! with the router: the unit tests of `src/auth.rs`, which read `auth::ROUTES` itself.)

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::routing::{get, post};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::tenants::Tenants;
use magpie_server::{Access, Server};
use serde_json::Value;
use tower::ServiceExt;

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

/// The routes of a program, as phase 2 has them: a status that needs a read key, two public checks for a load
/// balancer, a write, a body reader (the body limit), and an echo of the tenant header the handler gets.
fn with_routes(srv: Server) -> Server {
    srv.with_route(Method::GET, "/cluster/status", Access::Read, get(|| async { "status: writer" }))
        .with_route(Method::GET, "/cluster/ready", Access::Public, get(|h: HeaderMap| async move { format!("ready tenant={:?}", h.get("x-magpie-tenant")) }))
        .with_route(Method::POST, "/cluster/step-down", Access::Write, post(|| async { "stepped down" }))
        .with_route(Method::POST, "/cluster/query", Access::Read, post(|| async { "answer" }))
        .with_route(Method::POST, "/cluster/echo", Access::Write, post(|b: Bytes| async move { format!("{} bytes", b.len()) }))
        .with_route(Method::GET, "/cluster/whoami", Access::Read, get(|h: HeaderMap| async move { format!("tenant={:?}", h.get("x-magpie-tenant")) }))
}

async fn call(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
    let (status, h) = (resp.status(), resp.headers().clone());
    (status, h, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned())
}

fn keyfile(dir: &std::path::Path, list: &[(&str, &str)], one_store: bool) -> (Vec<String>, Arc<Keys>) {
    let mut keys = Vec::new();
    let mut file = String::new();
    for (tenant, rights) in list {
        let (k, line) = new_key(tenant, rights).unwrap();
        keys.push(k);
        file += &line;
        file.push('\n');
    }
    std::fs::write(dir.join("keys.jsonl"), file).unwrap();
    (keys, Arc::new(Keys::open(dir.join("keys.jsonl"), one_store).unwrap()))
}

/// With keys: the access of each route as the open routes have it (401 with no key, 200 with the right, 403 with a
/// key of the other right), the host check on every route, the cross-site rule, the body limit, the 405 of another
/// method, CORS, and the count in `/metrics` by the route's pattern.
#[tokio::test]
async fn a_route_of_the_program_has_the_checks_of_the_open_routes() {
    let dir = tempfile::tempdir().unwrap();
    let (k, keys) = keyfile(dir.path(), &[("default", "read"), ("default", "write")], true);
    let (read, write) = (format!("Bearer {}", k[0]), format!("Bearer {}", k[1]));
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let cors = magpie_server::cors::Cors::new(&["https://dash.example".into()], true).unwrap();
    let srv = with_routes(Server::new(store, 1 << 10).with_keys(keys).with_host_check(vec!["magpie.internal".into()]).with_cors(cors));
    let app = srv.http();
    let host = ("host", "magpie.internal");

    // Read.
    let (status, h, body) = call(&app, "GET", "/cluster/status", &[host], Vec::new()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(h["www-authenticate"], "Bearer");
    assert!(serde_json::from_str::<Value>(&body).unwrap()["error"].is_string(), "{body}");
    assert_eq!(call(&app, "GET", "/cluster/status", &[host, ("authorization", &read)], Vec::new()).await.2, "status: writer");
    assert_eq!(call(&app, "GET", "/cluster/status", &[host, ("authorization", &read)], Vec::new()).await.0, StatusCode::OK);
    let (status, _, body) = call(&app, "GET", "/cluster/status", &[host, ("authorization", &write)], Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a write key may not read: {body}");
    assert_eq!(call(&app, "HEAD", "/cluster/status", &[host, ("authorization", &read)], Vec::new()).await.0, StatusCode::OK);
    // Write.
    assert_eq!(call(&app, "POST", "/cluster/step-down", &[host], Vec::new()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/cluster/step-down", &[host, ("authorization", &read)], Vec::new()).await.0, StatusCode::FORBIDDEN);
    let (status, _, body) = call(&app, "POST", "/cluster/step-down", &[host, ("authorization", &write)], Vec::new()).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "stepped down"));
    // Public.
    let (status, _, body) = call(&app, "GET", "/cluster/ready", &[host], Vec::new()).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "ready tenant=None"));
    // Another method: the 405 of the open routes, with Allow, before the key check.
    let (status, h, _) = call(&app, "PUT", "/cluster/status", &[host], Vec::new()).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(h["allow"], "GET,HEAD");
    // The host check, on a route with a key and on a public one.
    for (path, auth) in [("/cluster/status", read.as_str()), ("/cluster/ready", "")] {
        let (status, _, body) = call(&app, "GET", path, &[("host", "rebound.example"), ("authorization", auth)], Vec::new()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert!(body.contains("HOST_NOT_ALLOWED"), "{path}: {body}");
    }
    // The cross-site rule.
    let (status, _, body) = call(&app, "POST", "/cluster/step-down", &[host, ("authorization", &write), ("sec-fetch-site", "cross-site")], Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("CROSS_SITE"), "{body}");
    // The body limit of the server (1 KiB here).
    assert_eq!(call(&app, "POST", "/cluster/echo", &[host, ("authorization", &write)], vec![b'x'; 1000]).await.2, "1000 bytes");
    assert_eq!(call(&app, "POST", "/cluster/echo", &[host, ("authorization", &write)], vec![b'x'; 2000]).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    // CORS: an allowed origin gets its preflight and its header.
    let origin = ("origin", "https://dash.example");
    let (status, h, _) = call(&app, "OPTIONS", "/cluster/status", &[host, origin, ("access-control-request-method", "GET")], Vec::new()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(h["access-control-allow-origin"], "https://dash.example");
    let (status, h, _) = call(&app, "GET", "/cluster/status", &[host, origin, ("authorization", &read)], Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["access-control-allow-origin"], "https://dash.example");
    // Counted in /metrics by its pattern.
    let (status, _, metrics) = call(&app, "GET", "/metrics", &[host, ("authorization", &read)], Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    for line in [r#"magpie_http_requests_total{route="/cluster/status",code="200"}"#, r#"magpie_http_requests_total{route="/cluster/status",code="401"}"#, r#"magpie_http_requests_total{route="/cluster/ready",code="200"}"#] {
        assert!(metrics.lines().any(|l| l.starts_with(line)), "{line} is not in /metrics");
    }
}

/// With tenants and keys: a key's tenant is set in `x-magpie-tenant` for the program's route, a header that names
/// another tenant is refused, and a public route never gets a tenant that the client sent.
#[tokio::test]
async fn with_tenants_the_route_gets_the_tenant_of_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (k, keys) = keyfile(dir.path(), &[("acme", "read"), ("globex", "read")], false);
    let tenants = Arc::new(Tenants::new(dir.path().join("tenants"), opts(), 4).unwrap());
    let app = with_routes(Server::with_tenants(tenants.clone(), 1 << 20).with_keys(keys)).http();
    let acme = format!("Bearer {}", k[0]);
    assert_eq!(call(&app, "GET", "/cluster/whoami", &[("authorization", &acme)], Vec::new()).await.2, r#"tenant=Some("acme")"#);
    assert_eq!(call(&app, "GET", "/cluster/whoami", &[("authorization", &acme), ("x-magpie-tenant", "acme")], Vec::new()).await.2, r#"tenant=Some("acme")"#);
    assert_eq!(call(&app, "GET", "/cluster/whoami", &[("authorization", &acme), ("x-magpie-tenant", "globex")], Vec::new()).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, "GET", "/cluster/ready", &[("x-magpie-tenant", "globex")], Vec::new()).await.2, "ready tenant=None");
    drop(app);
    assert!(tenants.close_all());
}

/// Without keys: the host check and the cross-site rule still apply; every route runs with no key, as the open ones.
#[tokio::test]
async fn without_keys_the_host_check_and_the_cross_site_rule_still_apply() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let app = with_routes(Server::new(store, 1 << 20).with_host_check(Vec::new())).http();
    let local = ("host", "127.0.0.1:4318");
    assert_eq!(call(&app, "GET", "/cluster/status", &[local], Vec::new()).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/cluster/step-down", &[local], Vec::new()).await.0, StatusCode::OK);
    for (method, path) in [("GET", "/cluster/status"), ("GET", "/cluster/ready"), ("POST", "/cluster/step-down")] {
        let (status, _, body) = call(&app, method, path, &[("host", "rebound.example:4318")], Vec::new()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        assert!(body.contains("HOST_NOT_ALLOWED"), "{body}");
    }
    let (status, _, body) = call(&app, "POST", "/cluster/step-down", &[local, ("origin", "https://evil.example")], Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("CROSS_SITE"), "{body}");
    assert_eq!(call(&app, "POST", "/cluster/step-down", &[local, ("origin", "http://127.0.0.1:4318")], Vec::new()).await.0, StatusCode::OK);
}

/// The panic of `with_route`, as text.
fn panics(f: impl FnOnce() -> Server) -> String {
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).err().expect("with_route did not panic");
    caught.downcast_ref::<String>().cloned().or_else(|| caught.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
}

/// A route of the server's own, with any method, is refused; so is a path that would take requests from one, a route
/// given twice, a method the server does not route, and a pattern that axum cannot hold. All in `with_route`, not
/// later in `http()`.
#[test]
fn a_route_of_the_server_given_to_with_route_panics() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let srv = || Server::new(store.clone(), 1 << 20);
    let h = || get(|| async { "x" });
    let refused = |srv: Server, method: Method, path: &'static str, why: &str| {
        let m = panics(|| srv.with_route(method.clone(), path, Access::Read, h()));
        assert!(m.contains(why), "{method} {path}: {m}");
    };
    for (method, path) in [(Method::POST, "/v1/traces"), (Method::GET, "/healthz"), (Method::GET, "/metrics"), (Method::POST, "/healthz"), (Method::GET, "/v1/traces"), (Method::PUT, "/v1/traces/{id}"), (Method::GET, "/mcp"), (Method::POST, "/oauth/token")] {
        refused(srv(), method, path, "a path of the server's own routes");
    }
    refused(srv(), Method::GET, "/v1/traces/mine", "would take requests from a route of the server");
    refused(srv(), Method::GET, "/v1/traces/{trace}", "would take requests from a route of the server");
    refused(srv().with_route(Method::GET, "/cluster/status", Access::Public, h()), Method::GET, "/cluster/status", "given before");
    refused(srv(), Method::HEAD, "/cluster/status", "give GET (it answers HEAD too)");
    refused(srv(), Method::OPTIONS, "/cluster/status", "give GET");
    // The panics of axum: a path with no slash, and two names at one place.
    refused(srv(), Method::GET, "cluster", "must start with a `/`");
    refused(srv().with_route(Method::GET, "/cluster/{node}", Access::Read, h()), Method::GET, "/cluster/{id}", "conflict");
    // The page of the viewer is the server's only when it serves the viewer.
    refused(srv().with_ui(), Method::GET, "/", "a path of the server's own routes");
    drop(srv().with_route(Method::GET, "/", Access::Public, h()).http());
}

/// Two methods on one path, each with its own access and its own handler.
#[tokio::test]
async fn a_path_can_have_two_methods() {
    let dir = tempfile::tempdir().unwrap();
    let (k, keys) = keyfile(dir.path(), &[("default", "read")], true);
    let read = format!("Bearer {}", k[0]);
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    // A handler that takes every method: only the method of its route reaches it.
    let app = Server::new(store, 1 << 20)
        .with_keys(keys)
        .with_route(Method::GET, "/cluster/lease", Access::Read, axum::routing::any(|| async { "got" }))
        .with_route(Method::POST, "/cluster/lease", Access::Write, axum::routing::any(|| async { "posted" }))
        .http();
    assert_eq!(call(&app, "GET", "/cluster/lease", &[("authorization", &read)], Vec::new()).await.2, "got");
    assert_eq!(call(&app, "POST", "/cluster/lease", &[("authorization", &read)], Vec::new()).await.0, StatusCode::FORBIDDEN);
    let (status, h, _) = call(&app, "DELETE", "/cluster/lease", &[("authorization", &read)], Vec::new()).await;
    assert_eq!((status, h["allow"].to_str().unwrap()), (StatusCode::METHOD_NOT_ALLOWED, "GET,HEAD,POST"));
}

/// With no keys and `--cors-origin`: an allowed origin may call a route that reads, and a `POST` route that writes
/// keeps the `403 CROSS_SITE`, as the open routes (D420).
#[tokio::test]
async fn cors_without_keys_reads_the_access_of_the_route() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path().join("s"), opts()).unwrap());
    let cors = magpie_server::cors::Cors::new(&["https://dash.example".into()], false).unwrap();
    let app = with_routes(Server::new(store, 1 << 20).with_cors(cors)).http();
    let from = [("origin", "https://dash.example"), ("sec-fetch-site", "cross-site")];
    let (status, _, body) = call(&app, "POST", "/cluster/query", &from, Vec::new()).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "answer"));
    let (status, _, body) = call(&app, "POST", "/cluster/step-down", &from, Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("CROSS_SITE"), "{body}");
}
