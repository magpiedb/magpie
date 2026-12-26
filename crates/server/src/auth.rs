//! API keys (ANU-52). A key belongs to one tenant and has rights: `read` (queries) and `write` (OTLP exports and
//! scores). A request sends `Authorization: Bearer <key>` (gRPC: the `authorization` metadata); the tenant comes
//! from the key, never from the caller.
//!
//! On the OTLP trace routes only (`/v1/traces` and the Langfuse path `/api/public/otel/v1/traces`, ANU-98), a key can
//! also come as the password of `Authorization: Basic base64(<anything>:<key>)`, the header that the Langfuse SDK
//! sends (public key : secret key): the password is checked exactly as a Bearer key, and the user name is not used.
//! A 401 still asks for `Bearer`: a browser never offers a login box, and never keeps a Basic password for the
//! server (D391).
//!
//! The key file is JSON Lines: one key per line, `{"tenant": "acme", "rights": ["read", "write"], "sha256": "<hex>"}`,
//! and optionally `"expires": "2027-01-31"` (or `"2027-01-31T18:00:00Z"`, RFC 3339 with `Z` or an offset): from that
//! moment the key is refused with a message that says it expired (ANU-104). A date alone is 00:00 UTC of that day.
//! A line with no `expires` never expires, as before. Blank lines and lines that start with `#` are skipped. The file holds only the SHA-256 of each key: a copy of the
//! file lets nobody in. A plain hash is enough because keys are 32 random bytes, not passwords a person picks.
//! `magpie-server keygen` makes a key and prints its line, or puts the line into the file (`--keys-file`, `add_line`).
//! The server reads the file again every few seconds.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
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
/// The path where the Langfuse SDK sends its OTLP spans (`{base_url}/api/public/otel/v1/traces`, Langfuse SDK v5).
pub const LANGFUSE_TRACES: &str = "/api/public/otel/v1/traces";
/// New keys start with this, so a secret scanner (and a person) can tell what they are.
const KEY_PREFIX: &str = "mgp_";

/// The HTTP routes and the right each needs. A route that is not here is refused when the server has keys: add every
/// new route here (a query: read; anything that changes data: write).
const ROUTES: &[(&str, &str, Right)] = &[
    ("POST", "/v1/traces", Right::Write),
    // The OTLP/HTTP path of the Langfuse SDK (ANU-98): the same handler as /v1/traces.
    ("POST", LANGFUSE_TRACES, Right::Write),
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
    // Run diff (ANU-110): two traces lined up; a read.
    ("POST", "/v1/traces/diff", Right::Read),
    // "Why?" (ANU-135): two groups of runs compared; a read.
    ("POST", "/v1/traces/why", Right::Read),
    // Trace contracts (ANU-152): a read of the committed traces.
    ("POST", "/v1/contracts/check", Right::Read),
    ("POST", "/v1/contracts/verify", Right::Read),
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
    // The OpenAPI document (`openapi.rs`, D419): the right of `/v1/version`, a key of any tenant.
    ("GET", "/v1/openapi.json", Right::Read),
    // MCP (`mcp.rs`): read-only tools over the query API. With `--public-url`, also an MCP login token (`oauth.rs`).
    ("POST", "/mcp", Right::Read),
    // The MCP browser login (`oauth.rs`, ANU-116): public, served only with `--public-url`. Its own rules: the
    // metadata, the registration of an app and the consent page need no key; `/oauth/token` and `/oauth/revoke` take
    // a code or a token of the flow.
    ("GET", "/.well-known/oauth-protected-resource", Right::Public),
    ("GET", "/.well-known/oauth-protected-resource/mcp", Right::Public),
    ("GET", "/.well-known/oauth-authorization-server", Right::Public),
    ("POST", "/oauth/register", Right::Public),
    ("GET", "/oauth/authorize", Right::Public),
    ("POST", "/oauth/authorize", Right::Public),
    ("POST", "/oauth/token", Right::Public),
    ("POST", "/oauth/revoke", Right::Public),
];

/// Whether a route writes (`Some(true)`), reads or is public (`Some(false)`), or is not there (`None`): a route of
/// `ROUTES`, or one of the program that embeds the server (`Server::with_route`). `method` is upper case, `path` the
/// route's pattern (`MatchedPath`).
pub(crate) fn writes(srv: &Server, method: &str, path: &str) -> Option<bool> {
    right_of(srv, method, path).map(|r| r == Right::Write)
}

/// The right of a route: from `ROUTES`, else from the routes of the program that embeds the server (`with_route`).
/// No path is in both (`with_route` refuses a path of `ROUTES`).
fn right_of(srv: &Server, method: &str, path: &str) -> Option<Right> {
    ROUTES.iter().find(|(m, p, _)| *m == method && *p == path).map(|(_, _, r)| *r).or_else(|| srv.extra.iter().find(|e| e.method == method && e.path == path).map(|e| Right::from(e.access)))
}

/// The methods of a known path, for the `Allow` of a 405 (`HEAD` with each `GET`). Empty: no route has this path.
fn methods_of(srv: &Server, path: &str) -> Vec<&'static str> {
    let open = ROUTES.iter().filter(|(_, p, _)| *p == path).map(|(m, _, _)| *m);
    let embedded = srv.extra.iter().filter(|e| e.path == path).map(|e| e.method);
    open.chain(embedded).flat_map(|m| if m == "GET" { vec!["GET", "HEAD"] } else { vec![m] }).collect()
}

/// What a request needs on an HTTP route (`Server::with_route`, `route_access`). A later version can have one more:
/// a `match` sends a kind it does not know to the writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Access {
    /// No key, as `/healthz` and the MCP login. The host check and the cross-site rule still apply.
    Public,
    /// With keys, a key with the `read` right.
    Read,
    /// With keys, a key with the `write` right.
    Write,
}

impl From<Right> for Access {
    fn from(r: Right) -> Access {
        match r {
            Right::Public => Access::Public,
            Right::Read => Access::Read,
            Right::Write => Access::Write,
        }
    }
}

impl From<Access> for Right {
    fn from(a: Access) -> Right {
        match a {
            Access::Public => Right::Public,
            Access::Read => Right::Read,
            Access::Write => Right::Write,
        }
    }
}

/// The patterns of `ROUTES`, each once, in the router of axum's own path matcher (`matchit`, the version axum 0.8
/// pins): `route_access` finds the pattern of a raw path exactly as `Server::http` does.
static MATCHER: std::sync::LazyLock<matchit::Router<&'static str>> = std::sync::LazyLock::new(|| {
    let mut m = matchit::Router::new();
    for path in open_paths().collect::<HashSet<_>>() {
        m.insert(path, path).expect("the patterns of ROUTES are routes of the server's router");
    }
    m
});

/// The access of the open HTTP route that `method` and `path` reach: `Some(Write)` for a route of the server's
/// table (`ROUTES`) with the write right, `Some(Read)` or `Some(Public)` likewise, and `None` when the path reaches
/// no route of that table, or reaches one that does not take this method (`/healthz`, `/metrics`, the viewer's
/// files, unknown paths, routes of `Server::with_route`). `path` is the raw path of the request
/// (`/v1/traces/4bf9.../spans`); what follows a `?` does not count. The rules of the server's router (axum 0.8): a `{name}` is one segment, a fixed
/// segment wins over a `{name}` (`/v1/traces/find` is not `/v1/traces/{id}`), `HEAD` is `GET`, and no slash is added
/// or taken off at the end. An empty segment is a `{name}` in the middle of a path (`/v1/traces//spans`) and not at
/// its end (`/v1/traces/`): that is what axum does, so a write is a write here too. From the table alone: `/mcp` and
/// the MCP login are named whether or not this server serves them (`with_mcp`, `with_oauth`).
///
/// For a program in front of the server, such as a standby that sends writes on to the writer and answers reads
/// itself: a new write route of the server is a write here with no change in that program.
pub fn route_access(method: &axum::http::Method, path: &str) -> Option<Access> {
    let method = if *method == Method::HEAD { "GET" } else { method.as_str() };
    let path = path.split('?').next()?; // a raw path has no `?`, so this is the query of a whole request target
    let pattern = *MATCHER.at(path).ok()?.value;
    ROUTES.iter().find(|(m, p, _)| *m == method && *p == pattern).map(|(_, _, r)| Access::from(*r))
}

/// Whether a route with the pattern `own` would take request paths of a route of `ROUTES` (`with_route` refuses it:
/// the open route would lose them, and `route_access` would still name the open one).
pub(crate) fn takes_an_open_path(own: &str) -> bool {
    ROUTES.iter().any(|(_, open, _)| takes(own, open))
}

/// Whether the router gives `own` a path that `open` matches too. Where both match, a fixed segment wins over a
/// `{name}` and a `{name}` over a `{*rest}`, from the left: `own` takes the path when it has the fixed segment at
/// the first difference (`/v1/traces/mine/{x}` takes `/v1/traces/mine/spans` from `/v1/traces/{id}/spans`), and
/// `/v1/{x}` takes nothing from `/v1/search`. The same shape (`{id}`, `{trace}`) counts: the router holds one of them.
fn takes(own: &str, open: &str) -> bool {
    let is_name = |s: &str| s.starts_with('{') && !s.starts_with("{{");
    let (mut own, mut open) = (own.split('/').peekable(), open.split('/'));
    let mut fixed = false;
    loop {
        match (own.next(), open.next()) {
            (None, None) => return true,
            (Some(a), Some(_)) if a.starts_with("{*") => return fixed,
            (Some(a), Some(b)) => match (is_name(a), is_name(b)) {
                (false, false) if a != b => return false,
                (false, true) if a.is_empty() && own.peek().is_none() => return false, // `/v1/traces/`: not `{id}`
                (false, true) => fixed = true,
                (true, false) if !fixed => return false,
                _ => {}
            },
            _ => return false,
        }
    }
}

/// The patterns of `ROUTES` (one with two methods comes twice).
pub(crate) fn open_paths() -> impl Iterator<Item = &'static str> {
    ROUTES.iter().map(|(_, p, _)| *p)
}

/// Every route of `ROUTES`: method, pattern, and its right: `read`, `write` or `public` (the OpenAPI drift test,
/// `openapi.rs`).
#[cfg(test)]
pub(crate) fn routes() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    ROUTES.iter().map(|(m, p, r)| {
        (*m, *p, match r {
            Right::Read => "read",
            Right::Write => "write",
            Right::Public => "public",
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Right {
    Read,
    Write,
    /// A route of `ROUTES` that needs no key (the MCP login, `oauth.rs`). Never a right of a key line.
    #[serde(skip_deserializing)]
    Public,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(default = "default_tenant")]
    tenant: String,
    rights: Vec<Right>,
    sha256: String,
    /// The end of the key (ANU-104): a date or an RFC 3339 time. None: no end.
    #[serde(default)]
    expires: Option<String>,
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
    /// From this time on (Unix ms) the key is refused. None: never.
    expires: Option<i64>,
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
    /// header, if sent) names that same tenant. No key, an unknown one or an expired one: 401. The right is missing,
    /// or the header names another tenant: 403. Error messages never hold the key. `basic`: the route also takes the
    /// key as the password of `Authorization: Basic` (the OTLP trace routes, module doc).
    pub(crate) fn check(&self, authorization: Option<&[u8]>, tenant: Option<&[u8]>, write: bool, basic: bool) -> Result<String, Failure> {
        self.check_at(authorization, tenant, write, basic, now_ms())
    }

    fn check_at(&self, authorization: Option<&[u8]>, tenant: Option<&[u8]>, write: bool, basic: bool, now: i64) -> Result<String, Failure> {
        let unauthorized = |m: &str| (StatusCode::UNAUTHORIZED, m.to_string());
        let key = authorization.ok_or_else(|| unauthorized("an API key is required: Authorization: Bearer <key>"))?;
        let key = presented_key(key, basic).ok_or_else(|| unauthorized(if basic { "Authorization must be: Bearer <key> (or Basic, with the key as the password)" } else { "Authorization must be: Bearer <key>" }))?;
        let hash = sha256_hex(&key);
        let keys = self.keys.read().unwrap();
        // Every key is compared, each in constant time: how long this takes says nothing about how close a guess was.
        let mut found = None;
        for k in keys.iter() {
            if same(k.hash.as_bytes(), hash.as_bytes()) {
                found = Some(k);
            }
        }
        let k = found.ok_or_else(|| unauthorized("unknown API key"))?;
        if let Some(end) = k.expires.filter(|end| now >= *end) {
            // The time comes from the key file, never from the request (D262).
            return Err(unauthorized(&format!("this API key expired at {}: make a new key (magpie-server keygen) and put its line in the key file", crate::import::iso(end))));
        }
        if !(if write { k.write } else { k.read }) {
            return Err((StatusCode::FORBIDDEN, format!("this API key may not {}", if write { "write" } else { "read" })));
        }
        if let Some(t) = tenant.filter(|t| *t != k.tenant.as_bytes()) {
            let _ = t; // never quoted (D262)
            return Err((StatusCode::FORBIDDEN, format!("{TENANT_HEADER} is not the tenant of this API key")));
        }
        Ok(k.tenant.clone())
    }

    /// The tenant of the key whose SHA-256 is `hash`, if that key is in the file now, has not ended and has the `read`
    /// right (the approver of an MCP login, `oauth.rs`). Every key is compared, each in constant time.
    pub(crate) fn read_tenant_of_hash(&self, hash: &str) -> Option<String> {
        let now = now_ms();
        let keys = self.keys.read().unwrap();
        let mut found = None;
        for k in keys.iter() {
            if same(k.hash.as_bytes(), hash.as_bytes()) {
                found = Some(k);
            }
        }
        found.filter(|k| k.read && k.expires.is_none_or(|end| now < end)).map(|k| k.tenant.clone())
    }

    /// The keys whose end has passed at `now` (for the log line of a reload).
    pub fn expired(&self) -> usize {
        let now = now_ms();
        self.keys.read().unwrap().iter().filter(|k| k.expires.is_some_and(|e| now >= e)).count()
    }
}

/// The warning of a server that anyone on the network can use (ANU-104): no API keys, and a port that is not on a
/// loopback address (`0.0.0.0`, `::`, a LAN address). Anyone who reaches it can read every prompt and write traces.
/// `trusted_header`: `--auth trusted-header`, where the caller names its tenant. None: keys, or loopback only.
pub fn open_warning(addrs: &[std::net::SocketAddr], keys: bool, trusted_header: bool) -> Option<String> {
    let open: Vec<String> = addrs.iter().filter(|a| !a.ip().is_loopback()).map(|a| a.to_string()).collect();
    if keys || open.is_empty() {
        return None;
    }
    let who = if trusted_header { "no API keys, and x-magpie-tenant is trusted" } else { "no API keys" };
    Some(format!(
        "WARNING: {who}, and the server listens on {} (not only this computer): anyone who can reach it can read every prompt and write traces. Fix: start with --auth keys --keys-file keys.jsonl (`magpie-server keygen --rights read,write --keys-file keys.jsonl` makes a key), or listen on 127.0.0.1 behind a proxy that authenticates.",
        open.join(" and ")
    ))
}

/// The key of an `Authorization` value: `Bearer <key>`, or with `basic` also `Basic base64(<user>:<key>)` (the
/// password; the user name is not used). None: neither form, or an empty key.
fn presented_key(value: &[u8], basic: bool) -> Option<String> {
    let (scheme, rest) = std::str::from_utf8(value).ok()?.trim().split_once(' ')?;
    let rest = rest.trim();
    if scheme.eq_ignore_ascii_case("bearer") {
        return (!rest.is_empty()).then(|| rest.to_owned());
    }
    if !(basic && scheme.eq_ignore_ascii_case("basic")) {
        return None;
    }
    let decoded = base64_standard(rest)?;
    let text = String::from_utf8(decoded).ok()?;
    let (_, key) = text.split_once(':')?;
    (!key.is_empty()).then(|| key.to_owned())
}

/// Standard base64 (RFC 4648, `+/`, `=` padding optional). None: any other character.
fn base64_standard(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The end of a key, as Unix ms: `YYYY-MM-DD` (00:00 UTC of that day) or RFC 3339 (`2027-01-31T18:00:00Z`,
/// `2027-01-31T18:00:00+05:30`, with or without a fraction of a second).
pub fn parse_end(s: &str) -> Result<i64, String> {
    let bad = || format!("expires {s:?}: give a date (2027-01-31) or an RFC 3339 time (2027-01-31T18:00:00Z)");
    let num = |t: &str| -> Result<i64, String> { if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) { t.parse().map_err(|_| bad()) } else { Err(bad()) } };
    let (date, time) = match s.split_once(['T', 't']) {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut d = date.split('-');
    let (y, m, day) = (num(d.next().ok_or_else(bad)?)?, num(d.next().ok_or_else(bad)?)?, num(d.next().ok_or_else(bad)?)?);
    if d.next().is_some() || date.len() != 10 || !(1..=12).contains(&m) || day < 1 || day > days_in_month(y, m) {
        return Err(bad());
    }
    let mut ms = days_from_civil(y, m, day) * 86_400_000;
    if let Some(t) = time {
        let (clock, offset) = if let Some(c) = t.strip_suffix(['Z', 'z']) {
            (c, 0)
        } else {
            let at = t.rfind(['+', '-']).ok_or_else(bad)?;
            let (c, o) = t.split_at(at);
            let sign = if o.starts_with('-') { -1 } else { 1 };
            let (oh, om) = o[1..].split_once(':').ok_or_else(bad)?;
            let (oh, om) = (num(oh)?, num(om)?);
            if oh > 23 || om > 59 || o.len() != 6 {
                return Err(bad());
            }
            (c, sign * (oh * 60 + om) * 60_000)
        };
        let (clock, frac) = clock.split_once('.').map_or((clock, None), |(c, f)| (c, Some(f)));
        let mut c = clock.split(':');
        let (h, mi, sec) = (num(c.next().ok_or_else(bad)?)?, num(c.next().ok_or_else(bad)?)?, num(c.next().ok_or_else(bad)?)?);
        if c.next().is_some() || clock.len() != 8 || h > 23 || mi > 59 || sec > 60 {
            return Err(bad());
        }
        let frac_ms = match frac {
            Some(f) => num(f).map(|_| f.bytes().chain(std::iter::repeat(b'0')).take(3).fold(0i64, |a, b| a * 10 + i64::from(b - b'0')))?,
            None => 0,
        };
        ms += (h * 3600 + mi * 60 + sec) * 1000 + frac_ms - offset;
    }
    Ok(ms)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a date of the proleptic Gregorian calendar (the inverse of `import::iso`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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
        let expires = l.expires.as_deref().map(parse_end).transpose().map_err(err)?;
        keys.push(Key { hash, tenant: l.tenant, read: l.rights.contains(&Right::Read), write: l.rights.contains(&Right::Write), expires });
    }
    Ok(keys)
}

/// A new key for `tenant` with `rights` (`read`, `write` or `read,write`). Returns the key, which is shown once and
/// stored nowhere, and its line for the key file.
pub fn new_key(tenant: &str, rights: &str) -> Result<(String, String), String> {
    new_key_until(tenant, rights, None)
}

/// `new_key` with an end (`expires`, read by `parse_end`), if given (ANU-104).
pub fn new_key_until(tenant: &str, rights: &str, expires: Option<&str>) -> Result<(String, String), String> {
    let expires = expires.map(|e| parse_end(e).map(crate::import::iso)).transpose()?;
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
    // The end is written as `import::iso` makes it: digits, `-`, `:`, `T` and `Z` only.
    let end = expires.map_or(String::new(), |e| format!(r#", "expires": "{e}""#));
    let line = format!(r#"{{"tenant": "{tenant}", "rights": [{rights}], "sha256": "{}"{end}}}"#, sha256_hex(&key));
    Ok((key, line))
}

/// Puts `line` (of `new_key_until`) at the end of the key file at `path` (`keygen --keys-file`, D590), which is made
/// with mode 0600 when it is not there. Every byte of the file stays (keys, comments), and so do its mode and its
/// owner: a server that runs as another user must still read it. A file that is not a key file is refused and stays as
/// it is. A crash leaves the old file or the new one, never a part: a temporary file next to it, synced, renamed.
pub fn add_line(path: &Path, line: &str) -> Result<(), String> {
    let at = |what: &str, e: &dyn std::fmt::Display| format!("{what} {}: {e}", path.display());
    // The file behind a link: a rename over the link would leave the server with the old file.
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.symlink_metadata().is_err() => path.to_owned(),
        Err(e) => return Err(at("cannot read", &e)),
    };
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder = std::fs::File::open(dir).map_err(|e| format!("cannot open the folder {}: {e}", dir.display()))?;
    // Two keygens at the same moment: the second one reads what the first one wrote. The lock is on the folder, as the
    // file itself is replaced. A file system with no locks: no lock, and only then two at once can lose a key.
    let _ = crate::oauth_book::flock(&folder);
    let old = match std::fs::metadata(&target) {
        Ok(m) if !m.is_file() => return Err(at("not a key file", &"it is not a file")),
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(at("cannot read", &e)),
    };
    let mut text = if old.is_some() { std::fs::read(&target).map_err(|e| at("cannot read", &e))? } else { Vec::new() };
    parse(&text, false).map_err(|e| format!("{} is not a key file of magpie-server, so nothing was changed: {e}", path.display()))?;
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend_from_slice(line.as_bytes());
    text.push(b'\n');
    parse(&text, false).map_err(|e| at("cannot add the key to", &e))?;
    let tmp = dir.join(format!(".{}.{}.tmp", target.file_name().and_then(|n| n.to_str()).unwrap_or("keys"), std::process::id()));
    let written = replace(&tmp, &target, &text, old.as_ref());
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(|e| at("cannot write", &e))?;
    // The rename survives a crash of the machine only when the folder is synced too. The key is in the file by now, so
    // a file system that cannot sync a folder is no error.
    let _ = folder.sync_all();
    Ok(())
}

/// `text` as the new content of `target`, through `tmp`; mode and owner of `old`, or 0600 for a new file.
fn replace(tmp: &Path, target: &Path, text: &[u8], old: Option<&std::fs::Metadata>) -> std::io::Result<()> {
    use std::io::Write;
    // A left-over of a run that was killed. Then a file of our own only: never through a link that another user of a
    // shared folder put there.
    let _ = std::fs::remove_file(tmp);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
        let mode = match old {
            Some(old) => {
                let new = f.metadata()?;
                if (new.uid(), new.gid()) != (old.uid(), old.gid()) {
                    // The owner first: it clears no bit that the mode sets after it.
                    fchown(&f, Some(old.uid()), Some(old.gid())).map_err(|e| std::io::Error::new(e.kind(), format!("cannot keep the owner of the file ({e}): run keygen as that user")))?;
                }
                old.mode() & 0o7777
            }
            None => 0o600,
        };
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = old;
    f.write_all(text)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, target)
}

pub(crate) fn sha256_hex(key: &str) -> String {
    hex(digest(&SHA256, key.as_bytes()).as_ref())
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Equal bytes, in a time that depends on the length only.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y))) == 0
}

/// HTTP middleware for a server with keys: checks the key and its right for the route, then sets `x-magpie-tenant`
/// to the key's tenant (or removes it, for a server with one store), so the handlers use the key's tenant.
pub(crate) async fn http(State(srv): State<Server>, mut req: Request, next: Next) -> Response {
    let method = if req.method() == Method::HEAD { "GET" } else { req.method().as_str() };
    let path = req.extensions().get::<MatchedPath>().map_or("", MatchedPath::as_str);
    let otlp = matches!(path, "/v1/traces" | "/v1/metrics" | "/v1/logs" | LANGFUSE_TRACES);
    // Basic (the key as the password) only where an OTLP SDK of another product sends it: the trace routes.
    let basic = matches!(path, "/v1/traces" | LANGFUSE_TRACES);
    // A route of `ROUTES`, or one of the program that embeds the server (`Server::with_route`) with its access.
    let res = match right_of(&srv, method, path) {
        // A known path with another method: the 405 of a server without keys (user review F5: it was a 500 that
        // named this file). No handler runs, and nothing about the key is told.
        // `GET /v1/traces` gets the same help as without keys (api.rs `traces_get`): it holds no data and tells
        // nothing about the key.
        None if method == "GET" && path == "/v1/traces" => return crate::api::traces_get().await,
        None => match methods_of(&srv, path) {
            allow if allow.is_empty() => Err((StatusCode::INTERNAL_SERVER_ERROR, format!("server bug: {method} {path} has no right in auth.rs ROUTES"))),
            allow => {
                let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
                resp.headers_mut().insert(header::ALLOW, HeaderValue::from_str(&allow.join(",")).expect("method names are ASCII"));
                return resp;
            }
        },
        // The MCP login (`oauth.rs`): no key; its handlers check what they take. A public route of the embedder too.
        Some(Right::Public) => Ok(None),
        Some(right) => {
            let h = req.headers();
            let (authorization, tenant) = (h.get(header::AUTHORIZATION).map(|v| v.as_bytes()), h.get(TENANT_HEADER).map(|v| v.as_bytes()));
            // An MCP login token (`mgpo_...`) works on `/mcp` only, and only with `--public-url`. On any other route it
            // is no key of the key file: 401 (D435).
            match (&srv.oauth, &srv.keys, path == crate::mcp::PATH, authorization.and_then(crate::oauth::access_token)) {
                (Some(o), Some(keys), true, Some(token)) => o.check_access(token, keys, tenant).map(|t| srv.login_tenant(t)),
                _ => srv.tenant(authorization, tenant, right == Right::Write, basic),
            }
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
                // `/mcp` with the MCP login on: where to log in (RFC 9728 §5.1); `invalid_token` when a credential was
                // sent and refused (RFC 6750 §3.1).
                let challenge = match &srv.oauth {
                    Some(o) if path == crate::mcp::PATH => o.challenge(req.headers().contains_key(header::AUTHORIZATION)),
                    _ => HeaderValue::from_static("Bearer"),
                };
                resp.headers_mut().insert(header::WWW_AUTHENTICATE, challenge);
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

    /// The end of a key (ANU-104): refused from its moment on, with a message that says so; a key with no end, as in
    /// the key files from before, never ends. Both sides of the moment are checked.
    #[test]
    fn a_key_is_refused_from_its_end_on() {
        let (old, old_line) = new_key("default", "read").unwrap();
        let (k, line) = new_key_until("default", "read", Some("2027-01-31")).unwrap();
        assert!(line.ends_with(r#", "expires": "2027-01-31T00:00:00Z"}"#), "{line}");
        let (k2, line2) = new_key_until("default", "write", Some("2027-01-31T18:30:00+05:30")).unwrap();
        assert!(line2.contains(r#""expires": "2027-01-31T13:00:00Z""#), "{line2}");
        let keys = Keys { path: "unused".into(), one_store: true, seen: Mutex::new(None), keys: RwLock::new(parse(format!("{old_line}\n{line}\n{line2}\n").as_bytes(), true).unwrap()) };
        let end = parse_end("2027-01-31").unwrap();
        let bearer = |k: &str| format!("Bearer {k}").into_bytes();
        assert_eq!(keys.check_at(Some(&bearer(&k)), None, false, false, end - 1), Ok(DEFAULT_TENANT.into()), "one ms before its end");
        let (code, m) = keys.check_at(Some(&bearer(&k)), None, false, false, end).unwrap_err();
        assert_eq!(code, StatusCode::UNAUTHORIZED, "at its end");
        assert!(m.contains("expired at 2027-01-31T00:00:00Z") && !m.contains(&k), "{m}");
        assert_eq!(keys.check_at(Some(&bearer(&k)), None, false, false, end + 86_400_000).unwrap_err().0, StatusCode::UNAUTHORIZED, "a day after");
        // An expired key is refused before its rights are looked at: a read key that writes is a 401 then, not a 403.
        assert_eq!(keys.check_at(Some(&bearer(&k)), None, true, false, end).unwrap_err().0, StatusCode::UNAUTHORIZED);
        assert_eq!(keys.check_at(Some(&bearer(&k2)), None, true, false, parse_end("2027-01-31T12:59:59.999Z").unwrap()), Ok(DEFAULT_TENANT.into()));
        assert!(keys.check_at(Some(&bearer(&k2)), None, true, false, parse_end("2027-01-31T13:00:00Z").unwrap()).is_err());
        // The key with no end, in any year.
        assert_eq!(keys.check_at(Some(&bearer(&old)), None, false, false, end * 2), Ok(DEFAULT_TENANT.into()));
        // A bad end is a bad line, and keygen refuses it.
        let h = "ab".repeat(32);
        for bad in ["2027-02-30", "2027-1-31", "31-01-2027", "2027-01-31T25:00:00Z", "2027-01-31T10:00:00", "tomorrow", ""] {
            let line = format!(r#"{{"rights": ["read"], "sha256": "{h}", "expires": "{bad}"}}"#);
            assert!(parse(line.as_bytes(), true).err().unwrap().contains("expires"), "{bad}");
            assert!(new_key_until("default", "read", Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_end_is_read_as_rfc_3339() {
        assert_eq!(parse_end("1970-01-01"), Ok(0));
        assert_eq!(parse_end("1970-01-02T00:00:00Z"), Ok(86_400_000));
        assert_eq!(parse_end("2000-02-29"), Ok(951_782_400_000));
        assert_eq!(parse_end("2026-12-10T10:00:00.250000+00:00"), Ok(parse_end("2026-12-10T10:00:00Z").unwrap() + 250));
        assert_eq!(parse_end("2026-12-10T10:00:00-02:00"), Ok(parse_end("2026-12-10T12:00:00Z").unwrap()));
        assert!(parse_end("2026-02-29").is_err() && parse_end("2026-12-10T10:00Z").is_err());
        for ms in [0, 951_782_400_000, 1_796_083_200_000, 4_102_444_800_000] {
            assert_eq!(parse_end(&crate::import::iso(ms)), Ok(ms), "{ms}");
        }
    }

    /// Basic (ANU-98): the password is checked exactly as a Bearer key, only where the route allows it; the user name
    /// is not used. Anything that is not standard base64 of `user:key` with a key is refused.
    #[test]
    fn basic_takes_the_key_as_the_password_only_where_allowed() {
        let (w, line) = new_key("acme", "write").unwrap();
        let (r, rline) = new_key("acme", "read").unwrap();
        let keys = Keys { path: "unused".into(), one_store: false, seen: Mutex::new(None), keys: RwLock::new(parse(format!("{line}\n{rline}").as_bytes(), false).unwrap()) };
        let b64 = |s: &str| {
            const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for c in s.as_bytes().chunks(3) {
                let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
                for i in 0..4 {
                    out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
                }
            }
            out
        };
        let basic = |user: &str, pass: &str| format!("Basic {}", b64(&format!("{user}:{pass}"))).into_bytes();
        assert_eq!(keys.check(Some(&basic("pk-lf-anything", &w)), None, true, true), Ok("acme".into()));
        assert_eq!(keys.check(Some(&basic("", &w)), None, true, true), Ok("acme".into()), "the user name is not used");
        assert_eq!(keys.check(Some(&basic("pk", &r)), None, true, true).unwrap_err().0, StatusCode::FORBIDDEN, "a read key may not write");
        assert_eq!(keys.check(Some(&basic("pk", &w)), None, true, false).unwrap_err().0, StatusCode::UNAUTHORIZED, "not on this route");
        assert_eq!(keys.check(Some(&basic(&w, "x")), None, true, true).unwrap_err().0, StatusCode::UNAUTHORIZED, "the key as the user name");
        assert_eq!(keys.check(Some(&basic("pk", "")), None, true, true).unwrap_err().0, StatusCode::UNAUTHORIZED, "no password");
        assert_eq!(keys.check(Some(&basic("pk", "mgp_00")), None, true, true).unwrap_err().0, StatusCode::UNAUTHORIZED, "an unknown key");
        let raw = |v: &str| keys.check(Some(v.as_bytes()), None, true, true).unwrap_err().0;
        assert_eq!(raw(&format!("Basic {w}")), StatusCode::UNAUTHORIZED, "the key not in base64");
        assert_eq!(raw(&format!("Basic {}", b64(&w))), StatusCode::UNAUTHORIZED, "no colon");
        assert_eq!(raw("Basic !!!!"), StatusCode::UNAUTHORIZED);
        assert_eq!(raw("Basic"), StatusCode::UNAUTHORIZED);
        // The tenant header must still name the key's tenant.
        assert_eq!(keys.check(Some(&basic("pk", &w)), Some(b"other"), true, true).unwrap_err().0, StatusCode::FORBIDDEN);
    }

    /// ANU-104: the warning of a server with no keys on an address that is not loopback, with its fix.
    #[test]
    fn a_server_open_to_the_network_with_no_keys_warns() {
        let a = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        assert_eq!(open_warning(&[a("127.0.0.1:4318"), a("[::1]:4317")], false, false), None);
        assert_eq!(open_warning(&[a("0.0.0.0:4318"), a("0.0.0.0:4317")], true, false), None, "keys");
        let w = open_warning(&[a("0.0.0.0:4318"), a("127.0.0.1:4317")], false, false).unwrap();
        assert!(w.starts_with("WARNING: no API keys, and the server listens on 0.0.0.0:4318 (") && w.contains("anyone who can reach it can read every prompt") && w.contains("Fix: start with --auth keys"), "{w}");
        let w = open_warning(&[a("192.168.1.20:4318"), a("[::]:4317")], false, true).unwrap();
        assert!(w.contains("x-magpie-tenant is trusted") && w.contains("192.168.1.20:4318 and [::]:4317"), "{w}");
    }

    /// A raw path that reaches `pattern`: each `{name}` filled with one segment.
    fn sample(pattern: &str) -> String {
        pattern.split('/').map(|seg| if seg.starts_with('{') { "4bf92f3577b34da6" } else { seg }).collect::<Vec<_>>().join("/")
    }

    fn method(m: &str) -> Method {
        Method::from_bytes(m.as_bytes()).unwrap()
    }

    /// The right of `method` on the route of `pattern`, from the table (`HEAD` is `GET`).
    fn right_in_table(method: &Method, pattern: &str) -> Option<Access> {
        let m = if *method == Method::HEAD { "GET" } else { method.as_str() };
        ROUTES.iter().find(|(rm, p, _)| *rm == m && *p == pattern).map(|(_, _, r)| Access::from(*r))
    }

    /// ANU-129 (H9): every route of `ROUTES` gives its right for a raw path of its pattern, and `HEAD` of a `GET` route
    /// the `GET` right; one segment more or less does not reach the route (it gives `None`, or the right of another
    /// route of the table that the longer or shorter path reaches); a fixed segment wins over a `{name}`.
    #[test]
    fn route_access_gives_the_right_of_every_route() {
        let mut nones = 0;
        for (m, pattern, right) in ROUTES {
            let path = sample(pattern);
            assert_eq!(route_access(&method(m), &path), Some(Access::from(*right)), "{m} {path}");
            if *m == "GET" {
                assert_eq!(route_access(&Method::HEAD, &path), Some(Access::from(*right)), "HEAD {path}");
            }
            let shorter = path.rsplit_once('/').map_or(String::new(), |(a, _)| a.to_string());
            for other in [format!("{path}/more"), shorter, format!("{path}/")] {
                let reached = MATCHER.at(&other).ok().map(|m| *m.value);
                assert_ne!(reached, Some(*pattern), "{other} reaches {pattern}");
                let want = reached.and_then(|p| right_in_table(&method(m), p));
                assert_eq!(route_access(&method(m), &other), want, "{m} {other}");
                nones += usize::from(want.is_none());
            }
        }
        assert!(nones > 2 * ROUTES.len(), "most longer and shorter paths reach no route: {nones}");
        for (m, path, want) in [
            ("GET", "/v1/traces/find", None), // the fixed `POST /v1/traces/find`, not `GET /v1/traces/{id}`
            ("POST", "/v1/traces/find", Some(Access::Read)),
            ("GET", "/v1/traces/abc", Some(Access::Read)),
            ("POST", "/v1/traces?x=1", Some(Access::Write)), // the query does not count: a write stays a write
            ("GET", "/v1/traces/abc?x=/y?z", Some(Access::Read)),
            ("GET", "/v1/traces/", None),
            ("GET", "/v1/traces//spans", Some(Access::Read)), // as axum: an empty `{id}` before another segment
            ("POST", "/v1/traces", Some(Access::Write)),
            ("GET", "/v1/traces", None),
            ("POST", "/v1/traces/", None), // no slash is taken off
            ("POST", "/V1/TRACES", None),
            ("POST", "/api/public/otel/v1/traces", Some(Access::Write)),
            ("POST", "/v1/traces/delete", Some(Access::Write)),
            ("POST", "/v1/purge", Some(Access::Write)),
            ("GET", "/v1/storage", Some(Access::Read)),
            ("HEAD", "/v1/storage", Some(Access::Read)),
            ("POST", "/oauth/token", Some(Access::Public)),
            ("GET", "/healthz", None),
            ("GET", "/metrics", None),
            ("GET", "/", None),
            ("GET", "/ui/index.js", None),
            ("GET", "/cluster/status", None),
            ("DELETE", "/v1/traces/abc", None),
            ("", "/v1/search", None),
        ] {
            let method = if m.is_empty() { Method::from_bytes(b"post").unwrap() } else { method(m) };
            assert_eq!(route_access(&method, path), want, "{method} {path}");
        }
    }

    /// ANU-129 (H9): `route_access` agrees with axum. A router built from the same table (every route answers its own
    /// pattern) answers each sample path and method with a pattern whose right is what `route_access` gives, or with
    /// no route (404, 405) where it gives `None`.
    #[tokio::test]
    async fn route_access_agrees_with_a_router_of_the_same_table() {
        use axum::extract::MatchedPath;
        use axum::routing::{on, MethodFilter};
        use tower::ServiceExt;
        let router = ROUTES.iter().fold(axum::Router::new(), |r, (m, p, _)| {
            r.route(p, on(MethodFilter::try_from(method(m)).unwrap(), |mp: MatchedPath| async move { mp.as_str().to_owned() }))
        });
        let ask = |m: Method, path: String| {
            let router = router.clone();
            async move {
                let resp = router.oneshot(Request::builder().method(m).uri(&path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let status = resp.status();
                (status, String::from_utf8(axum::body::to_bytes(resp.into_body(), 1 << 16).await.unwrap().to_vec()).unwrap())
            }
        };
        let mut paths = Vec::new();
        for (_, pattern, _) in ROUTES {
            let path = sample(pattern);
            let shorter = path.rsplit_once('/').map_or("/".to_string(), |(a, _)| if a.is_empty() { "/".to_string() } else { a.to_string() });
            paths.extend([format!("{path}/more"), shorter, format!("{path}/"), path.replace("4bf92f3577b34da6", "find"), path.replace("4bf92f3577b34da6", "")]);
            paths.push(path);
        }
        paths.extend(["/", "/healthz", "/v1", "/v1/", "/v1/traces/find/spans", "/v1/traces/stats/scores", "/v1/sessions/find/scores", "/v1/traces/a/spans/b/c", "/.well-known/oauth-protected-resource/mcp/x"].map(String::from));
        paths.sort();
        paths.dedup();
        let mut reached = 0;
        for path in &paths {
            for m in [Method::GET, Method::HEAD, Method::POST, Method::PUT, Method::DELETE] {
                let (status, body) = ask(m.clone(), path.clone()).await;
                let want = match status {
                    StatusCode::OK if m == Method::HEAD => right_in_table(&m, &ask(Method::GET, path.clone()).await.1),
                    StatusCode::OK => right_in_table(&m, &body),
                    StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => None,
                    other => panic!("{m} {path}: the router answered {other}"),
                };
                assert!(status != StatusCode::OK || want.is_some(), "{m} {path}: the router reached {body}, which is not in the table");
                assert_eq!(route_access(&m, path), want, "{m} {path}: the router answered {status} {body}");
                reached += usize::from(want.is_some());
            }
        }
        // Each route's own sample reaches that route in the router.
        for (m, pattern, _) in ROUTES {
            assert_eq!(ask(method(m), sample(pattern)).await, (StatusCode::OK, pattern.to_string()), "{m} {pattern}");
        }
        assert!(reached >= ROUTES.len(), "{reached} of {} samples reached a route", paths.len() * 5);
    }

    /// ANU-129 (H9): `with_route` refuses a pattern that would take requests from an open route, and only those: with
    /// each pattern it takes in a real router next to the table, every open route still gets its own paths (also
    /// one whose `{name}` is the fixed word of the new pattern), and each refused one takes one of them.
    #[tokio::test]
    async fn a_route_of_the_program_takes_no_path_of_an_open_route() {
        use axum::extract::MatchedPath;
        use axum::routing::any;
        use tower::ServiceExt;
        let reached = |own: &'static str, path: String| async move {
            let h = || any(|mp: MatchedPath| async move { mp.as_str().to_owned() });
            let router = open_paths().chain([own]).collect::<HashSet<_>>().into_iter().fold(axum::Router::new(), |r, p| r.route(p, h()));
            let resp = router.oneshot(Request::get(&path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            String::from_utf8(axum::body::to_bytes(resp.into_body(), 1 << 16).await.unwrap().to_vec()).unwrap()
        };
        // The paths of every open route, its `{name}`s filled with a plain id, and with the words used below.
        let samples = || ROUTES.iter().flat_map(|(_, p, _)| ["4bf9", "mine", "find", "notes"].map(|id| p.split('/').map(|seg| if seg.starts_with('{') { id } else { seg }).collect::<Vec<_>>().join("/")));
        for own in ["/cluster/status", "/v1/{x}", "/v1/{x}/{y}", "/v1/traces/{trace}/notes", "/v1/traces/mine/notes", "/v1/traces/mine/spans/4bf9/raw", "/v1/cluster", "/{*rest}", "/v1/{*rest}", "/v1/traces/", "/{x}/traces"] {
            assert!(!takes_an_open_path(own), "{own} was refused");
            for path in samples() {
                let want = *MATCHER.at(&path).unwrap().value;
                assert_eq!(reached(own, path.clone()).await, want, "{own} next to the open routes: {path}");
            }
        }
        for (own, taken) in [("/v1/traces/mine", "/v1/traces/mine"), ("/v1/traces/mine/{x}", "/v1/traces/mine/spans"), ("/v1/traces/{t}/spans/mine", "/v1/traces/4bf9/spans/mine"), ("/v1/sessions/mine/{*rest}", "/v1/sessions/mine/scores"), ("/v1/traces//{x}", "/v1/traces//spans")] {
            assert!(takes_an_open_path(own), "{own} was not refused");
            assert!(MATCHER.at(taken).is_ok(), "{taken} is a path of an open route");
            assert_eq!(reached(own, taken.into()).await, own, "{own} takes {taken}");
        }
        for same_shape in ["/v1/traces/{trace}", "/v1/traces/{a}/spans/{b}", "/v1/search"] {
            assert!(takes_an_open_path(same_shape), "{same_shape}");
        }
    }

    #[test]
    fn same_compares_all_bytes() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd") && !same(b"xbc", b"abc") && !same(b"ab", b"abc"));
    }
}
