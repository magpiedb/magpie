//! The pages of the MCP browser login (`oauth.rs`): the consent page (step 1: the key or code; step 2: "Allow <app>
//! to read the traces of <tenant>?") and the message pages. Plain HTML with no script, in the colours of the web
//! viewer (`web/viewer/src/styles.css`), light and dark.
//!
//! Every text that comes from outside (the app's name, a redirect URI, the tenant) is escaped (`esc`). Each answer has
//! `Content-Security-Policy` with `default-src 'none'`, `frame-ancestors 'none'` (no other site can frame it: no
//! clickjacking) and `form-action` limited to this page and the app's return address (a browser checks the redirect
//! after a form against it), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer` and `Cache-Control: no-store`.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::oauth::{redirect_kind, Back};

/// What a consent page shows and sends.
pub(crate) struct Ask<'a> {
    /// The app's name, as it registered (`oauth::clean_name`).
    pub client: &'a str,
    /// This server's public URL.
    pub server: &'a str,
    /// Where the browser goes after the answer.
    pub redirect: &'a str,
    pub request: &'a str,
    pub csrf: &'a str,
    pub error: Option<&'a str>,
}

/// HTML text: `&`, `<`, `>`, `"` and `'` escaped.
pub(crate) fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = "
:root{--ground:#fff;--ink:#0e0e0e;--muted:#5a5a5a;--line:#e7e7e3;--line-strong:#c9c9c4;--fail:#d92d20;--hit:#ffee32;--code:#f6f6f4;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--ground:#0c0c0c;--ink:#ededea;--muted:#a3a39d;--line:#232321;--line-strong:#4a4a46;--fail:#ff5a4a;--code:#161615}}
*{box-sizing:border-box}
body{margin:0;background:var(--ground);color:var(--ink);font:15px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif;-webkit-font-smoothing:antialiased}
main{max-width:30rem;margin:0 auto;padding:3rem 1.25rem}
.brand{font-weight:700;letter-spacing:-.01em;font-size:14px;border-bottom:1px solid var(--ink);padding-bottom:.5rem;margin:0 0 2rem}
h1{font-size:22px;line-height:1.25;letter-spacing:-.015em;margin:0 0 1rem}
p{margin:0 0 1rem}
.muted{color:var(--muted)}
dl{margin:0 0 1.5rem;border-top:1px solid var(--line)}
dl div{display:flex;gap:1rem;padding:.6rem 0;border-bottom:1px solid var(--line)}
dt{flex:0 0 7.5rem;color:var(--muted)}
dd{margin:0;overflow-wrap:anywhere}
code{font:13px ui-monospace,'JetBrains Mono',monospace;background:var(--code);padding:.1rem .3rem;border-radius:3px}
.warn{border-left:3px solid var(--ink);padding:.5rem .9rem;background:var(--code);margin:0 0 1.5rem}
.error{border-left:3px solid var(--fail);color:var(--fail);padding:.5rem .9rem;margin:0 0 1.25rem}
label{display:block;font-weight:600;margin:0 0 .35rem}
input[type=password]{width:100%;font:14px ui-monospace,'JetBrains Mono',monospace;padding:.6rem .7rem;border:1px solid var(--line-strong);border-radius:4px;background:var(--ground);color:var(--ink)}
.hint{font-size:13px;color:var(--muted);margin:.4rem 0 1.5rem}
.buttons{display:flex;gap:.75rem;flex-wrap:wrap}
button{font:600 14px system-ui,sans-serif;padding:.6rem 1.1rem;border-radius:4px;border:1px solid var(--ink);cursor:pointer;background:var(--ground);color:var(--ink)}
button.yes{background:var(--ink);color:var(--ground)}
button:focus-visible,input:focus-visible{outline:3px solid var(--hit);outline-offset:2px}
";

/// Where the browser goes, in words, and whether only a program on this computer receives it (a loopback address:
/// any program can listen there, so the page warns: MCP spec, "Localhost Redirect URI Risks").
fn where_to(redirect: &str) -> (String, bool) {
    let u = reqwest::Url::parse(redirect).ok();
    match (redirect_kind(redirect), u) {
        (Ok(Back::Loopback), Some(u)) => {
            let port = u.port().map_or(String::new(), |p| format!(", port {p}"));
            (format!("a program on this computer ({}{port})", u.host_str().unwrap_or("")), true)
        }
        (Ok(Back::Web), Some(u)) => (format!("the website {}", u.host_str().unwrap_or("")), false),
        (Ok(Back::App), Some(u)) => (format!("the app that opens {}: links", u.scheme()), false),
        _ => ("the app".into(), false),
    }
}

/// The source of `form-action` for the app's return address: its origin (https, loopback http with its port) or its
/// scheme (an app's own). None: not a URI this server would redirect to.
fn form_target(redirect: &str) -> Option<String> {
    let u = reqwest::Url::parse(redirect).ok()?;
    match redirect_kind(redirect).ok()? {
        Back::Web | Back::Loopback => {
            let host = u.host_str()?;
            Some(match u.port() {
                Some(p) => format!("{}://{host}:{p}", u.scheme()),
                None => format!("{}://{host}", u.scheme()),
            })
        }
        Back::App => Some(format!("{}:", u.scheme())),
    }
}

/// A page with its headers. `form_to`: the app's return address, which the form may lead to after this server.
fn html(status: StatusCode, title: &str, body: &str, form_to: Option<&str>) -> Response {
    let nonce = crate::oauth_book::random_hex(16).unwrap_or_else(|_| "0".repeat(32));
    let page = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"referrer\" content=\"no-referrer\"><title>{} · Magpie</title><style nonce=\"{nonce}\">{STYLE}</style></head><body><main><p class=\"brand\">Magpie</p>{body}</main></body></html>\n",
        esc(title)
    );
    let form_action = match form_to.and_then(form_target) {
        Some(t) => format!("'self' {t}"),
        None => "'none'".into(),
    };
    let csp = format!("default-src 'none'; style-src 'nonce-{nonce}'; form-action {form_action}; frame-ancestors 'none'; base-uri 'none'");
    let mut r = (status, page).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp).expect("an ASCII policy"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if status == StatusCode::TOO_MANY_REQUESTS {
        h.insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    r
}

/// The facts of a login: the app, where the answer goes, the server; and the warning for a loopback address.
fn facts(a: &Ask, tenant: Option<&str>) -> String {
    let (to, local) = where_to(a.redirect);
    let tenant_row = tenant.map_or(String::new(), |t| format!("<div><dt>Tenant</dt><dd><code>{}</code></dd></div>", esc(t)));
    let warn = if local {
        "<p class=\"warn\">Any program on this computer can start a login like this one. Go on only if you just connected an AI agent on this computer to Magpie.</p>"
    } else {
        ""
    };
    format!(
        "<dl><div><dt>App</dt><dd>{} <span class=\"muted\">(its own name; this server does not check it)</span></dd></div><div><dt>Sends you to</dt><dd>{}</dd></div><div><dt>Server</dt><dd>{}</dd></div>{tenant_row}<div><dt>It may</dt><dd>read traces with MCP. It cannot write, delete or change anything.</dd></div></dl>{warn}",
        esc(a.client),
        esc(&to),
        esc(a.server)
    )
}

fn hidden(a: &Ask) -> String {
    format!("<input type=\"hidden\" name=\"request\" value=\"{}\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">", esc(a.request), esc(a.csrf))
}

/// Step 1: the key or the login code.
pub(crate) fn ask(a: &Ask) -> Response {
    let error = a.error.map_or(String::new(), |e| format!("<p class=\"error\" role=\"alert\">{}</p>", esc(e)));
    let body = format!(
        "<h1>Log in to Magpie for {}</h1>{}{error}<form method=\"post\" action=\"/oauth/authorize\">{}<label for=\"credential\">API key or login code</label><input type=\"password\" id=\"credential\" name=\"credential\" required autocomplete=\"off\" autocapitalize=\"off\" spellcheck=\"false\" autofocus aria-describedby=\"hint\"><p class=\"hint\" id=\"hint\">An API key with the read right (<code>mgp_…</code>), or the one-time code from your admin (<code>XXXX-XXXX-XXXX</code>). It decides the tenant. It is never put in a URL, and the app never sees it.</p><div class=\"buttons\"><button class=\"yes\" type=\"submit\" name=\"action\" value=\"check\">Continue</button><button type=\"submit\" name=\"action\" value=\"deny\" formnovalidate>Cancel</button></div></form>",
        esc(a.client),
        facts(a, None),
        hidden(a)
    );
    let status = if a.error.is_some() { StatusCode::UNAUTHORIZED } else { StatusCode::OK };
    html(status, "Log in", &body, Some(a.redirect))
}

/// Step 2: "Allow <app> to read the traces of <tenant>?"
pub(crate) fn confirm(a: &Ask, tenant: &str) -> Response {
    let body = format!(
        "<h1>Allow {} to read the traces of {}?</h1>{}<form method=\"post\" action=\"/oauth/authorize\">{}<div class=\"buttons\"><button class=\"yes\" type=\"submit\" name=\"action\" value=\"allow\">Allow</button><button type=\"submit\" name=\"action\" value=\"deny\">Deny</button></div></form><p class=\"hint\">An admin can see this login and take it back (<code>magpie-server mcp logins</code>). Taking back the key also ends it.</p>",
        esc(a.client),
        esc(tenant),
        facts(a, Some(tenant)),
        hidden(a)
    );
    html(StatusCode::OK, "Allow access", &body, Some(a.redirect))
}

/// A page that says what happened, with no form.
pub(crate) fn message(status: StatusCode, title: &str, text: &str) -> Response {
    html(status, title, &format!("<h1>{}</h1><p>{}</p>", esc(title), esc(text)), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_outside_is_escaped_and_the_page_is_locked_down() {
        let a = Ask { client: "<script>x</script>\"'&", server: "https://m.example", redirect: "http://127.0.0.1:5000/cb", request: "r\"", csrf: "c<", error: Some("<b>") };
        let r = ask(&a);
        let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_string();
        assert!(csp.contains("default-src 'none'") && csp.contains("frame-ancestors 'none'") && csp.contains("form-action 'self' http://127.0.0.1:5000"), "{csp}");
        assert_eq!(r.headers()[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(form_target("cursor://anysphere.cursor-mcp/oauth/callback").as_deref(), Some("cursor:"));
        assert_eq!(form_target("https://vscode.dev/redirect").as_deref(), Some("https://vscode.dev"));
        assert_eq!(form_target("javascript:alert(1)"), None);
        assert_eq!(where_to("http://127.0.0.1:5000/cb"), ("a program on this computer (127.0.0.1, port 5000)".to_string(), true));
        assert_eq!(esc("<a href=\"x\">'&"), "&lt;a href=&quot;x&quot;&gt;&#39;&amp;");
        let m = message(StatusCode::BAD_REQUEST, "t", "x");
        assert!(m.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("form-action 'none'"));
    }
}
