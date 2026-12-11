//! Opt-in CORS (`--cors-origin`, D-NEW-3 to D-NEW-6): a browser app on another origin (a company's own dashboard)
//! may call the HTTP API. Off by default: with no `--cors-origin` this layer is not on the router at all, so no
//! answer has a CORS header, and a page of another site cannot read an answer or send a write (D260), as before.
//!
//! The rules:
//! - Only exact origins (`scheme://host[:port]`, `http` or `https`), compared with the `Origin` header the browser
//!   sends. No `*`, no pattern (`https://*.example.com`), never `Origin: null` (a sandboxed frame, a file).
//! - A preflight (`OPTIONS` with `Access-Control-Request-Method`) of an allowed origin is answered here, before the
//!   key check and before any handler: the browser sends no key in a preflight. A preflight of any other origin
//!   goes on as before (a `405`), so the browser refuses the request.
//! - `Access-Control-Allow-Credentials` is never sent: a key is sent by the page's own code (`Authorization:
//!   Bearer`). A browser then never adds what it keeps by itself (cookies, a Basic password) to the request.
//! - An allowed origin passes the cross-site rule of D260 (`same_site`): with keys, the key decides what the
//!   request may do. With no keys (only with `--cors-allow-no-keys`) it may only read: a route with the `write`
//!   right of `auth::ROUTES` keeps the `403 CROSS_SITE`.
//! - `Vary: Origin` on every answer while the flag is on: an answer differs by origin, so a cache must not give the
//!   answer for one origin to another.

use std::sync::Arc;

use axum::extract::{MatchedPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::Server;

/// The request headers a page may send: the key, the JSON type, the tenant header (with keys it must name the key's
/// tenant or be left out, `auth.rs`).
const ALLOW_HEADERS: &str = "authorization, content-type, x-magpie-tenant";
/// Every method of the API (`HEAD` with `GET`).
const ALLOW_METHODS: &str = "GET, HEAD, POST";
/// Answer headers a page may read besides the safe ones (`Content-Type`, `Content-Length`, ...): when to send again
/// (429, 503), what a 401 asks for, the methods of a 405.
const EXPOSE_HEADERS: &str = "retry-after, www-authenticate, allow";
/// How long a browser may keep a preflight answer: 10 minutes. An origin taken off the list stops working for new
/// pages at once and for an open page within this time. (Chrome keeps one at most 2 hours, Firefox 24.)
const MAX_AGE: &str = "600";

/// The origins of `--cors-origin`, and whether the server has no keys (`--cors-allow-no-keys`: read-only then).
#[derive(Clone, Debug)]
pub struct Cors {
    origins: Arc<Vec<String>>,
    read_only: bool,
}

/// Put in a request by `http` when its `Origin` is allowed for this request: `same_site` lets it pass (D260).
#[derive(Clone, Copy)]
pub(crate) struct Allowed;

impl Cors {
    /// `origins`: as given to `--cors-origin` (each is checked by `origin`). `keys`: the server has API keys; with
    /// none, an allowed origin may only read.
    pub fn new(origins: &[String], keys: bool) -> Result<Cors, String> {
        let mut list = Vec::new();
        for o in origins {
            let o = origin(o)?;
            if !list.contains(&o) {
                list.push(o);
            }
        }
        if list.is_empty() {
            return Err("--cors-origin needs an origin, such as https://dashboard.example.com".into());
        }
        Ok(Cors { origins: Arc::new(list), read_only: !keys })
    }

    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// The `Origin` of a request, if it is on the list.
    fn allowed<'a>(&self, h: &'a HeaderMap) -> Option<&'a HeaderValue> {
        let o = h.get(header::ORIGIN)?;
        let text = o.to_str().ok()?;
        self.origins.iter().any(|a| a.eq_ignore_ascii_case(text)).then_some(o)
    }
}

/// One origin of `--cors-origin`, as a browser writes it in `Origin`: `http` or `https`, the host in lower case, the
/// port only when it is not the scheme's default. One `/` at the end is taken off; anything else (a path, a query,
/// a user, `*`) is an error that says what to give.
pub fn origin(s: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("--cors-origin {s:?}: {why}. Give an exact origin: scheme, host and port, such as https://dashboard.example.com or http://localhost:5173"));
    let t = s.trim();
    if t == "*" || t.contains('*') {
        return bad("a wildcard would let a page of any matching site read the API");
    }
    if t.eq_ignore_ascii_case("null") {
        return bad("the origin null is a sandboxed frame or a file, which any page can make");
    }
    let lower = t.to_ascii_lowercase();
    let (scheme, rest) = match lower.split_once("://") {
        Some((sc @ ("http" | "https"), rest)) => (sc, rest),
        _ => return bad("it must start with http:// or https://"),
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.contains(['/', '?', '#', '@', ' ', '\\']) {
        return bad("an origin has no path, query, user or space");
    }
    let (host, port) = match rest.strip_prefix('[') {
        Some(v6) => {
            let Some((h, after)) = v6.split_once(']') else { return bad("an IPv6 address needs its closing ]") };
            if h.parse::<std::net::Ipv6Addr>().is_err() {
                return bad("not an IPv6 address");
            }
            (format!("[{h}]"), after.strip_prefix(':'))
        }
        None => match rest.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (rest.to_string(), None),
        },
    };
    if host.is_empty() || host.ends_with('.') || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':')) {
        return bad("not a host name or an IP address");
    }
    let port = match port {
        None => None,
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n > 0 && !p.starts_with('0') => Some(n),
            _ => return bad("the port must be a number from 1 to 65535"),
        },
    };
    let default = if scheme == "https" { 443 } else { 80 };
    Ok(match port {
        Some(p) if p != default => format!("{scheme}://{host}:{p}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// The layer (on the whole router, inside the host check and outside `same_site` and the key check).
pub(crate) async fn http(State(srv): State<Server>, mut req: Request, next: Next) -> Response {
    let Some(cors) = srv.cors.clone() else { return next.run(req).await };
    let allowed = cors.allowed(req.headers()).cloned();
    let Some(origin) = allowed else {
        let mut resp = next.run(req).await;
        vary(resp.headers_mut(), false);
        return resp;
    };
    if req.method() == Method::OPTIONS && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD) {
        return preflight(&origin, req.headers());
    }
    // With keys the key decides; with none, only a route that reads (`auth::ROUTES`; a GET passes `same_site` anyway).
    let pass = !cors.read_only || {
        let method = if req.method() == Method::HEAD { "GET" } else { req.method().as_str() };
        let path = req.extensions().get::<MatchedPath>().map_or("", MatchedPath::as_str);
        crate::auth::writes(method, path) == Some(false)
    };
    if pass {
        req.extensions_mut().insert(Allowed);
    }
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    h.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(EXPOSE_HEADERS));
    vary(h, false);
    resp
}

/// `204` with what the browser asked about, for an allowed origin. The headers it may send are a fixed list: a
/// request that asks for another one fails in the browser. `Access-Control-Allow-Private-Network` answers the
/// preflight of Chrome's paused Private Network Access when a browser still sends it (Local Network Access, which
/// replaced it, asks the user and needs no answer from the server).
fn preflight(origin: &HeaderValue, req: &HeaderMap) -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    let h = resp.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static(ALLOW_METHODS));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static(ALLOW_HEADERS));
    h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(MAX_AGE));
    if req.get("access-control-request-private-network").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"true")) {
        h.insert("access-control-allow-private-network", HeaderValue::from_static("true"));
    }
    vary(h, true);
    resp
}

/// `Vary: Origin` (and, on a preflight, the two request headers it read), added to what the answer has.
fn vary(h: &mut HeaderMap, preflight: bool) {
    let v = if preflight { "origin, access-control-request-method, access-control-request-headers" } else { "origin" };
    h.append(header::VARY, HeaderValue::from_static(v));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_exact_and_written_as_a_browser_writes_them() {
        for (given, want) in [
            ("https://dash.example.com", "https://dash.example.com"),
            ("https://Dash.Example.com/", "https://dash.example.com"),
            ("HTTPS://dash.example.com:443", "https://dash.example.com"),
            ("http://localhost:80", "http://localhost"),
            ("http://localhost:5173", "http://localhost:5173"),
            ("https://dash.example.com:8443", "https://dash.example.com:8443"),
            ("http://127.0.0.1:3000", "http://127.0.0.1:3000"),
            ("http://[::1]:3000", "http://[::1]:3000"),
            (" https://a-b.example ", "https://a-b.example"),
        ] {
            assert_eq!(origin(given).as_deref(), Ok(want), "{given}");
        }
        for bad in [
            "*",
            "https://*.example.com",
            "null",
            "dash.example.com",
            "ftp://dash.example.com",
            "https://dash.example.com/app",
            "https://dash.example.com?x=1",
            "https://user@dash.example.com",
            "https://",
            "https://dash.example.com:0",
            "https://dash.example.com:65536",
            "https://dash.example.com:08",
            "https://dash.example.com:x",
            "http://[::1",
            "http://[nope]:1",
            "https://dash.example.com.",
            "https://exa mple.com",
        ] {
            let e = origin(bad).unwrap_err();
            assert!(e.contains("Give an exact origin"), "{bad}: {e}");
        }
        assert!(Cors::new(&[], true).is_err());
        let c = Cors::new(&["https://a.example".into(), "https://A.example/".into(), "http://localhost:5173".into()], true).unwrap();
        assert_eq!(c.origins(), ["https://a.example", "http://localhost:5173"]);
    }
}
