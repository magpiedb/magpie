//! The OpenAPI document of the HTTP API (D418, D419): `crates/server/openapi.json` (OpenAPI 3.1), written by
//! hand and served at `GET /v1/openapi.json`, with the right of `/v1/version` (a read key, when the server has keys).
//!
//! Written by hand, not made from the types: the request types are the engine's (`crates/core`, no schema derive
//! there), the server reads more forms than they do (`input.rs`: `q`, times as text, short texts, conditions at the
//! top of a body), and the answers get fields a person reads (`input::readable`). A document made from the types
//! would be wrong on every route. Tests keep the file and the code together:
//! - here: every route of the router is in the document with the right of `auth::ROUTES`, and back; each documented
//!   method of a path is served, and every other method is a 405;
//! - `tests/openapi.rs`: the file is valid OpenAPI 3.1; every shared example (`testdata/query-examples.json`) and
//!   every answer of a test server is checked against the schemas, the errors too.

use axum::http::header;
use axum::response::{IntoResponse, Response};

/// Where the server serves the document.
pub const PATH: &str = "/v1/openapi.json";

/// The document, as committed.
pub const DOCUMENT: &str = include_str!("../openapi.json");

/// `GET /v1/openapi.json`: the committed file, byte for byte.
pub(crate) async fn serve() -> Response {
    ([(header::CONTENT_TYPE, "application/json")], DOCUMENT).into_response()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use magpiedb::{Durability, Options, Store};
    use serde_json::Value;
    use tower::ServiceExt;

    use super::*;
    use crate::{auth, Server};

    /// Routes that are not in `auth::ROUTES`: public, or with their own rule (`/metrics`).
    const OUTSIDE_ROUTES: &[(&str, &str)] = &[("GET", "/healthz"), ("GET", "/metrics"), ("GET", "/")];

    const METHODS: [&str; 5] = ["get", "post", "put", "delete", "patch"];

    fn doc() -> Value {
        serde_json::from_str(DOCUMENT).expect("openapi.json is JSON")
    }

    /// `/v1/traces/{id}` and `/v1/traces/{traceId}` are the same route.
    fn shape(path: &str) -> String {
        let mut out = String::new();
        let mut inside = false;
        for c in path.chars() {
            match c {
                '{' => {
                    inside = true;
                    out.push_str("{}");
                }
                '}' => inside = false,
                _ if inside => {}
                c => out.push(c),
            }
        }
        out
    }

    /// (METHOD, path shape) -> the operation, for every operation of the document.
    fn operations(doc: &Value) -> BTreeMap<(String, String), Value> {
        let mut ops = BTreeMap::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for m in METHODS {
                if let Some(op) = item.get(m) {
                    ops.insert((m.to_uppercase(), shape(path)), op.clone());
                }
            }
        }
        ops
    }

    #[test]
    fn the_document_names_this_build() {
        let d = doc();
        assert!(d["openapi"].as_str().unwrap().starts_with("3.1."), "OpenAPI 3.1 (D418)");
        assert_eq!(d["info"]["version"], env!("CARGO_PKG_VERSION"), "set info.version of crates/server/openapi.json to the version of the release");
        // Every operation id once.
        let ops = operations(&d);
        let ids: BTreeSet<&str> = ops.values().map(|o| o["operationId"].as_str().expect("operationId")).collect();
        assert_eq!(ids.len(), ops.len());
    }

    /// Every route of `auth::ROUTES` is in the document with its right (`x-magpie-right`), and every operation of the
    /// document is in `auth::ROUTES` or is one of `OUTSIDE_ROUTES`.
    #[test]
    fn the_document_and_the_route_table_agree() {
        let ops = operations(&doc());
        for (method, path, right) in auth::routes() {
            let op = ops.get(&(method.to_string(), shape(path))).unwrap_or_else(|| panic!("{method} {path} (auth.rs ROUTES) is not in openapi.json"));
            assert_eq!(op["x-magpie-right"], right, "{method} {path}: x-magpie-right");
        }
        for ((method, path), op) in &ops {
            let right = auth::routes().find(|(m, p, _)| m == method && shape(p) == *path).map(|(_, _, r)| r);
            let outside = OUTSIDE_ROUTES.iter().any(|(m, p)| m == method && p == path);
            assert!(right.is_some() || outside, "{method} {path} is in openapi.json but not in auth.rs ROUTES");
            match (outside, right, op.get("security")) {
                // The MCP browser login (`oauth.rs`): public, as OAuth needs; no key.
                (false, Some("public"), sec) => assert_eq!(sec, Some(&Value::Array(vec![])), "{method} {path}: a public route has `security: []`"),
                // A route behind the key check takes the key (`apiKey`); the OTLP trace routes also Basic (D391).
                (false, _, Some(sec)) => {
                    assert!(sec.as_array().is_some_and(|a| a.iter().any(|s| s.get("apiKey").is_some())), "{method} {path}: a route behind the key check needs the key")
                }
                _ => {}
            }
            assert_eq!(op.get("x-magpie-right").is_some(), right.is_some(), "{method} {path}: x-magpie-right only on the routes of auth.rs ROUTES");
        }
    }

    /// The path of each `.route(..)` of the server's code (the tests left out), and the files of the viewer.
    fn router_paths() -> BTreeSet<String> {
        let consts = [("auth::LANGFUSE_TRACES", auth::LANGFUSE_TRACES), ("PATH", crate::mcp::PATH), ("crate::openapi::PATH", PATH)];
        let mut out = BTreeSet::new();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![];
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
        assert!(files.len() > 20, "the files of src/");
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            for (i, _) in code.match_indices(".route(") {
                let arg = code[i + ".route(".len()..].trim_start();
                let first = arg.split([',', ')']).next().unwrap().trim();
                if let Some(lit) = first.strip_prefix('"') {
                    out.insert(lit.trim_end_matches('"').to_string());
                } else if first == "f.path" {
                    // The viewer (`ui.rs`): its page at `/`, its files under `/ui/` (one operation, `GET /`).
                    for file in crate::ui::FILES {
                        assert!(file.path == "/" || file.path.starts_with("/ui/"), "a viewer file outside /ui/: {}", file.path);
                    }
                    out.insert("/".into());
                } else if first == "e.path" || first == "tried" {
                    // The routes of the program that embeds the server (`Server::with_route`): not in the document.
                } else {
                    let (_, path) = consts.iter().find(|(name, _)| *name == first).unwrap_or_else(|| panic!("{}: .route({first}, ..): add the constant to router_paths", f.display()));
                    out.insert(path.to_string());
                }
            }
        }
        out
    }

    /// Every path of the router is in the document, and every path of the document is a route.
    #[test]
    fn every_route_of_the_code_is_in_the_document() {
        let documented: BTreeSet<String> = doc()["paths"].as_object().unwrap().keys().map(|p| shape(p)).collect();
        let routed: BTreeSet<String> = router_paths().iter().map(|p| shape(p)).collect();
        assert!(routed.len() >= 30, "found {} routes in src/: the scan is broken", routed.len());
        assert_eq!(routed, documented, "routes of src/ (left) and paths of openapi.json (right)");
    }

    /// The limits of the MCP login as the document states them are the limits of the code, with `Retry-After: 60`.
    #[test]
    fn the_limits_of_the_mcp_login_are_the_limits_of_the_code() {
        use crate::oauth::*;
        let d = doc();
        let answer = |path: &str, method: &str, status: &str| d["paths"][path][method]["responses"][status].clone();
        for (method, per_caller, total) in [("register", REGISTER_PER_CALLER, REGISTER_PER_MIN), ("get", PAGES_PER_CALLER, PAGES_PER_MIN), ("post", WRONG_APPROVALS_PER_CALLER, WRONG_APPROVALS_PER_MIN)] {
            let (path, m) = if method == "register" { ("/oauth/register", "post") } else { ("/oauth/authorize", method) };
            let r = answer(path, m, "429");
            let text = r["description"].as_str().unwrap();
            assert!(text.contains(&format!("{per_caller} of one caller, or {total} of the whole server")), "{m} {path}: {text}");
            assert_eq!(r["headers"]["Retry-After"]["schema"]["const"], "60", "{m} {path}");
            assert!(answer(path, m, "400")["description"].as_str().unwrap().contains("`--trusted-proxy` that name no caller"), "{m} {path}");
        }
        let consent = d["paths"]["/oauth/authorize"]["post"]["description"].as_str().unwrap();
        assert!(consent.contains(&format!("{TRIES} wrong keys or codes end the page")), "{consent}");
    }

    /// Each documented method of each path is served (not 404, not 405), and every other method of the path is a
    /// 405: the methods of the document are the methods of the router. On a server with keys, so that a route
    /// missing from `auth::ROUTES` would answer its 500, and with the MCP browser login (its routes are served only
    /// then).
    #[tokio::test]
    async fn each_documented_method_is_served_and_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path().join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
        let (key, line) = auth::new_key("default", "read,write").unwrap();
        let keys_file = dir.path().join("keys.jsonl");
        std::fs::write(&keys_file, format!("{line}\n")).unwrap();
        let keys = Arc::new(auth::Keys::open(&keys_file, true).unwrap());
        let oauth = Arc::new(crate::oauth::OAuth::open("https://magpie.example.com", dir.path().join("mcp-logins.json"), true).unwrap());
        let app = Server::new(store, 1 << 20).with_keys(keys).with_ui().with_mcp().with_oauth(oauth).http();
        let d = doc();
        for (path, item) in d["paths"].as_object().unwrap() {
            let concrete = path.replace("{traceId}", "t1").replace("{spanId}", "s1").replace("{sessionId}", "c1");
            for m in METHODS {
                let req = Request::builder()
                    .method(m.to_uppercase().as_str())
                    .uri(&concrete)
                    .header("authorization", format!("Bearer {key}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap();
                let resp = app.clone().oneshot(req).await.unwrap();
                let status = resp.status();
                let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
                let text = String::from_utf8_lossy(&body);
                if item.get(m).is_some() {
                    // A 404 of a handler (no such trace) has a body; the router's own 404 and 405 have none.
                    let routed = !(status == StatusCode::METHOD_NOT_ALLOWED || (status == StatusCode::NOT_FOUND && body.is_empty()));
                    assert!(routed, "{m} {path}: documented, answered {status}: {text}");
                    assert!(!text.contains("server bug"), "{m} {path}: {text}");
                } else {
                    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{m} {path}: not documented, answered {status}: {text}");
                }
            }
        }
    }
}
