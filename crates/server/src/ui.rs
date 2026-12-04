//! The read-only web viewer (D-ui-1, D-ui-2; replaces the plain files of D230): a React app in `web/viewer/`, built
//! with Vite into `crates/server/viewer/` (committed, so `cargo build` needs no Node) and put into the binary by
//! `build.rs`. Served at `/` (the page) and `/ui/*` (its scripts, styles and fonts). Works offline: no file from
//! another origin. Text files are also kept as Brotli and gzip copies and sent so when the request takes them (D-ui-8).
//!
//! The files hold no data, so they are public, as `/healthz` is. The page gets every value from the JSON query API
//! (`/v1/...`), and that keeps its own auth rules (`auth.rs`): with `--auth keys` the page asks for a key and sends
//! it as `Authorization: Bearer`. Every value from the API goes into the page as text (React text nodes; no
//! `dangerouslySetInnerHTML`, checked by `web/viewer/src/security.test.ts`), and the Content-Security-Policy below
//! lets no other script run: no inline script, no eval, no other origin, no frame, and Trusted Types on, so a
//! string can never reach an HTML sink of the DOM.

use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

/// One file of the built viewer, with its compressed copies when the build made them (D-ui-8: text files, when the
/// copy is smaller).
pub struct File {
    pub path: &'static str,
    pub mime: &'static str,
    pub body: &'static [u8],
    /// Brotli (quality 11).
    pub br: Option<&'static [u8]>,
    /// gzip (level 9).
    pub gzip: Option<&'static [u8]>,
}

include!(concat!(env!("OUT_DIR"), "/viewer_files.rs"));

/// The content coding of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    Identity,
    Gzip,
    Br,
}

/// The weight (q) that the Accept-Encoding headers of a request give a coding: its own entry, else the entry `*`,
/// else 0. Names without case; `x-gzip` is `gzip`; a q that is not a number from 0 to 1 makes its entry count 0.
fn weight(h: &HeaderMap, coding: &str) -> f32 {
    let (mut own, mut any) = (None, None);
    for value in h.get_all(header::ACCEPT_ENCODING) {
        let Ok(value) = value.to_str() else { continue };
        for entry in value.split(',') {
            let mut parts = entry.split(';');
            let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let mut q = 1.0f32;
            for p in parts {
                if let Some((k, v)) = p.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("q") {
                        q = v.trim().parse::<f32>().ok().filter(|q| (0.0..=1.0).contains(q)).unwrap_or(0.0);
                    }
                }
            }
            let name = if name == "x-gzip" { "gzip".to_string() } else { name };
            if name == coding {
                own = Some(own.map_or(q, |o: f32| o.max(q)));
            } else if name == "*" {
                any = Some(any.map_or(q, |a: f32| a.max(q)));
            }
        }
    }
    own.or(any).unwrap_or(0.0)
}

/// The coding to send a file in: Brotli or gzip when the file has that copy and the request takes it (the higher
/// weight; Brotli on a tie), else the file as it is. A request with no Accept-Encoding gets the file as it is.
pub fn coding(h: &HeaderMap, f: &File) -> Coding {
    let br = if f.br.is_some() { weight(h, "br") } else { 0.0 };
    let gzip = if f.gzip.is_some() { weight(h, "gzip") } else { 0.0 };
    if br > 0.0 && br >= gzip {
        Coding::Br
    } else if gzip > 0.0 {
        Coding::Gzip
    } else {
        Coding::Identity
    }
}

/// The answer for a file: its bytes in the chosen coding, its type, its cache rule, and `Vary: Accept-Encoding` when
/// the file has a compressed copy (a cache must not give a Brotli answer to a client that did not ask for it).
fn answer(f: &'static File, h: &HeaderMap) -> Response {
    let (body, encoding) = match coding(h, f) {
        Coding::Br => (f.br.unwrap_or(f.body), Some("br")),
        Coding::Gzip => (f.gzip.unwrap_or(f.body), Some("gzip")),
        Coding::Identity => (f.body, None),
    };
    let mut res = body.into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(f.mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control(f.path)));
    if let Some(e) = encoding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(e));
    }
    if f.br.is_some() || f.gzip.is_some() {
        headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    }
    res
}

/// The Content-Security-Policy of every answer of the viewer.
pub const CSP: &str =
    "default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'";

/// Files under this path have the hash of their content in their name (Vite): a browser may keep them.
pub const HASHED: &str = "/ui/a/";

const HEADERS: [(HeaderName, &str); 4] = [
    (header::CONTENT_SECURITY_POLICY, CSP),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::X_FRAME_OPTIONS, "DENY"), // for browsers that do not read frame-ancestors
    (header::REFERRER_POLICY, "no-referrer"),
];

/// The cache rule of a path: a hashed file never changes; the page and the other files are checked every time,
/// so a new binary serves its new page at once.
pub fn cache_control(path: &str) -> &'static str {
    if path.starts_with(HASHED) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// The files, and a 404 for every path that no route of the server has (the server's fallback once this router is
/// merged). The header layer goes over all of it, so the router's own answers have the headers too: a 405 for a
/// method a file does not take, and the 404.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    FILES
        .iter()
        .fold(Router::new(), |r, f: &'static File| r.route(f.path, get(move |h: HeaderMap| async move { answer(f, &h) })))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::map_response(secure))
}

async fn secure(mut res: Response) -> Response {
    for (name, value) in HEADERS {
        res.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    // An answer the router made itself (404, 405): not kept either.
    res.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-cache"));
    res
}
