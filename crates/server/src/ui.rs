//! The read-only web viewer (D-ui-1, D-ui-2; replaces the plain files of D230): a React app in `web/viewer/`, built
//! with Vite into `crates/server/viewer/` (committed, so `cargo build` needs no Node) and put into the binary by
//! `build.rs`. Served at `/` (the page) and `/ui/*` (its scripts, styles and fonts). Works offline: no file from
//! another origin.
//!
//! The files hold no data, so they are public, as `/healthz` is. The page gets every value from the JSON query API
//! (`/v1/...`), and that keeps its own auth rules (`auth.rs`): with `--auth keys` the page asks for a key and sends
//! it as `Authorization: Bearer`. Every value from the API goes into the page as text (React text nodes; no
//! `dangerouslySetInnerHTML`, checked by `web/viewer/src/security.test.ts`), and the Content-Security-Policy below
//! lets no other script run: no inline script, no eval, no other origin, no frame, and Trusted Types on, so a
//! string can never reach an HTML sink of the DOM.

use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;

include!(concat!(env!("OUT_DIR"), "/viewer_files.rs"));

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
        .fold(Router::new(), |r, &(path, mime, body)| {
            r.route(path, get(move || async move { ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache_control(path))], body) }))
        })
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
