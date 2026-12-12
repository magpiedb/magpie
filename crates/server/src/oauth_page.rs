//! The pages of the MCP browser login (`oauth.rs`): the consent page (step 1, the key or code: "<app> wants to read
//! your traces."; step 2: "Let <app> read <tenant>?") and the message pages. A travel pass from the app to the traces
//! (ANU-134; Paper file "Magpie", page "Agent login options", "B simple"), light and dark, in the colours of the
//! website. Few words on the page; the rest is behind "Details" (`<details>`: plain HTML with no script).
//!
//! Every text that comes from outside (the app's name, a redirect URI, the tenant) is escaped (`esc`). Each answer has
//! `Content-Security-Policy` with `default-src 'none'`, `frame-ancestors 'none'` (no other site can frame it: no
//! clickjacking) and `form-action` limited to this page and the app's return address (a browser checks the redirect
//! after a form against it), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer` and `Cache-Control: no-store`.
//! The policy blocks `style=` attributes: every size and colour is a class in `STYLE`.

use std::sync::LazyLock;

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

/// The magpie of the logo, drawn once and used twice (`#bird`); its colours are in `STYLE` (light and dark).
const BIRD: &str = r##"<svg width="0" height="0" class="defs" aria-hidden="true"><symbol id="bird" viewBox="0 0 38 22"><path class="b0" d="M4 0h8v2h-8zM2 2h12v2h-12zM4 4h24v2h-24zM4 6h12v2h-12zM6 8h8v2h-8zM6 10h4v2h-4zM6 12h4v2h-4zM22 12h4v2h-4zM8 14h4v2h-4zM20 14h4v2h-4zM10 16h12v2h-12zM12 18h2v2h-2zM18 18h2v2h-2zM10 20h4v2h-4zM16 20h4v2h-4z"/><path class="b1" d="M0 4h4v2h-4z"/><path class="b2" d="M16 6h6v2h-6zM14 8h6v2h-6zM28 8h4v2h-4zM16 10h2v2h-2zM28 10h4v2h-4z"/><path class="b3" d="M22 6h8v2h-8zM20 8h8v2h-8zM18 10h10v2h-10zM32 10h2v2h-2zM26 12h8v2h-8zM30 14h4v2h-4zM32 16h2v2h-2z"/><path class="b4" d="M34 14h2v2h-2zM34 16h4v2h-4zM34 18h4v2h-4zM36 20h2v2h-2z"/></symbol></svg>"##;

const STYLE: &str = "
:root{--ground:#e8e3f4;--card:#fff;--ink:#0b0b0a;--muted:#5a5a5a;--soft:#4b4670;--dots:#c9c2e6;--dash:#b9b4d6;--fail:#c4231a;--on:#fff;--teal:#2f7f8a;--blue:#3e6fa8;--vio:#6d5fb8;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--ground:#0b0b0a;--card:#1a1a18;--ink:#fff;--muted:#a8a8a2;--soft:#b5afd8;--dots:#45453f;--dash:#5b5780;--fail:#ff7a6b;--on:#0b0b0a;--teal:#3a98a5;--blue:#4f86c6;--vio:#8577d6}}
*{box-sizing:border-box}
body{margin:0;background:var(--ground);color:var(--ink);font:400 16px/24px Inter,system-ui,-apple-system,'Segoe UI',sans-serif;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%}
main{max-width:1008px;margin:0 auto;padding:clamp(40px,19vh,200px) 24px 48px}
.defs{position:absolute}
.b0,.b1,.b2,.b3,.b4{shape-rendering:crispEdges}
.b0{fill:var(--ink)}.b1{fill:#ffe83a}.b2{fill:var(--teal)}.b3{fill:var(--blue)}.b4{fill:var(--vio)}
h1,.brand,.place{font-family:'Inter Tight',Inter,system-ui,-apple-system,'Segoe UI',sans-serif;font-weight:600;letter-spacing:-.04em}
h1{font-size:56px;line-height:60px;margin:0 0 44px;overflow-wrap:anywhere;text-wrap:balance}
h1.long{font-size:36px;line-height:42px;letter-spacing:-.03em}
p{margin:0}
.pass{display:flex}
.card{flex:1 1 0;min-width:0;min-height:336px;background:var(--card);border-radius:20px;padding:32px 36px;display:flex;flex-direction:column;justify-content:space-between;gap:40px}
.stub{flex:0 0 380px;padding:32px;position:relative;gap:24px}
.stub::before{content:'';position:absolute;left:-2px;top:20px;bottom:20px;width:4px;background:radial-gradient(circle,var(--dots) 1.6px,transparent 2px) 0 0/4px 10px}
.head{display:flex;align-items:center;justify-content:space-between;gap:16px;min-height:32px}
.brand{display:flex;align-items:center;gap:10px;font-size:22px;line-height:28px}
.only{background:#ffe83a;color:#0b0b0a;border-radius:6px;padding:4px 12px;font-weight:600;font-size:15px;line-height:24px;white-space:nowrap}
.route{display:grid;grid-template-columns:fit-content(70%) minmax(76px,1fr) auto;column-gap:20px;align-items:end;--size:60px;--row:64px}
.end{display:contents}
.end>*{grid-column:1}.line~.end>*{grid-column:3}
.end span{grid-row:1;font-size:14px;line-height:20px;color:var(--muted)}
.place{grid-row:2;font-size:var(--size);line-height:var(--row);overflow-wrap:anywhere}
b.place{white-space:nowrap}
.end code{grid-row:3;align-self:start;width:0;min-width:max(100%,127px);margin-top:6px;font-size:14px;line-height:20px;color:var(--muted);overflow-wrap:anywhere}
.m{--size:46px;--row:54px}
.s{--size:27px;--row:36px}.s .place{letter-spacing:-.03em}
.xs{--size:20px;--row:26px}.xs .place{letter-spacing:-.02em}
code{font-family:'JetBrains Mono',ui-monospace,SFMono-Regular,Menlo,monospace;font-size:.92em}
.line{grid-area:2/2;position:relative;height:2px;margin-bottom:calc(var(--row)/2 - 5px);background:repeating-linear-gradient(90deg,var(--dash) 0 5px,transparent 5px 8px)}
.line svg{position:absolute;left:50%;bottom:-17px;margin-left:-35px;width:70px;height:33px;padding:0 6px;background:var(--card);transform:scaleX(-1)}
label,.good{display:block;font-weight:600;margin:0 0 10px}
input[type=password]{display:block;width:100%;height:56px;font:400 18px/24px 'JetBrains Mono',ui-monospace,SFMono-Regular,Menlo,monospace;padding:0 16px;border:2px solid var(--ink);border-radius:10px;background:var(--card);color:var(--ink)}
input::placeholder{color:var(--muted);opacity:1;font-size:16px}
input[aria-invalid]{border-color:var(--fail)}
.hint{font-size:15px;line-height:22px;color:var(--muted);margin:10px 0 0;overflow-wrap:anywhere}
.good+.hint{margin-top:0}
.error{color:var(--fail)}
button{display:block;width:100%;height:52px;border:0;border-radius:10px;font:600 16px/24px Inter,system-ui,-apple-system,'Segoe UI',sans-serif;cursor:pointer;background:var(--ink);color:var(--on)}
button.no{height:44px;margin:4px 0 -12px;background:none;color:var(--ink);font-weight:500}
@keyframes wait{from,to{pointer-events:none}}
.wait{animation:wait .8s}
button.no:hover{text-decoration:underline;text-underline-offset:4px}
input:focus{outline:3px solid #ffe83a;outline-offset:0}
button:focus-visible,summary:focus-visible{outline:3px solid #ffe83a;outline-offset:2px;box-shadow:0 0 0 2px #0b0b0a}
.under{display:grid;margin-top:28px;font-weight:500}
.under>p,details{grid-area:1/1}
.under>p{justify-self:start;align-self:start}
summary{width:max-content;margin-left:auto;display:flex;align-items:center;gap:8px;color:var(--soft);cursor:pointer;border-radius:4px;list-style:none;position:relative}
summary::-webkit-details-marker{display:none}
summary::after{content:'';width:7px;height:7px;margin-top:-4px;border:solid currentColor;border-width:0 1.75px 1.75px 0;transform:rotate(45deg)}
details[open] summary::after{margin-top:4px;transform:rotate(225deg)}
dl{margin:20px 0 0;font-weight:400;font-size:15px;line-height:22px}
dl div{display:flex;gap:24px;padding:12px 0;border-top:1px solid var(--dots)}
dt{flex:0 0 150px;color:var(--soft)}
dd{margin:0;min-width:0;overflow-wrap:anywhere}
.say{max-width:680px;min-height:0}
.say .text{font-size:20px;line-height:30px;overflow-wrap:anywhere}
@media (max-width:860px){
main{max-width:528px;padding:32px 16px 40px}
h1{font-size:38px;line-height:42px;margin-bottom:28px}
h1.long{font-size:28px;line-height:34px}
.pass{flex-direction:column}
.card{flex:none;min-height:0;padding:24px;gap:36px}
.stub{gap:28px}
.stub::before{left:20px;right:20px;top:-2px;bottom:auto;width:auto;height:4px;background-size:10px 4px}
.route{column-gap:10px;grid-template-columns:fit-content(70%) minmax(48px,1fr) auto;--size:37px;--row:44px}
.m{--size:32px;--row:40px}.s{--size:22px;--row:28px}.xs{--size:18px;--row:24px}
.end code{font-size:12px;min-width:max(100%,109px)}
.line svg{width:46px;height:22px;padding:0 4px;margin-left:-23px;bottom:-11px}
dl div{flex-direction:column;gap:2px}
dt{flex:none}
}
@media (max-width:389px){.under>p,details{grid-area:auto}details{margin-top:12px}summary{margin-left:0}}
@media (max-width:380px){.card{padding:20px}.route{column-gap:6px}}
@media (max-width:340px){.route:not(.m):not(.s):not(.xs){--size:28px;--row:36px}.end code{min-width:100%}}
";

/// `STYLE` with the fonts of the viewer in front (`/ui/a/`, public files; their names change with each build of the
/// viewer, so they are looked up). On a server with `--no-ui` they are a 404 and the page shows system fonts.
static STYLES: LazyLock<String> = LazyLock::new(|| {
    let mut s = String::new();
    for (family, file) in FONTS {
        if let Some(path) = font(file) {
            s.push_str(&format!("@font-face{{font-family:'{family}';font-weight:100 900;font-display:swap;src:url({path}) format('woff2');unicode-range:U+0000-00FF,U+2000-206F,U+2212}}"));
        }
    }
    s + STYLE
});

const FONTS: [(&str, &str); 3] = [("Inter", "inter-latin-wght-normal-"), ("Inter Tight", "inter-tight-latin-wght-normal-"), ("JetBrains Mono", "jetbrains-mono-latin-wght-normal-")];

/// The path of a font of the viewer, by the start of its file name.
fn font(file: &str) -> Option<&'static str> {
    crate::ui::FILES.iter().map(|f| f.path).find(|p| p.strip_prefix(crate::ui::HASHED).is_some_and(|n| n.starts_with(file)))
}

/// Where the browser goes after the answer: its address (`127.0.0.1:53123`, `vscode.dev`, `cursor://`), the same in
/// words, and whether only a program on this computer receives it (a loopback address: any program can listen there,
/// so the page says it: MCP spec, "Localhost Redirect URI Risks").
fn where_to(redirect: &str) -> (String, String, bool) {
    let u = reqwest::Url::parse(redirect).ok();
    match (redirect_kind(redirect), u) {
        (Ok(Back::Loopback), Some(u)) => {
            let port = u.port().map_or(String::new(), |p| format!(", port {p}"));
            (address(&u), format!("a program on this computer ({}{port})", u.host_str().unwrap_or("")), true)
        }
        (Ok(Back::Web), Some(u)) => (address(&u), format!("the website {}", address(&u)), false),
        (Ok(Back::App), Some(u)) => (format!("{}://", u.scheme()), format!("the app that opens {}: links", u.scheme()), false),
        _ => (String::new(), "the app".into(), false),
    }
}

/// `host` or `host:port` of a URL.
fn address(u: &reqwest::Url) -> String {
    let host = u.host_str().unwrap_or("");
    u.port().map_or_else(|| host.to_string(), |p| format!("{host}:{p}"))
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
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"referrer\" content=\"no-referrer\"><title>{} · Magpie</title><link rel=\"icon\" href=\"/ui/icon.svg\" type=\"image/svg+xml\"><style nonce=\"{nonce}\">{}</style></head><body>{BIRD}<main>{body}</main></body></html>\n",
        esc(title),
        *STYLES
    );
    let form_action = match form_to.and_then(form_target) {
        Some(t) => format!("'self' {t}"),
        None => "'none'".into(),
    };
    let csp = format!("default-src 'none'; style-src 'nonce-{nonce}'; font-src 'self'; img-src 'self'; form-action {form_action}; frame-ancestors 'none'; base-uri 'none'");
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

/// The width of a text, in letters: a wide one (Chinese, Japanese, Korean, an emoji) counts as two.
fn width(s: &str) -> usize {
    s.chars().map(|c| if c as u32 >= 0x1100 { 2 } else { 1 }).sum()
}

/// A headline. A long one (an app's name may have 80 characters) is smaller.
fn headline(text: &str, html: &str) -> String {
    format!("<h1{}>{html}</h1>", if width(text) > 48 { " class=\"long\"" } else { "" })
}

const BRAND: &str = "<span class=\"brand\"><svg width=\"38\" height=\"22\" aria-hidden=\"true\"><use href=\"#bird\"/></svg>magpie</span>";

/// A name from outside in a line of ours: escaped, and `<bdi>` keeps its writing direction to itself (a name with a
/// right-to-left mark must not turn our words around).
fn name(s: &str) -> String {
    format!("<bdi>{}</bdi>", esc(s))
}

/// The pass: from the app to the traces, with what `stub` asks on its right; the form is around both.
fn pass(a: &Ask, stub: &str, no: &str, rows: &str) -> String {
    let (from, words, local) = where_to(a.redirect);
    let server = reqwest::Url::parse(a.server).map_or_else(|_| a.server.to_string(), |u| address(&u));
    let size = match width(a.client) {
        0..=6 => "",
        7..=9 => " m",
        10..=20 => " s",
        _ => " xs",
    };
    let any = if local { " Any program on this computer can start a login like this one." } else { "" };
    format!(
        "<form method=\"post\" action=\"/oauth/authorize\" class=\"pass\">{}<div class=\"card\"><div class=\"head\">{BRAND}<span class=\"only\">Read only</span></div>\
<div class=\"route{size}\"><div class=\"end\"><span>From</span><bdi class=\"place\">{client}</bdi><code>{}</code></div><div class=\"line\"><svg aria-hidden=\"true\"><use href=\"#bird\"/></svg></div><div class=\"end\"><span>To</span><b class=\"place\">Traces</b><code>{}</code></div></div></div>\
<div class=\"card stub\">{stub}</div></form>\
<div class=\"under\"><p>You did not start this? Press {no}.</p><details><summary>Details</summary><dl>\
<div><dt>It can</dt><dd>Search and open traces.</dd></div>\
<div><dt>It cannot</dt><dd>Write, delete or change anything.</dd></div>\
<div><dt>App</dt><dd>{} is the name the app gave itself. This server does not check it.</dd></div>\
<div><dt>After this</dt><dd>Your browser goes to {}.{any}</dd></div>\
<div><dt>Server</dt><dd><code>{}</code></dd></div>{rows}</dl></details></div>",
        hidden(a),
        esc(&from),
        esc(&server),
        name(a.client),
        esc(&words),
        esc(a.server),
        client = esc(a.client),
    )
}

fn hidden(a: &Ask) -> String {
    format!("<input type=\"hidden\" name=\"request\" value=\"{}\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">", esc(a.request), esc(a.csrf))
}

/// Step 1: the key or the login code.
pub(crate) fn ask(a: &Ask) -> Response {
    let (invalid, hint) = match a.error {
        Some(e) => (" aria-invalid=\"true\"", format!("<p class=\"hint error\" id=\"hint\" role=\"alert\">{}</p>", esc(e))),
        None => ("", "<p class=\"hint\" id=\"hint\">The app never sees it.</p>".to_string()),
    };
    let stub = format!(
        "<div><label for=\"credential\">Your API key</label><input type=\"password\" id=\"credential\" name=\"credential\" placeholder=\"mgp_… or a login code\" required autocomplete=\"off\" autocapitalize=\"off\" spellcheck=\"false\" autofocus aria-describedby=\"hint\"{invalid}>{hint}</div>\
<div><button type=\"submit\" name=\"action\" value=\"check\">Continue</button><button class=\"no\" type=\"submit\" name=\"action\" value=\"deny\" formnovalidate>Cancel</button></div>"
    );
    let rows = "<div><dt>Your key</dt><dd>An API key with the read right. It picks the tenant, and it is never put in a URL.</dd></div><div><dt>No key?</dt><dd>Ask your admin for a login code (<code>XXXX-XXXX-XXXX</code>) and type it in the same field.</dd></div>";
    let title = format!("{} wants to read your traces.", a.client);
    let body = headline(&title, &format!("{} wants to read your traces.", name(a.client))) + &pass(a, &stub, "Cancel", rows);
    let status = if a.error.is_some() { StatusCode::UNAUTHORIZED } else { StatusCode::OK };
    html(status, "Log in", &body, Some(a.redirect))
}

/// Step 2: "Let <app> read <tenant>?" `with`: what the person gave, "key" or "code". "Allow" is where "Continue" was,
/// so it takes no click in its first 0.8 s (`.wait`): the second click of a double-click must not allow a tenant that
/// the person did not see.
pub(crate) fn confirm(a: &Ask, tenant: &str, with: &str) -> Response {
    let stub = format!(
        "<div><p class=\"good\">Your {with} is good.</p><p class=\"hint\">An admin can end this login at any time.</p></div>\
<div><button class=\"wait\" type=\"submit\" name=\"action\" value=\"allow\">Allow</button><button class=\"no\" type=\"submit\" name=\"action\" value=\"deny\">Deny</button></div>"
    );
    let rows = format!(
        "<div><dt>Tenant</dt><dd><code>{}</code></dd></div><div><dt>To end it</dt><dd>An admin runs <code>magpie-server mcp logins</code>, then <code>magpie-server mcp revoke</code>.{}</dd></div>",
        esc(tenant),
        if with == "key" { " Taking your key out of the key file ends it too." } else { "" }
    );
    let title = format!("Let {} read {tenant}?", a.client);
    let body = headline(&title, &format!("Let {} read {}?", name(a.client), name(tenant))) + &pass(a, &stub, "Deny", &rows);
    html(StatusCode::OK, "Allow access", &body, Some(a.redirect))
}

/// A page that says what happened, with no form.
pub(crate) fn message(status: StatusCode, title: &str, text: &str) -> Response {
    let body = format!("{}<div class=\"card say\"><div class=\"head\">{BRAND}</div><p class=\"text\">{}</p></div>", headline(title, &esc(title)), esc(text));
    html(status, title, &body, None)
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
        assert_eq!(where_to("http://127.0.0.1:5000/cb"), ("127.0.0.1:5000".to_string(), "a program on this computer (127.0.0.1, port 5000)".to_string(), true));
        assert_eq!(where_to("https://vscode.dev/redirect"), ("vscode.dev".to_string(), "the website vscode.dev".to_string(), false));
        assert_eq!(where_to("cursor://anysphere.cursor-mcp/oauth/callback").0, "cursor://");
        assert_eq!(esc("<a href=\"x\">'&"), "&lt;a href=&quot;x&quot;&gt;&#39;&amp;");
        let m = message(StatusCode::BAD_REQUEST, "t", "x");
        assert!(m.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("form-action 'none'"));
    }

    async fn text(r: Response) -> String {
        String::from_utf8(axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn every_page_escapes_names_and_needs_no_script_and_no_style_attribute() {
        let bad = "<script>x</script>\"'&\u{202e}";
        let a = |error| Ask { client: bad, server: "https://m.example:8443", redirect: "http://127.0.0.1:5000/cb", request: "r", csrf: "c", error };
        for page in [ask(&a(None)), ask(&a(Some("<i>"))), confirm(&a(None), "<b>tenant", "key"), message(StatusCode::BAD_REQUEST, "<b>t", "<b>x")] {
            let p = text(page).await;
            assert!(!p.contains("<script") && !p.contains("<b>t") && !p.contains("<b>x") && !p.contains("<i>"), "{p}");
            assert!(!p.contains(" style=") && !p.contains("javascript:") && !p.contains(" onclick"), "{p}");
        }
        // Our words, the addresses, and a name whose right-to-left mark stays inside its own element.
        let p = text(ask(&a(None))).await;
        assert!(p.contains("\u{202e}</bdi> wants to read your traces.</h1>") && p.contains("<code>127.0.0.1:5000</code>") && p.contains("<code>m.example:8443</code>"), "{p}");
        assert!(p.contains("a program on this computer (127.0.0.1, port 5000). Any program on this computer can start a login like this one."), "{p}");
        let p = text(confirm(&a(None), "acme", "code")).await;
        assert!(p.contains("read <bdi>acme</bdi>?</h1>") && p.contains("Your code is good.") && !p.contains("key file"), "{p}");
    }

    /// The names of the font files change with each build of the viewer: a font that is not there any more (another
    /// package, another subset) fails here, not silently on the page.
    #[test]
    fn the_fonts_of_the_viewer_are_found() {
        for (family, file) in FONTS {
            let path = font(file).unwrap_or_else(|| panic!("no file {file}* in /ui/a/"));
            assert!(path.ends_with(".woff2") && STYLES.contains(&format!("font-family:'{family}'")) && STYLES.contains(path));
        }
        assert!(crate::ui::FILES.iter().any(|f| f.path == "/ui/icon.svg"), "the icon of the page");
    }

    #[test]
    fn a_long_name_gets_small_letters() {
        assert_eq!((width("Codex"), width("日本")), (5, 4));
        assert!(headline("Codex wants to read your traces.", "").starts_with("<h1>"));
        assert!(headline(&"x".repeat(80), "").starts_with("<h1 class=\"long\">"));
    }
}
