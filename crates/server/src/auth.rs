//! API keys (ANU-52). A key belongs to one tenant and has rights: `read` (queries) and `write` (OTLP exports and
//! scores). A request sends `Authorization: Bearer <key>` (gRPC: the `authorization` metadata); the tenant comes
//! from the key, never from the caller.
//!
//! The key file is JSON Lines: one key per line, `{"tenant": "acme", "rights": ["read", "write"], "sha256": "<hex>"}`.
//! Blank lines and lines that start with `#` are skipped. The file holds only the SHA-256 of each key: a copy of the
//! file lets nobody in. A plain hash is enough because keys are 32 random bytes, not passwords a person picks.
//! `magpie-server keygen` makes a key and prints its line. The server reads the file again every few seconds.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

use axum::extract::{MatchedPath, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;

use crate::tenants::{check_id, TENANT_HEADER};
use crate::{Failure, Server};

/// The tenant of a key line without `tenant`, and the only tenant a server with one store (`--dir`) takes.
pub const DEFAULT_TENANT: &str = "default";
/// New keys start with this, so a secret scanner (and a person) can tell what they are.
const KEY_PREFIX: &str = "mgp_";

/// The HTTP routes and the right each needs. A route that is not here is refused when the server has keys: add every
/// new route here (a query: read; anything that changes data: write).
const ROUTES: &[(&str, &str, Right)] = &[
    ("POST", "/v1/traces", Right::Write),
    // OTLP metrics and logs: answered and never stored (`signals.rs`), with the right of an export.
    ("POST", "/v1/metrics", Right::Write),
    ("POST", "/v1/logs", Right::Write),
    ("POST", "/v1/scores", Right::Write),
    ("POST", "/v1/scores/aggregate", Right::Read),
    ("GET", "/v1/sessions/{id}/scores", Right::Read),
    ("POST", "/v1/search", Right::Read),
    ("POST", "/v1/count", Right::Read),
    ("POST", "/v1/traces/find", Right::Read),
    ("POST", "/v1/traces/stats", Right::Read),
    ("POST", "/v1/aggregate", Right::Read),
    ("GET", "/v1/traces/{id}", Right::Read),
    ("GET", "/v1/traces/{id}/scores", Right::Read),
    ("GET", "/v1/traces/{id}/spans", Right::Read),
    ("GET", "/v1/traces/{id}/spans/{span_id}", Right::Read),
    ("POST", "/v1/export", Right::Read),
    ("POST", "/v1/export/scores", Right::Read),
    ("POST", "/v1/sessions/find", Right::Read),
    ("GET", "/v1/sessions/{id}", Right::Read),
    ("POST", "/v1/traces/delete", Right::Write),
    ("POST", "/v1/purge", Right::Write),
    ("GET", "/v1/storage", Right::Read),
    ("GET", "/v1/mask", Right::Read),
    ("GET", "/v1/version", Right::Read),
    // MCP (`mcp.rs`): read-only tools over the query API.
    ("POST", "/mcp", Right::Read),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Right {
    Read,
    Write,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(default = "default_tenant")]
    tenant: String,
    rights: Vec<Right>,
    sha256: String,
}

fn default_tenant() -> String {
    DEFAULT_TENANT.into()
}

struct Key {
    /// SHA-256 of the key, lowercase hex.
    hash: String,
    tenant: String,
    read: bool,
    write: bool,
}

/// The keys of one key file.
pub struct Keys {
    path: PathBuf,
    /// The server has one store: every key must be of tenant `default`.
    one_store: bool,
    /// The file as last read (or the read error), so an unchanged file is not parsed again and a bad one is
    /// reported once.
    seen: Mutex<Option<Result<Vec<u8>, String>>>,
    keys: RwLock<Vec<Key>>,
}

impl Keys {
    /// Reads the key file. `one_store`: for a server with one store, where every key must be of tenant `default`.
    pub fn open(path: impl Into<PathBuf>, one_store: bool) -> Result<Keys, String> {
        let k = Keys { path: path.into(), one_store, seen: Mutex::new(None), keys: RwLock::new(Vec::new()) };
        k.reload()?;
        Ok(k)
    }

    /// Reads the file again. `Ok(Some(n))`: it changed and now has `n` keys. `Ok(None)`: no change since the last
    /// call. `Err`: the file cannot be read or has a bad line; the keys from before stay in use, and the same bad
    /// file gives `Ok(None)` next time.
    pub fn reload(&self) -> Result<Option<usize>, String> {
        let raw = std::fs::read(&self.path).map_err(|e| e.to_string());
        {
            let mut seen = self.seen.lock().unwrap();
            if seen.as_ref() == Some(&raw) {
                return Ok(None);
            }
            *seen = Some(raw.clone());
        }
        let keys = raw.and_then(|raw| parse(&raw, self.one_store)).map_err(|e| format!("key file {}: {e}", self.path.display()))?;
        let n = keys.len();
        *self.keys.write().unwrap() = keys;
        Ok(Some(n))
    }

    pub fn len(&self) -> usize {
        self.keys.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The key's tenant, if `authorization` holds a known key with the right, and `tenant` (the `x-magpie-tenant`
    /// header, if sent) names that same tenant. No key or an unknown one: 401. The right is missing, or the header
    /// names another tenant: 403. Error messages never hold the key.
    pub(crate) fn check(&self, authorization: Option<&[u8]>, tenant: Option<&[u8]>, write: bool) -> Result<String, Failure> {
        let unauthorized = |m: &str| (StatusCode::UNAUTHORIZED, m.to_string());
        let key = authorization.ok_or_else(|| unauthorized("an API key is required: Authorization: Bearer <key>"))?;
        let key = std::str::from_utf8(key)
            .ok()
            .and_then(|v| v.trim().split_once(' '))
            .filter(|(scheme, key)| scheme.eq_ignore_ascii_case("bearer") && !key.trim().is_empty())
            .map(|(_, key)| key.trim())
            .ok_or_else(|| unauthorized("Authorization must be: Bearer <key>"))?;
        let hash = sha256_hex(key);
        let keys = self.keys.read().unwrap();
        // Every key is compared, each in constant time: how long this takes says nothing about how close a guess was.
        let mut found = None;
        for k in keys.iter() {
            if same(k.hash.as_bytes(), hash.as_bytes()) {
                found = Some(k);
            }
        }
        let k = found.ok_or_else(|| unauthorized("unknown API key"))?;
        if !(if write { k.write } else { k.read }) {
            return Err((StatusCode::FORBIDDEN, format!("this API key may not {}", if write { "write" } else { "read" })));
        }
        if let Some(t) = tenant.filter(|t| *t != k.tenant.as_bytes()) {
            let _ = t; // never quoted (D262)
            return Err((StatusCode::FORBIDDEN, format!("{TENANT_HEADER} is not the tenant of this API key")));
        }
        Ok(k.tenant.clone())
    }
}

fn parse(raw: &[u8], one_store: bool) -> Result<Vec<Key>, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "not UTF-8".to_string())?;
    let (mut keys, mut hashes) = (Vec::new(), HashSet::new());
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |m: String| format!("line {}: {m}", i + 1);
        let l: Line = serde_json::from_str(line).map_err(|e| err(e.to_string()))?;
        let hash = l.sha256.to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err("sha256 must be 64 hex characters".into()));
        }
        check_id(&l.tenant).map_err(err)?;
        if one_store && l.tenant != DEFAULT_TENANT {
            return Err(err(format!("tenant {:?}: this server has one store (--dir), so a key must be of tenant {DEFAULT_TENANT:?} or name no tenant", l.tenant)));
        }
        if l.rights.is_empty() {
            return Err(err("rights is empty: give \"read\", \"write\" or both".into()));
        }
        if !hashes.insert(hash.clone()) {
            return Err(err("the same key is on an earlier line".into()));
        }
        keys.push(Key { hash, tenant: l.tenant, read: l.rights.contains(&Right::Read), write: l.rights.contains(&Right::Write) });
    }
    Ok(keys)
}

/// A new key for `tenant` with `rights` (`read`, `write` or `read,write`). Returns the key, which is shown once and
/// stored nowhere, and its line for the key file.
pub fn new_key(tenant: &str, rights: &str) -> Result<(String, String), String> {
    check_id(tenant)?;
    let mut rs = Vec::new();
    for r in rights.split(',').map(str::trim) {
        match r {
            "read" | "write" if !rs.contains(&r) => rs.push(r),
            _ => return Err(format!("rights {rights:?}: give read, write or read,write")),
        }
    }
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "the system gave no random bytes".to_string())?;
    let key = format!("{KEY_PREFIX}{}", hex(&bytes));
    // The tenant id is a-z 0-9 _ - only (check_id), and the rights are two fixed words: no JSON escapes needed.
    let rights = rs.iter().map(|r| format!("\"{r}\"")).collect::<Vec<_>>().join(", ");
    let line = format!(r#"{{"tenant": "{tenant}", "rights": [{rights}], "sha256": "{}"}}"#, sha256_hex(&key));
    Ok((key, line))
}

pub(crate) fn sha256_hex(key: &str) -> String {
    hex(digest(&SHA256, key.as_bytes()).as_ref())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Equal bytes, in a time that depends on the length only.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

/// HTTP middleware for a server with keys: checks the key and its right for the route, then sets `x-magpie-tenant`
/// to the key's tenant (or removes it, for a server with one store), so the handlers use the key's tenant.
pub(crate) async fn http(State(srv): State<Server>, mut req: Request, next: Next) -> Response {
    let method = if req.method() == Method::HEAD { "GET" } else { req.method().as_str() };
    let path = req.extensions().get::<MatchedPath>().map_or("", MatchedPath::as_str);
    let otlp = matches!(path, "/v1/traces" | "/v1/metrics" | "/v1/logs");
    let res = match ROUTES.iter().find(|(m, p, _)| *m == method && *p == path) {
        // A known path with another method: the 405 of a server without keys (user review F5: it was a 500 that
        // named this file). No handler runs, and nothing about the key is told.
        None if ROUTES.iter().any(|(_, p, _)| *p == path) => {
            let allow: Vec<&str> = ROUTES.iter().filter(|(_, p, _)| *p == path).map(|(m, _, _)| *m).flat_map(|m| if m == "GET" { vec!["GET", "HEAD"] } else { vec![m] }).collect();
            let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
            resp.headers_mut().insert(header::ALLOW, HeaderValue::from_str(&allow.join(",")).expect("method names are ASCII"));
            return resp;
        }
        None => Err((StatusCode::INTERNAL_SERVER_ERROR, format!("server bug: {method} {path} has no right in auth.rs ROUTES"))),
        Some((_, _, right)) => {
            let h = req.headers();
            srv.tenant(h.get(header::AUTHORIZATION).map(|v| v.as_bytes()), h.get(TENANT_HEADER).map(|v| v.as_bytes()), *right == Right::Write)
        }
    };
    match res {
        Ok(Some(t)) => {
            req.headers_mut().insert(TENANT_HEADER, HeaderValue::from_str(&t).expect("a tenant id is ASCII"));
            next.run(req).await
        }
        Ok(None) => {
            req.headers_mut().remove(TENANT_HEADER);
            next.run(req).await
        }
        Err(f) => {
            let unauthorized = f.0 == StatusCode::UNAUTHORIZED;
            let mut resp = if otlp {
                let json = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.trim().to_ascii_lowercase().starts_with("application/json"));
                crate::otlp_error(json, f)
            } else {
                crate::api::ApiError::from(f).into_response()
            };
            if unauthorized {
                resp.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            }
            resp
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_is_found_and_the_file_is_checked() {
        let (key, line) = new_key("acme", "write,read").unwrap();
        assert!(key.starts_with(KEY_PREFIX) && key.len() == KEY_PREFIX.len() + 64);
        assert!(!line.contains(&key[KEY_PREFIX.len()..]), "the line must not hold the key");
        let keys = parse(format!("# a comment\n\n{line}\n").as_bytes(), false).unwrap();
        assert_eq!((keys.len(), keys[0].tenant.as_str(), keys[0].read, keys[0].write), (1, "acme", true, true));
        assert_eq!(keys[0].hash, sha256_hex(&key));
        assert_ne!(new_key("acme", "read").unwrap().0, key);

        for bad in ["", "admin", "read,admin", "read,read"] {
            assert!(new_key("acme", bad).is_err(), "{bad:?}");
        }
        assert!(new_key("Acme", "read").is_err());
        let h = "ab".repeat(32);
        let line = |s: &str| s.replace("H", &h);
        for (bad, why) in [
            (line(r#"{"tenant": "acme", "rights": [], "sha256": "H"}"#), "rights is empty"),
            (line(r#"{"tenant": "acme", "rights": ["admin"], "sha256": "H"}"#), "unknown variant"),
            (r#"{"tenant": "acme", "rights": ["read"], "sha256": "abc"}"#.into(), "64 hex"),
            (line(r#"{"tenant": "Acme", "rights": ["read"], "sha256": "H"}"#), "tenant id"),
            (line(r#"{"tenant": "acme", "rights": ["read"], "sha256": "H", "name": "x"}"#), "unknown field"),
            (line("{\"rights\": [\"read\"], \"sha256\": \"H\"}\n{\"rights\": [\"write\"], \"sha256\": \"H\"}"), "line 2: the same key"),
        ] {
            let e = parse(bad.as_bytes(), false).err().unwrap_or_else(|| panic!("{bad} was taken"));
            assert!(e.contains(why), "{bad}: {e}");
        }
        // One store: tenant `default`, or none
        let one = line(r#"{"rights": ["read"], "sha256": "H"}"#);
        assert_eq!(parse(one.as_bytes(), true).unwrap()[0].tenant, DEFAULT_TENANT);
        assert!(parse(line(r#"{"tenant": "acme", "rights": ["read"], "sha256": "H"}"#).as_bytes(), true).err().unwrap().contains("one store"));
    }

    /// A new route that nobody added to `ROUTES` does not run, whatever the key may do.
    #[tokio::test]
    async fn a_route_with_no_right_is_refused() {
        use std::sync::Arc;
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("magpie-server-auth-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (key, line) = new_key("acme", "read,write").unwrap();
        std::fs::write(dir.join("keys.jsonl"), line).unwrap();
        let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), false).unwrap());
        let tenants = Arc::new(crate::tenants::Tenants::new(dir.join("tenants"), magpiedb::Options::default(), 1).unwrap());
        let srv = Server::with_tenants(tenants, 1 << 10).with_keys(keys);
        let app = axum::Router::new()
            .route("/v1/new", axum::routing::post(|| async { "ran" }))
            .route_layer(axum::middleware::from_fn_with_state(srv.clone(), http))
            .with_state(srv);
        let req = Request::post("/v1/new").header("authorization", format!("Bearer {key}")).body(axum::body::Body::empty()).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 10).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("no right in auth.rs ROUTES"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_compares_all_bytes() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd") && !same(b"xbc", b"abc") && !same(b"ab", b"abc"));
    }
}
