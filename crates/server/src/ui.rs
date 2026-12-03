//! The read-only web viewer (ANU-83, D230): plain HTML, CSS and JavaScript in `crates/server/ui/`, put into the
//! binary at build time and served at `/` and `/ui/*`. No build step, no other origin, works offline.
//!
//! The files hold no data, so they are public, as `/healthz` is. The pages get every value from the JSON query API
//! (`/v1/...`), and that keeps its own auth rules (`auth.rs`): with `--auth keys` the page asks for a key and sends
//! it as `Authorization: Bearer`. Every value from the API goes into the page as text (`ui/view.mjs`), and the
//! Content-Security-Policy below lets no other script run: no inline script, no eval, no other origin, no frame.

use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;

/// The Content-Security-Policy of every answer of the viewer.
pub const CSP: &str = "default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Path, content type, body.
pub const FILES: &[(&str, &str, &str)] = &[
    ("/", "text/html; charset=utf-8", include_str!("../ui/index.html")),
    ("/ui/app.css", "text/css; charset=utf-8", include_str!("../ui/app.css")),
    ("/ui/app.mjs", "text/javascript; charset=utf-8", include_str!("../ui/app.mjs")),
    ("/ui/view.mjs", "text/javascript; charset=utf-8", include_str!("../ui/view.mjs")),
    ("/ui/icon.svg", "image/svg+xml", include_str!("../ui/icon.svg")),
];

const HEADERS: [(HeaderName, &str); 5] = [
    (header::CONTENT_SECURITY_POLICY, CSP),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::X_FRAME_OPTIONS, "DENY"), // for browsers that do not read frame-ancestors
    (header::REFERRER_POLICY, "no-referrer"),
    (header::CACHE_CONTROL, "no-cache"), // a new binary serves new files at once
];

/// The files, and a 404 for every path that no route of the server has (the server's fallback once this router is
/// merged). The header layer goes over all of it, so the router's own answers have the headers too: a 405 for a
/// method a file does not take, and the 404.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    FILES
        .iter()
        .fold(Router::new(), |r, &(path, mime, body)| r.route(path, get(move || async move { ([(header::CONTENT_TYPE, mime)], body) })))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::map_response(secure))
}

async fn secure(mut res: Response) -> Response {
    for (name, value) in HEADERS {
        res.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    res
}
