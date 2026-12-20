//! The MCP browser login (ANU-116, `src/oauth.rs`): the 401 of `/mcp` and its metadata, the whole flow (register,
//! consent page with a key or a login code, code with PKCE, token), refresh with rotation and reuse detection,
//! revocation (by the app, by an admin, by taking the key out), and what is refused: a wrong redirect URI, a replayed
//! code, a wrong PKCE verifier, a forged consent form, a token of tenant A for tenant B, a token on any route but
//! `/mcp`. Through the real router, and through the real binary (restart keeps logins; the admin commands; the flags).
//! The flow with the official MCP TypeScript SDK and a real Chromium: `crates/server/e2e/mcp-oauth.mjs`.

mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::oauth::OAuth;
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use ring::digest::{digest, SHA256};
use serde_json::{json, Value};
use tower::ServiceExt;

const PUBLIC: &str = "https://magpie.example.com";
const CALLBACK: &str = "http://127.0.0.1/callback";
const REDIRECT: &str = "http://127.0.0.1:53123/callback";

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

fn write_store(dir: &Path, spans: Value) {
    let store = Store::open(dir, opts()).unwrap();
    store.write(serde_json::from_value::<Vec<Span>>(spans).unwrap()).unwrap();
    store.close().unwrap();
}

/// Two tenants: acme (a refund trace) and globex (a plan trace).
fn two_tenants(dir: &Path) {
    write_store(&dir.join("tenants/acme"), json!([{"traceId": "a1", "spanId": "a1r", "kind": "agent_run", "startedAt": 1000, "input": "acme refund for order 7"}]));
    write_store(&dir.join("tenants/globex"), json!([{"traceId": "g1", "spanId": "g1r", "kind": "agent_run", "startedAt": 1000, "input": "globex quarterly plan"}]));
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON ({}): {}", self.status, self.body))
    }
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
}

/// A way to send requests: the router (`oneshot`) or the binary (reqwest, no redirects followed).
trait Http {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, String)], body: String) -> Resp;
}

struct Oneshot(Router);

impl Http for Oneshot {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, String)], body: String) -> Resp {
        oneshot(&self.0, None, method, path, headers, body).await
    }
}

impl Oneshot {
    /// The router as a connection from `addr` reaches it: `serve::http` gives each request its `ConnectInfo`.
    fn from(&self, addr: &str) -> From {
        From(self.0.clone(), addr.parse().unwrap(), Vec::new())
    }
}

/// The router, reached from one address (`ConnectInfo`), with these headers on every request.
struct From(Router, SocketAddr, Vec<(&'static str, String)>);

impl From {
    fn with(&self, headers: Vec<(&'static str, String)>) -> From {
        From(self.0.clone(), self.1, headers)
    }
}

impl Http for From {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, String)], body: String) -> Resp {
        let all: Vec<(&str, String)> = headers.iter().cloned().chain(self.2.iter().cloned()).collect();
        oneshot(&self.0, Some(self.1), method, path, &all, body).await
    }
}

async fn oneshot(app: &Router, peer: Option<SocketAddr>, method: &str, path: &str, headers: &[(&str, String)], body: String) -> Resp {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    if let Some(p) = peer {
        req = req.extension(ConnectInfo(p));
    }
    let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let body = String::from_utf8(axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    Resp { status, headers, body }
}

struct Binary {
    port: u16,
    client: reqwest::Client,
}

impl Binary {
    fn new(port: u16) -> Binary {
        Binary { port, client: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap() }
    }
}

impl Http for Binary {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, String)], body: String) -> Resp {
        let mut req = self.client.request(method.parse().unwrap(), format!("http://127.0.0.1:{}{path}", self.port));
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        let resp = req.body(body).send().await.unwrap();
        let (status, headers) = (StatusCode::from_u16(resp.status().as_u16()).unwrap(), resp.headers().clone());
        let mut h = HeaderMap::new();
        for (k, v) in headers.iter() {
            h.append(axum::http::HeaderName::from_bytes(k.as_str().as_bytes()).unwrap(), axum::http::HeaderValue::from_bytes(v.as_bytes()).unwrap());
        }
        Resp { status, headers: h, body: resp.text().await.unwrap() }
    }
}

fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", escape(v))).collect::<Vec<_>>().join("&")
}

/// The query of a URL as a map (no value is there twice in these answers).
fn query(url: &str) -> HashMap<String, String> {
    let u = reqwest::Url::parse(url).unwrap();
    u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn base64url(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// A PKCE pair: (verifier, S256 challenge).
fn pkce() -> (String, String) {
    let mut bytes = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).unwrap();
    let verifier = base64url(&bytes);
    let challenge = base64url(digest(&SHA256, verifier.as_bytes()).as_ref());
    (verifier, challenge)
}

async fn mcp_call<H: Http>(h: &H, token: &str, extra: &[(&str, String)], words: &str) -> Resp {
    let mut headers = vec![
        ("content-type", "application/json".to_string()),
        ("accept", "application/json, text/event-stream".into()),
        ("mcp-protocol-version", "2025-06-18".into()),
        ("authorization", format!("Bearer {token}")),
    ];
    headers.extend(extra.iter().cloned());
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "search_spans", "arguments": {"filter": {"text": {"words": words}}}}});
    h.send("POST", "/mcp", &headers, call.to_string()).await
}

/// The spans that `search_spans` found with `token`, or the HTTP status when it was refused.
async fn found<H: Http>(h: &H, token: &str, words: &str) -> Result<usize, StatusCode> {
    let r = mcp_call(h, token, &[], words).await;
    if r.status != StatusCode::OK {
        return Err(r.status);
    }
    let text = r.json()["result"]["content"][0]["text"].as_str().unwrap().to_string();
    Ok(serde_json::from_str::<Value>(&text).unwrap()["spans"].as_array().unwrap().len())
}

async fn register<H: Http>(h: &H, uris: &[&str]) -> Resp {
    let body = json!({"client_name": "Test Agent", "redirect_uris": uris, "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none", "unknown_field": 1});
    h.send("POST", "/oauth/register", &[("content-type", "application/json".into())], body.to_string()).await
}

async fn client<H: Http>(h: &H) -> String {
    let r = register(h, &[CALLBACK]).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.json()["client_id"].as_str().unwrap().to_string()
}

/// A consent page: its form fields and its cookie.
struct Page {
    request: String,
    csrf: String,
    cookie: String,
}

fn field(html: &str, name: &str) -> String {
    let at = html.find(&format!("name=\"{name}\" value=\"")).unwrap_or_else(|| panic!("no {name} in {html}"));
    let rest = &html[at + name.len() + 15..];
    rest[..rest.find('"').unwrap()].to_string()
}

fn authorize_path(client_id: &str, redirect: &str, challenge: &str, state: &str) -> String {
    format!(
        "/oauth/authorize?{}",
        form(&[("response_type", "code"), ("client_id", client_id), ("redirect_uri", redirect), ("code_challenge", challenge), ("code_challenge_method", "S256"), ("state", state), ("scope", "read"), ("resource", &format!("{PUBLIC}/mcp"))])
    )
}

async fn page<H: Http>(h: &H, client_id: &str, challenge: &str) -> Page {
    let r = h.send("GET", &authorize_path(client_id, REDIRECT, challenge, "st-1"), &[], String::new()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("Test Agent") && r.body.contains("a program on this computer (127.0.0.1, port 53123)"), "{}", r.body);
    let csp = r.header("content-security-policy");
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("form-action 'self' http://127.0.0.1:53123"), "{csp}");
    let cookie = r.header("set-cookie").split(';').next().unwrap().to_string();
    assert!(r.header("set-cookie").contains("HttpOnly") && r.header("set-cookie").contains("SameSite=Strict"));
    Page { request: field(&r.body, "request"), csrf: field(&r.body, "csrf"), cookie }
}

async fn post_form<H: Http>(h: &H, p: &Page, extra: &[(&str, &str)]) -> Resp {
    let mut pairs = vec![("request", p.request.as_str()), ("csrf", p.csrf.as_str())];
    pairs.extend_from_slice(extra);
    let headers = [("content-type", "application/x-www-form-urlencoded".to_string()), ("cookie", p.cookie.clone()), ("sec-fetch-site", "same-origin".into())];
    h.send("POST", "/oauth/authorize", &headers, form(&pairs)).await
}

async fn token<H: Http>(h: &H, pairs: &[(&str, &str)]) -> Resp {
    h.send("POST", "/oauth/token", &[("content-type", "application/x-www-form-urlencoded".into())], form(pairs)).await
}

/// The code of an approval: the 303 to the redirect URI, with `state` and `iss`.
fn code_of(r: &Resp) -> String {
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let loc = r.header("location");
    assert!(loc.starts_with(REDIRECT), "{loc}");
    let q = query(loc);
    assert_eq!((q["state"].as_str(), q["iss"].as_str()), ("st-1", PUBLIC));
    q["code"].clone()
}

struct Tokens {
    access: String,
    refresh: String,
    client_id: String,
}

/// The whole flow with `credential` (a key or a login code).
async fn login<H: Http>(h: &H, credential: &str) -> Tokens {
    let client_id = client(h).await;
    let (verifier, challenge) = pkce();
    let p = page(h, &client_id, &challenge).await;
    let r = post_form(h, &p, &[("action", "check"), ("credential", credential)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("<h1>Let <bdi>Test Agent</bdi> read <bdi>"), "{}", r.body);
    let code = code_of(&post_form(h, &p, &[("action", "allow")]).await);
    let r = token(h, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &verifier), ("redirect_uri", REDIRECT), ("client_id", &client_id), ("resource", &format!("{PUBLIC}/mcp"))]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.header("cache-control"), "no-store");
    let t = r.json();
    assert_eq!((t["token_type"].as_str(), t["expires_in"].as_i64(), t["scope"].as_str()), (Some("Bearer"), Some(3600), Some("read")));
    Tokens { access: t["access_token"].as_str().unwrap().into(), refresh: t["refresh_token"].as_str().unwrap().into(), client_id }
}

struct Setup {
    dir: tempfile::TempDir,
    app: Oneshot,
    oauth: Arc<OAuth>,
    keys: Arc<Keys>,
    tenants: Arc<Tenants>,
    /// Keys: acme read, acme write, globex read.
    acme: String,
    acme_write: String,
    globex: String,
    keys_text: String,
}

fn setup() -> Setup {
    setup_trusting(&[])
}

/// `setup` with `--trusted-proxy` `proxies`.
fn setup_trusting(proxies: &[&str]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    two_tenants(dir.path());
    let mut text = String::new();
    let mut key = |tenant: &str, rights: &str| {
        let (k, line) = new_key(tenant, rights).unwrap();
        text += &line;
        text.push('\n');
        k
    };
    let (acme, acme_write, globex) = (key("acme", "read"), key("acme", "write"), key("globex", "read"));
    std::fs::write(dir.path().join("keys.jsonl"), &text).unwrap();
    let keys = Arc::new(Keys::open(dir.path().join("keys.jsonl"), false).unwrap());
    let tenants = Arc::new(Tenants::new(dir.path().join("tenants"), opts(), 10).unwrap());
    let trusted = proxies.iter().map(|p| p.parse().unwrap()).collect();
    let oauth = Arc::new(OAuth::open(PUBLIC, dir.path().join("mcp-logins.json"), false).unwrap().with_trusted_proxies(trusted));
    let app = Oneshot(Server::with_tenants(tenants.clone(), 16 << 20).with_keys(keys.clone()).with_mcp().with_oauth(oauth.clone()).http());
    Setup { dir, app, oauth, keys, tenants, acme, acme_write, globex, keys_text: text }
}

#[tokio::test]
async fn mcp_answers_401_with_its_metadata_and_a_static_key_still_works() {
    let s = setup();
    let h = &s.app;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let r = h.send("POST", "/mcp", &[("content-type", "application/json".into())], list.clone()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.header("www-authenticate"), format!("Bearer resource_metadata=\"{PUBLIC}/.well-known/oauth-protected-resource/mcp\", scope=\"read\""));
    // A token or key that is refused: `invalid_token` (RFC 6750 §3.1).
    for bad in ["mgpo_00", "mgp_00"] {
        let r = h.send("POST", "/mcp", &[("content-type", "application/json".into()), ("authorization", format!("Bearer {bad}"))], list.clone()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{bad}");
        assert!(r.header("www-authenticate").starts_with("Bearer error=\"invalid_token\", resource_metadata="), "{}", r.header("www-authenticate"));
        assert!(!r.body.contains(bad), "the answer quotes the request: {}", r.body);
    }
    // The other routes keep their plain challenge.
    let r = h.send("POST", "/v1/search", &[("content-type", "application/json".into())], "{}".into()).await;
    assert_eq!((r.status, r.header("www-authenticate")), (StatusCode::UNAUTHORIZED, "Bearer"));

    let prm = h.send("GET", "/.well-known/oauth-protected-resource/mcp", &[], String::new()).await;
    assert_eq!(prm.status, StatusCode::OK);
    assert_eq!(prm.json(), json!({"resource": format!("{PUBLIC}/mcp"), "authorization_servers": [PUBLIC], "scopes_supported": ["read"], "bearer_methods_supported": ["header"], "resource_name": "Magpie"}));
    let root = h.send("GET", "/.well-known/oauth-protected-resource", &[], String::new()).await;
    assert_eq!(root.json()["resource"], PUBLIC, "RFC 9728 §3.3: the resource the document was asked for");
    let meta = h.send("GET", "/.well-known/oauth-authorization-server", &[], String::new()).await.json();
    assert_eq!(meta["issuer"], PUBLIC);
    for (k, path) in [("authorization_endpoint", "/oauth/authorize"), ("token_endpoint", "/oauth/token"), ("registration_endpoint", "/oauth/register"), ("revocation_endpoint", "/oauth/revoke")] {
        assert_eq!(meta[k], format!("{PUBLIC}{path}"), "{k}");
    }
    assert_eq!(meta["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(meta["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(meta["authorization_response_iss_parameter_supported"], true);
    assert!(meta.get("client_id_metadata_document_supported").is_none(), "DCR only: the clients then register (D433)");
    // A metadata path with another method: 405, as every route of ROUTES.
    assert_eq!(h.send("POST", "/.well-known/oauth-authorization-server", &[], String::new()).await.status, StatusCode::METHOD_NOT_ALLOWED);

    // A static API key on /mcp: as before.
    assert_eq!(found(h, &s.acme, "refund").await, Ok(1));
    assert_eq!(found(h, &s.acme, "globex").await, Ok(0));
    assert_eq!(found(h, &s.acme_write, "refund").await, Err(StatusCode::FORBIDDEN));
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn the_whole_flow_gives_a_read_only_token_of_the_keys_tenant() {
    let s = setup();
    let h = &s.app;
    let t = login(h, &s.acme).await;
    assert!(t.access.starts_with("mgpo_") && t.refresh.starts_with("mgpr_"));
    assert_eq!(found(h, &t.access, "refund").await, Ok(1));
    // Tenant A's token never reads tenant B: its search finds nothing there, and a header that names B is a 403.
    assert_eq!(found(h, &t.access, "globex").await, Ok(0));
    let r = mcp_call(h, &t.access, &[("x-magpie-tenant", "globex".into())], "globex").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    // The token works on /mcp only: a query route, a write route and the metrics refuse it (as an unknown key), and
    // nothing is written.
    let auth = vec![("content-type", "application/json".to_string()), ("authorization", format!("Bearer {}", t.access))];
    for (method, path, body) in [
        ("POST", "/v1/search", json!({"filter": {"text": {"words": "refund"}}})),
        ("POST", "/v1/scores", json!({"scores": [{"traceId": "a1", "name": "x", "value": 1}]})),
        ("POST", "/v1/traces/delete", json!({"filter": {"traceId": "a1"}})),
        ("POST", "/v1/purge", json!({})),
        ("GET", "/v1/version", json!(null)),
    ] {
        let r = h.send(method, path, &auth, if body.is_null() { String::new() } else { body.to_string() }).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {path}: {}", r.body);
        assert!(!r.body.contains(&t.access));
    }
    let otlp = [("content-type", "application/json".to_string()), ("authorization", format!("Bearer {}", t.access))];
    assert_eq!(h.send("POST", "/v1/traces", &otlp, "{}".into()).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(found(h, &s.acme, "refund").await, Ok(1), "still one span: nothing was deleted");
    // The file holds hashes only.
    let file = std::fs::read_to_string(s.dir.path().join("mcp-logins.json")).unwrap();
    assert!(!file.contains(&t.access) && !file.contains(&t.refresh) && !file.contains(&s.acme));
    let logins: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(logins["logins"][0]["tenant"], "acme");
    assert_eq!(logins["logins"][0]["approvedBy"], json!({"kind": "key", "sha256": magpie_server_sha(&s.acme)}));
    // A login code of globex: a token of globex.
    let (code, _) = run_cli("login-code", &["--tenant", "globex", "--logins-file", s.dir.path().join("mcp-logins.json").to_str().unwrap()]);
    s.oauth.reload().unwrap();
    let g = login(h, code.trim()).await;
    assert_eq!((found(h, &g.access, "globex").await, found(h, &g.access, "refund").await), (Ok(1), Ok(0)));
    assert!(s.tenants.close_all());
}

fn magpie_server_sha(s: &str) -> String {
    digest(&SHA256, s.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// An admin command through the library (`mcp login-code`, `logins`, `revoke`): stdout and stderr; panics on an
/// exit code that is not 0.
fn run_cli(command: &str, args: &[&str]) -> (String, String) {
    let (code, out, err) = magpie_server::oauth_cli::main(command, args.iter().map(|s| s.to_string()));
    assert_eq!(code, 0, "{err}");
    (out, err)
}

#[tokio::test]
async fn a_refresh_rotates_and_an_old_refresh_token_ends_the_login() {
    let s = setup();
    let h = &s.app;
    let t = login(h, &s.acme).await;
    let refresh = |rt: String, client: String| async move { token(h, &[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", &client), ("resource", &format!("{PUBLIC}/mcp"))]).await };
    let r = refresh(t.refresh.clone(), t.client_id.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (a2, r2) = (r.json()["access_token"].as_str().unwrap().to_string(), r.json()["refresh_token"].as_str().unwrap().to_string());
    assert_ne!((a2.as_str(), r2.as_str()), (t.access.as_str(), t.refresh.as_str()));
    assert_eq!(found(h, &a2, "refund").await, Ok(1));
    assert_eq!(found(h, &t.access, "refund").await, Err(StatusCode::UNAUTHORIZED), "the old access token was replaced");
    // Another app's client id: refused.
    assert_eq!(refresh(r2.clone(), "mgpc_other".into()).await.json()["error"], "invalid_grant");
    // The old refresh token at once (two refreshes of one agent): refused, the login kept.
    let r = refresh(t.refresh.clone(), t.client_id.clone()).await;
    assert_eq!((r.status, r.json()["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
    assert_eq!(found(h, &a2, "refund").await, Ok(1));
    // Later than the grace: the login ends (a stolen refresh token). The rotation is moved back in the file.
    let path = s.dir.path().join("mcp-logins.json");
    let mut book: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let at = book["logins"][0]["previous"]["rotatedMs"].as_i64().unwrap();
    book["logins"][0]["previous"]["rotatedMs"] = json!(at - magpie_server::oauth::REUSE_GRACE_MS - 1);
    book["generation"] = json!(book["generation"].as_u64().unwrap() + 1);
    std::fs::write(&path, serde_json::to_string(&book).unwrap()).unwrap();
    assert_eq!(s.oauth.reload().unwrap(), Some(1));
    let r = refresh(t.refresh.clone(), t.client_id.clone()).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    assert!(r.json()["error_description"].as_str().unwrap().contains("taken back"));
    assert_eq!(found(h, &a2, "refund").await, Err(StatusCode::UNAUTHORIZED), "the login ended");
    assert_eq!(refresh(r2, t.client_id.clone()).await.json()["error"], "invalid_grant", "and its newest refresh token too");
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn a_login_ends_by_revocation_by_an_admin_and_when_its_key_is_taken_out() {
    let s = setup();
    let h = &s.app;
    let file = s.dir.path().join("mcp-logins.json");
    // RFC 7009, by the app: 200, the login ends; again (unknown now): 200.
    let t = login(h, &s.acme).await;
    for _ in 0..2 {
        let r = h.send("POST", "/oauth/revoke", &[("content-type", "application/x-www-form-urlencoded".into())], form(&[("token", &t.refresh), ("token_type_hint", "refresh_token")])).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert_eq!(found(h, &t.access, "refund").await, Err(StatusCode::UNAUTHORIZED));
    // By an admin: the list shows it; `mcp revoke <id>`; the server reads the file again.
    let t = login(h, &s.acme).await;
    let (list, _) = run_cli("logins", &["--json", "--logins-file", file.to_str().unwrap()]);
    let rows: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!((rows[0]["tenant"].as_str(), rows[0]["app"].as_str()), (Some("acme"), Some("Test Agent")));
    assert!(rows[0]["approvedBy"].as_str().unwrap().starts_with("key sha256:"));
    let (out, _) = run_cli("revoke", &[rows[0]["id"].as_str().unwrap(), "--logins-file", file.to_str().unwrap()]);
    assert!(out.starts_with("1 MCP login(s) taken back"), "{out}");
    assert_eq!(s.oauth.reload().unwrap(), Some(0));
    assert_eq!(found(h, &t.access, "refund").await, Err(StatusCode::UNAUTHORIZED));
    assert_eq!(token(h, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh), ("client_id", &t.client_id)]).await.json()["error"], "invalid_grant");
    // By taking the key that approved it out of the key file: the token is refused at once, the refresh too.
    let t = login(h, &s.acme).await;
    let g = login(h, &s.globex).await;
    let without_acme: String = s.keys_text.lines().filter(|l| !l.contains(&magpie_server_sha(&s.acme))).map(|l| format!("{l}\n")).collect();
    std::fs::write(s.dir.path().join("keys.jsonl"), without_acme).unwrap();
    s.keys.reload().unwrap();
    assert_eq!(found(h, &t.access, "refund").await, Err(StatusCode::UNAUTHORIZED));
    let r = token(h, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh), ("client_id", &t.client_id)]).await;
    assert!(r.json()["error_description"].as_str().unwrap().contains("API key that approved"), "{}", r.body);
    assert_eq!(found(h, &g.access, "globex").await, Ok(1), "the login of another key goes on");
    // `mcp revoke --tenant`.
    let (out, _) = run_cli("revoke", &["--tenant", "globex", "--logins-file", file.to_str().unwrap()]);
    assert!(out.starts_with("1 MCP login(s)"), "{out}");
    s.oauth.reload().unwrap();
    assert_eq!(found(h, &g.access, "globex").await, Err(StatusCode::UNAUTHORIZED));
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn a_wrong_redirect_uri_a_replayed_code_and_a_wrong_verifier_are_refused() {
    let s = setup();
    let h = &s.app;
    // Registration: an http redirect on another host, a script, a fragment: refused, never quoted.
    for bad in ["http://evil.example/cb", "javascript:alert(1)", "https://app.example/cb#frag"] {
        let r = register(h, &[CALLBACK, bad]).await;
        assert_eq!((r.status, r.json()["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_redirect_uri")), "{bad}");
        assert!(!r.body.contains(bad) && r.body.contains("redirect_uris[1]"), "{}", r.body);
    }
    let r = register(h, &["cursor://anysphere.cursor-mcp/oauth/callback", "https://www.cursor.com/agents/mcp/oauth/callback", "http://localhost:8787/callback"]).await;
    assert_eq!(r.status, StatusCode::CREATED, "Cursor's three redirect URIs: {}", r.body);
    let client_id = client(h).await;
    let (verifier, challenge) = pkce();
    // A redirect URI that is not registered (another host, another path): a page, no redirect.
    for wrong in ["http://evil.example/callback", "http://127.0.0.1:53123/other", "http://localhost:53123/callback"] {
        let r = h.send("GET", &authorize_path(&client_id, wrong, &challenge, "s"), &[], String::new()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{wrong}");
        assert!(r.headers.get("location").is_none() && r.body.contains("not one that this app registered"), "{wrong}: {}", r.body);
    }
    // An unknown app: a page.
    let r = h.send("GET", &authorize_path("mgpc_nobody", REDIRECT, &challenge, "s"), &[], String::new()).await;
    assert!(r.status == StatusCode::BAD_REQUEST && r.headers.get("location").is_none());
    // No PKCE, PKCE plain, another resource: a page, no redirect (anyone can register a redirect URI: RFC 9700 §4.11.2).
    let bad = |q: &str| format!("/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri={}&state=s2{q}", escape(REDIRECT));
    for (q, err) in [
        (String::new(), "invalid_request"),
        (format!("&code_challenge={challenge}&code_challenge_method=plain"), "invalid_request"),
        (format!("&code_challenge={challenge}&code_challenge_method=S256&resource={}", escape("https://other.example/mcp")), "invalid_target"),
        (format!("&code_challenge={challenge}&code_challenge_method=S256&response_type=token"), "invalid_request"),
    ] {
        let r = h.send("GET", &bad(&q), &[], String::new()).await;
        if q.contains("response_type=token") {
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "a parameter twice: a page");
            continue;
        }
        assert!(r.status == StatusCode::BAD_REQUEST && r.headers.get("location").is_none() && r.body.contains("Nothing was sent to the app"), "{q} ({err}): {} {}", r.status, r.body);
    }
    // The approval, then the code: a wrong verifier, another app, another redirect URI: refused, the code kept.
    let p = page(h, &client_id, &challenge).await;
    assert_eq!(post_form(h, &p, &[("action", "check"), ("credential", &s.acme)]).await.status, StatusCode::OK);
    let code = code_of(&post_form(h, &p, &[("action", "allow")]).await);
    let (other_verifier, _) = pkce();
    for (v, c, r) in [(other_verifier.as_str(), client_id.as_str(), REDIRECT), (verifier.as_str(), "mgpc_other", REDIRECT), (verifier.as_str(), client_id.as_str(), "http://127.0.0.1:1/callback")] {
        let t = token(h, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", v), ("redirect_uri", r), ("client_id", c)]).await;
        assert_eq!((t.status, t.json()["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")), "{}", t.body);
    }
    let ok = token(h, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &verifier), ("redirect_uri", REDIRECT), ("client_id", &client_id)]).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    let access = ok.json()["access_token"].as_str().unwrap().to_string();
    assert_eq!(found(h, &access, "refund").await, Ok(1));
    // The code again: refused, and the login made with it ends (RFC 6749 §4.1.2).
    let again = token(h, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &verifier), ("redirect_uri", REDIRECT), ("client_id", &client_id)]).await;
    assert_eq!(again.json()["error"], "invalid_grant");
    assert_eq!(found(h, &access, "refund").await, Err(StatusCode::UNAUTHORIZED));
    // A token request that is not a form, a grant type that is not served.
    let r = h.send("POST", "/oauth/token", &[("content-type", "application/json".into())], "{}".into()).await;
    assert_eq!(r.json()["error"], "invalid_request");
    assert_eq!(token(h, &[("grant_type", "client_credentials")]).await.json()["error"], "unsupported_grant_type");
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn a_forged_consent_form_and_wrong_credentials_approve_nothing() {
    let s = setup();
    let h = &s.app;
    let client_id = client(h).await;
    let (_, challenge) = pkce();
    let p = page(h, &client_id, &challenge).await;
    let form_with = |cookie: &str, csrf: &str, site: &str| {
        let body = form(&[("request", &p.request), ("csrf", csrf), ("action", "check"), ("credential", &s.acme)]);
        let headers = vec![("content-type", "application/x-www-form-urlencoded".to_string()), ("cookie", cookie.to_string()), ("sec-fetch-site", site.to_string())];
        (headers, body)
    };
    // No cookie of the page, a wrong CSRF token: 403. A page of another site: the cross-site rule (403).
    for (cookie, csrf, site, want) in [("", p.csrf.as_str(), "same-origin", "did not come from the login page"), (p.cookie.as_str(), "0000", "same-origin", "did not come from the login page"), (p.cookie.as_str(), p.csrf.as_str(), "cross-site", "CROSS_SITE")] {
        let (headers, body) = form_with(cookie, csrf, site);
        let r = h.send("POST", "/oauth/authorize", &headers, body).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{site}");
        assert!(r.body.contains(want), "{}", r.body);
    }
    // A key with only the write right and an unknown key: one message. A code that is not one, and a text that is
    // neither: theirs, by the form of the text only. 4 tries.
    for (bad, want) in [(s.acme_write.as_str(), "This key was not accepted."), ("mgp_0000", "This key was not accepted."), ("ABCD-EFGH-JKMN", "This code was not accepted."), ("x", "This was not accepted.")] {
        let r = post_form(h, &p, &[("action", "check"), ("credential", bad)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        assert!(r.body.contains(want) && (bad.len() < 4 || !r.body.contains(bad)), "{}", r.body);
    }
    // "allow" before a good key: refused, and the page ends.
    let r = post_form(h, &p, &[("action", "allow")]).await;
    assert!(r.status == StatusCode::BAD_REQUEST && r.headers.get("location").is_none());
    assert!(post_form(h, &p, &[("action", "check"), ("credential", &s.acme)]).await.body.contains("has ended"));
    // The fifth wrong try ends the page.
    let p = page(h, &client_id, &challenge).await;
    for i in 1..=5 {
        let r = post_form(h, &p, &[("action", "check"), ("credential", "mgp_0000")]).await;
        assert_eq!(r.body.contains("Too many wrong tries"), i == 5, "try {i}");
    }
    // Deny: back to the app with access_denied.
    let p = page(h, &client_id, &challenge).await;
    let r = post_form(h, &p, &[("action", "deny")]).await;
    assert_eq!(query(r.header("location"))["error"], "access_denied");
    // A login code works once.
    let file = s.dir.path().join("mcp-logins.json");
    let (code, _) = run_cli("login-code", &["--tenant", "acme", "--valid", "5m", "--logins-file", file.to_str().unwrap()]);
    s.oauth.reload().unwrap();
    login(h, code.trim()).await;
    let p = page(h, &client_id, &challenge).await;
    assert_eq!(post_form(h, &p, &[("action", "check"), ("credential", code.trim())]).await.status, StatusCode::UNAUTHORIZED, "used");
    assert!(s.tenants.close_all());
}

// What a caller with no key can do (review of ANU-116), in the four tests below: it cannot fill the server with big
// registrations; made-up tokens, codes or keys block no one's login (two tests); an error found before the person acts is a page,
// never a redirect (anyone can register a redirect URI, RFC 9700 §4.11.2); an unknown token is answered from memory
// and never waits for the lock of the logins file (held here as by an admin command that hangs).

#[tokio::test]
async fn a_registration_is_small() {
    let s = setup();
    let h = &s.app;
    // A registration is small: at most 8 redirect URIs of at most 255 characters.
    let nine: Vec<String> = (0..9).map(|i| format!("http://127.0.0.1/cb{i}")).collect();
    let r = register(h, &nine.iter().map(String::as_str).collect::<Vec<_>>()).await;
    assert_eq!((r.status, r.json()["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_redirect_uri")), "{}", r.body);
    let long = format!("https://app.example.com/{}", "a".repeat(256 - 24));
    assert_eq!(long.len(), 256);
    assert_eq!(register(h, &[&long]).await.status, StatusCode::BAD_REQUEST);
    let most: Vec<String> = (0..8).map(|i| format!("https://app.example.com/{i}{}", "a".repeat(255 - 25))).collect();
    assert!(most.iter().all(|u| u.len() == 255));
    assert_eq!(register(h, &most.iter().map(String::as_str).collect::<Vec<_>>()).await.status, StatusCode::CREATED);
    assert!(magpie_server::oauth_book::MAX_CLIENTS <= 1_000);
}

#[tokio::test]
async fn made_up_tokens_and_codes_block_no_login() {
    let s = setup();
    let h = &s.app;
    let t = login(h, &s.acme).await;
    // 130 made-up refresh tokens and 130 made-up codes: the good login refreshes, and a new login works.
    for i in 0..130 {
        let fake = format!("mgpr_{i:064x}");
        assert_eq!(token(h, &[("grant_type", "refresh_token"), ("refresh_token", &fake)]).await.status, StatusCode::BAD_REQUEST);
        let code = format!("mgpa_{i:064x}");
        let r = token(h, &[("grant_type", "authorization_code"), ("code", &code), ("code_verifier", &"v".repeat(43)), ("redirect_uri", REDIRECT), ("client_id", &t.client_id)]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let r = token(h, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh), ("client_id", &t.client_id)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let t2 = login(h, &s.acme).await;
    assert_eq!(found(h, &t2.access, "refund").await, Ok(1));
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn made_up_api_keys_block_no_one_with_a_good_key() {
    let s = setup();
    let h = &s.app;
    let t = Tokens { client_id: client(h).await, access: String::new(), refresh: String::new() };
    // 40 made-up API keys on 10 pages: a person with a good key still gets the consent page.
    for _ in 0..10 {
        let (_, challenge) = pkce();
        let p = page(h, &t.client_id, &challenge).await;
        for j in 0..4 {
            let r = post_form(h, &p, &[("action", "check"), ("credential", &format!("mgp_madeup{j:040}"))]).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
        }
    }
    let (_, challenge) = pkce();
    let p = page(h, &t.client_id, &challenge).await;
    let r = post_form(h, &p, &[("action", "check"), ("credential", &s.acme)]).await;
    assert!(r.status == StatusCode::OK && r.body.contains("<h1>Let <bdi>Test Agent</bdi> read <bdi>acme</bdi>?</h1>"), "{} {}", r.status, r.body);
}

#[tokio::test]
async fn an_error_of_a_login_link_is_a_page_and_no_redirect() {
    let s = setup();
    let h = &s.app;
    let t = Tokens { client_id: client(h).await, access: String::new(), refresh: String::new() };
    let (_, challenge) = pkce();
    let no_type = authorize_path(&t.client_id, REDIRECT, &challenge, "st-1").replace("response_type=code&", "");
    let no_pkce = authorize_path(&t.client_id, REDIRECT, &challenge, "st-1").replace("code_challenge_method=S256", "code_challenge_method=plain");
    let wrong_resource = authorize_path(&t.client_id, REDIRECT, &challenge, "st-1").replace("resource=https", "resource=http");
    for path in [no_type, no_pkce, wrong_resource] {
        let r = h.send("GET", &path, &[], String::new()).await;
        assert!(r.status == StatusCode::BAD_REQUEST && r.header("location").is_empty() && r.body.contains("Nothing was sent to the app"), "{path}: {} {:?} {}", r.status, r.headers, r.body);
    }
}

/// Login links of an app that is not registered, or with a redirect URI it did not register, are not counted: 300 of
/// them in a minute (the limit of pages) leave a good link its page (re-check of the review of ANU-116).
#[tokio::test]
async fn made_up_login_links_use_up_no_page() {
    let s = setup();
    let h = &s.app;
    let client_id = client(h).await;
    let (_, challenge) = pkce();
    for i in 0..300 {
        let path = if i % 2 == 0 { authorize_path("mgpc_nobody", REDIRECT, &challenge, "s") } else { authorize_path(&client_id, "http://evil.example/cb", &challenge, "s") };
        assert_eq!(h.send("GET", &path, &[], String::new()).await.status, StatusCode::BAD_REQUEST, "{i}");
    }
    let _ = page(h, &client_id, &challenge).await;
}

#[tokio::test]
async fn an_unknown_token_never_waits_for_the_logins_file() {
    let s = setup();
    let h = &s.app;
    let t2 = login(h, &s.acme).await;
    // The lock of the logins file is held (an admin command that hangs): unknown tokens are answered at once.
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(s.dir.path().join("mcp-logins.json.lock")).unwrap();
    lock.lock().unwrap();
    let quick = std::time::Duration::from_secs(5);
    let r = tokio::time::timeout(quick, token(h, &[("grant_type", "refresh_token"), ("refresh_token", &format!("mgpr_{:064x}", 7))])).await.expect("an unknown refresh token waited for the file");
    assert_eq!(r.json()["error"], "invalid_grant");
    let form_type = [("content-type", "application/x-www-form-urlencoded".to_string())];
    let revoke = h.send("POST", "/oauth/revoke", &form_type, form(&[("token", &format!("mgpo_{:064x}", 7))]));
    assert_eq!(tokio::time::timeout(quick, revoke).await.expect("an unknown token's revocation waited for the file").status, StatusCode::OK);
    lock.unlock().unwrap();
    assert_eq!(found(h, &t2.access, "refund").await, Ok(1));
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn with_no_keys_or_no_public_url_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    write_store(&dir.path().join("store"), json!([{"traceId": "a1", "spanId": "a1r", "kind": "agent_run", "startedAt": 1000, "input": "acme refund"}]));
    let store = Arc::new(Store::open(dir.path().join("store"), opts()).unwrap());
    let oauth = Arc::new(OAuth::open(PUBLIC, dir.path().join("mcp-logins.json"), true).unwrap());
    // No keys (a laptop): the login is not served even when given, and /mcp answers with no key, as before.
    let h = &Oneshot(Server::new(store.clone(), 16 << 20).with_mcp().with_oauth(oauth.clone()).http());
    for path in ["/.well-known/oauth-protected-resource/mcp", "/.well-known/oauth-authorization-server", "/oauth/authorize"] {
        assert_eq!(h.send("GET", path, &[], String::new()).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(found(h, "anything", "refund").await, Ok(1));
    // Keys and no login: /mcp as before (401 with a plain `Bearer`), no metadata.
    let (key, line) = new_key("default", "read").unwrap();
    std::fs::write(dir.path().join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(Keys::open(dir.path().join("keys.jsonl"), true).unwrap());
    let h = &Oneshot(Server::new(store.clone(), 16 << 20).with_keys(keys.clone()).with_mcp().http());
    let r = mcp_call(h, "mgpo_00", &[], "refund").await;
    assert_eq!((r.status, r.header("www-authenticate")), (StatusCode::UNAUTHORIZED, "Bearer"));
    assert_eq!(h.send("GET", "/.well-known/oauth-protected-resource/mcp", &[], String::new()).await.status, StatusCode::NOT_FOUND);
    assert_eq!(found(h, &key, "refund").await, Ok(1));
    // One store with the login: a key of `default` logs in; a login code of a named tenant is refused there.
    let h = &Oneshot(Server::new(store, 16 << 20).with_keys(keys).with_mcp().with_oauth(oauth.clone()).http());
    let t = login(h, &key).await;
    assert_eq!(found(h, &t.access, "refund").await, Ok(1));
    let (code, _) = run_cli("login-code", &["--tenant", "acme", "--logins-file", dir.path().join("mcp-logins.json").to_str().unwrap()]);
    oauth.reload().unwrap();
    let client_id = client(h).await;
    let p = page(h, &client_id, &pkce().1).await;
    assert_eq!(post_form(h, &p, &[("action", "check"), ("credential", code.trim())]).await.status, StatusCode::UNAUTHORIZED);
}

// Limits per caller (ANU-117): one caller (an IPv4 address, or the /64 of an IPv6 one) cannot use up the minute of
// the others. The four tests below failed on the code with only the limits of the whole server.

/// `GET` of a valid login link of `client_id`: its status, and whether it set the page's cookie.
async fn open_page<H: Http>(h: &H, client_id: &str, extra: &[(&str, String)]) -> Resp {
    let (_, challenge) = pkce();
    h.send("GET", &authorize_path(client_id, REDIRECT, &challenge, "st-1"), extra, String::new()).await
}

fn has_page(r: &Resp) -> bool {
    r.status == StatusCode::OK && r.header("set-cookie").contains("mgp_login_")
}

/// The answer of a limit: static, no address, nothing to follow, and the minute to wait.
fn limited(r: &Resp, never: &[&str]) {
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.body);
    assert_eq!((r.header("retry-after"), r.header("cache-control")), ("60", "no-store"));
    assert!(r.headers.get("location").is_none() && r.headers.get("set-cookie").is_none(), "{:?}", r.headers);
    for n in never {
        assert!(!r.body.contains(n), "the answer names {n}: {}", r.body);
    }
}

#[tokio::test]
async fn one_caller_cannot_use_up_the_login_pages_of_others() {
    let s = setup();
    let client_id = client(&s.app.from("192.0.2.200:5000")).await;
    let (a, b) = (s.app.from("192.0.2.1:40000"), s.app.from("198.51.100.7:40000"));
    let mut answers = Vec::new();
    for _ in 0..300 {
        answers.push(open_page(&a, &client_id, &[]).await);
    }
    // B first: a page with its cookie, after all 300 of A.
    assert!(has_page(&open_page(&b, &client_id, &[]).await), "another caller got no login page");
    assert_eq!(answers.iter().take(30).filter(|r| has_page(r)).count(), 30);
    for r in &answers[30..] {
        limited(r, &["192.0.2.1", "198.51.100.7"]);
    }
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn forwarding_headers_of_a_caller_that_is_no_trusted_proxy_change_nothing() {
    // No --trusted-proxy, and proxies that are not this peer.
    for s in [setup(), setup_trusting(&["10.0.0.0/8", "192.0.2.3", "2001:db8::/32"])] {
        forged_headers_change_nothing(s).await;
    }
}

async fn forged_headers_change_nothing(s: Setup) {
    let client_id = client(&s.app.from("192.0.2.200:5000")).await;
    let forged = |i: usize| -> Vec<(&'static str, String)> {
        match i % 5 {
            0 => vec![("x-forwarded-for", format!("203.0.113.{i}"))],
            1 => vec![("forwarded", format!("for=198.51.100.{i}"))],
            2 => vec![("x-forwarded-for", format!("203.0.113.{i}")), ("forwarded", format!("for=\"[2001:db8::{i:x}]:443\""))],
            3 => vec![("x-forwarded-for", "not an address,,".into()), ("forwarded", "for=unknown;for=\"[::1".into())],
            _ => vec![("x-forwarded-for", format!("10.0.0.{i}, 203.0.113.{i}")), ("x-forwarded-for", format!("[2001:db8::{i:x}]:80"))],
        }
    };
    // One address, another source port and other headers each time: still one caller.
    for i in 0..30 {
        let r = open_page(&s.app.from(&format!("192.0.2.1:{}", 40000 + i)), &client_id, &forged(i)).await;
        assert!(has_page(&r), "{i}: {} {}", r.status, r.body);
    }
    limited(&open_page(&s.app.from("192.0.2.1:41000"), &client_id, &forged(7)).await, &["203.0.113", "192.0.2.1"]);
    assert!(has_page(&open_page(&s.app.from("192.0.2.2:41000"), &client_id, &forged(7)).await), "another caller");
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn one_caller_cannot_use_up_the_registrations_of_others() {
    let s = setup();
    let a = s.app.from("192.0.2.1:40000");
    for i in 0..10 {
        assert_eq!(register(&a, &[CALLBACK]).await.status, StatusCode::CREATED, "{i}");
    }
    let r = register(&a, &[CALLBACK]).await;
    limited(&r, &["192.0.2.1"]);
    assert_eq!(r.json()["error"], "temporarily_unavailable");
    assert_eq!(register(&s.app.from("198.51.100.7:40000"), &[CALLBACK]).await.status, StatusCode::CREATED, "another caller");
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn one_caller_cannot_use_up_the_wrong_login_codes_of_others() {
    let s = setup();
    let file = s.dir.path().join("mcp-logins.json");
    let (code, _) = run_cli("login-code", &["--tenant", "acme", "--logins-file", file.to_str().unwrap()]);
    s.oauth.reload().unwrap();
    let (a, b) = (s.app.from("192.0.2.1:40000"), s.app.from("198.51.100.7:40000"));
    let client_id = client(&a).await;
    // 5 wrong codes of A: 4 answers 401, and the fifth ends the page.
    let p = page(&a, &client_id, &pkce().1).await;
    for i in 1..=5 {
        let r = post_form(&a, &p, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await;
        assert_eq!(r.status, if i == 5 { StatusCode::BAD_REQUEST } else { StatusCode::UNAUTHORIZED }, "{i}: {}", r.body);
    }
    // A fresh page of A: a code is not even looked at now, a good one neither; the page is not used up by it.
    let p = page(&a, &client_id, &pkce().1).await;
    for _ in 0..6 {
        limited(&post_form(&a, &p, &[("action", "check"), ("credential", code.trim())]).await, &["192.0.2.1", code.trim()]);
    }
    // A good API key still works there, and B logs in with the code.
    assert_eq!(post_form(&a, &p, &[("action", "check"), ("credential", &s.acme)]).await.status, StatusCode::OK);
    let p = page(&b, &client_id, &pkce().1).await;
    let r = post_form(&b, &p, &[("action", "check"), ("credential", code.trim())]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(s.tenants.close_all());
}

fn binary_cmd(dir: &Path, public: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--tenants-dir", dir.join("tenants").to_str().unwrap(), "--auth", "keys", "--keys-file", dir.join("conf/keys.jsonl").to_str().unwrap(), "--public-url", public, "--durability", "none", "--no-ui"]);
    cmd
}

/// Stops the server with SIGKILL (no clean stop: a login is in the file when its answer goes out) and returns all it
/// wrote to stderr.
fn stop(mut s: common::Started) -> String {
    s.child.kill().unwrap();
    s.child.wait().unwrap();
    s.err.join().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_binary_keeps_logins_across_a_restart_and_the_admin_commands_reach_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    two_tenants(d);
    std::fs::create_dir_all(d.join("conf")).unwrap();
    let (acme, line) = new_key("acme", "read").unwrap();
    std::fs::write(d.join("conf/keys.jsonl"), format!("{line}\n")).unwrap();
    let srv = common::start(binary_cmd(d, PUBLIC));
    let h = Binary::new(srv.http);
    let t = login(&h, &acme).await;
    assert_eq!(found(&h, &t.access, "refund").await, Ok(1));
    let logins = d.join("conf/mcp-logins.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&logins).unwrap().permissions().mode() & 0o777, 0o600, "the login file is mode 600");
    }
    let log = stop(srv);
    assert!(log.contains(&format!("MCP browser login: agents connect to {PUBLIC}/mcp")), "{log}");
    assert!(log.contains("MCP login ml_") && !log.contains(&t.access) && !log.contains(&acme), "a login is logged, never a token or key: {log}");

    // After a restart: the token and the refresh token still work.
    let srv = common::start(binary_cmd(d, PUBLIC));
    let h = Binary::new(srv.http);
    assert_eq!(found(&h, &t.access, "refund").await, Ok(1));
    let r = token(&h, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh), ("client_id", &t.client_id)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let access = r.json()["access_token"].as_str().unwrap().to_string();
    // The admin commands of the binary: a code (with --keys-file: the default file), the list, a revocation the
    // running server sees within a few seconds.
    let bin = env!("CARGO_BIN_EXE_magpie-server");
    let out = Command::new(bin).args(["mcp", "login-code", "--tenant", "globex", "--keys-file", d.join("conf/keys.jsonl").to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let code = String::from_utf8(out.stdout).unwrap().trim().to_string();
    assert!(String::from_utf8_lossy(&out.stderr).contains("works once"));
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await; // the server reads the file every 2 s
    let g = login(&h, &code).await;
    assert_eq!(found(&h, &g.access, "globex").await, Ok(1));
    let out = Command::new(bin).args(["mcp", "logins", "--logins-file", logins.to_str().unwrap()]).output().unwrap();
    let list = String::from_utf8(out.stdout).unwrap();
    assert!(list.starts_with("ID\tTENANT\tAPP") && list.lines().count() == 3 && list.contains("code lc_"), "{list}");
    let id = list.lines().find(|l| l.contains("\tglobex\t")).unwrap().split('\t').next().unwrap().to_string();
    let out = Command::new(bin).args(["mcp", "revoke", &id, "--logins-file", logins.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success());
    let mut ended = false;
    for _ in 0..30 {
        if found(&h, &g.access, "globex").await == Err(StatusCode::UNAUTHORIZED) {
            ended = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert!(ended, "the running server ended the login");
    assert_eq!(found(&h, &access, "refund").await, Ok(1), "the other login goes on");
    stop(srv);

    // A new --public-url: the old logins are for another audience (RFC 8707) and are refused.
    let srv = common::start(binary_cmd(d, "https://other.example.com"));
    let h = Binary::new(srv.http);
    assert_eq!(found(&h, &access, "refund").await, Err(StatusCode::UNAUTHORIZED));
    stop(srv);
}

/// The flags: the login needs --auth keys (not trusted-header, not none), MCP, an https URL (http only on
/// loopback), no path; a folder the server cannot write stops the start.
#[test]
fn the_flags_of_the_login_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir_all(d.join("conf")).unwrap();
    std::fs::write(d.join("conf/keys.jsonl"), format!("{}\n", new_key("acme", "read").unwrap().1)).unwrap();
    let bin = env!("CARGO_BIN_EXE_magpie-server");
    let tenants = d.join("tenants");
    let run = |args: &[&str]| {
        let out = Command::new(bin).args(args).args(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let keys = d.join("conf/keys.jsonl");
    let (t, k) = (tenants.to_str().unwrap(), keys.to_str().unwrap());
    for (args, want) in [
        (vec!["--tenants-dir", t, "--auth", "trusted-header", "--public-url", PUBLIC], "does not work with --auth trusted-header"),
        (vec!["--dir", t, "--public-url", PUBLIC], "needs --auth keys"),
        (vec!["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--public-url", PUBLIC, "--no-mcp"], "--no-mcp"),
        (vec!["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--public-url", "http://magpie.example.com"], "not this computer"),
        (vec!["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--public-url", "https://magpie.example.com/magpie"], "has a path"),
        (vec!["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--logins-file", "x.json"], "--logins-file is for --public-url"),
        (vec!["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--trusted-proxy", "10.0.0.1"], "--trusted-proxy is for --public-url"),
    ] {
        let (code, err) = run(&args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
    }
    // A value of --trusted-proxy that is no address or network: one message, which never quotes it.
    for bad in ["proxy.internal.example", "10.0.0.1/8", "0.0.0.0/0", "[::1]:80", "10.0.0.1,10.0.0.2", ""] {
        for args in [vec!["--trusted-proxy", bad], vec![]] {
            let flag = format!("--trusted-proxy={bad}");
            let args = if args.is_empty() { vec![flag.as_str()] } else { args };
            let (code, err) = run(&[&["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--public-url", PUBLIC, "--trusted-proxy", "10.0.0.0/8"][..], &args].concat());
            assert_eq!(code, Some(2), "{args:?}: {err}");
            assert!(err.contains("--trusted-proxy needs an IP address or a network in CIDR notation"), "{args:?}: {err}");
            assert!(bad.is_empty() || !err.contains(bad), "the message quotes the value: {err}");
        }
    }
    assert!(!tenants.exists() && !d.join("conf/mcp-logins.json").exists(), "a refused start made no file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ro = d.join("ro");
        std::fs::create_dir_all(&ro).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
        let file = ro.join("mcp-logins.json");
        let (code, err) = run(&["--tenants-dir", t, "--auth", "keys", "--keys-file", k, "--public-url", PUBLIC, "--logins-file", file.to_str().unwrap()]);
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(code, Some(1), "{err}");
        assert!(err.contains("Give --logins-file <path> in a folder this server can write"), "{err}");
    }
}

/// A request through a trusted proxy (`10.0.0.1`) for `client`, with `X-Forwarded-For`.
fn via(xff: &str) -> Vec<(&'static str, String)> {
    vec![("x-forwarded-for", xff.to_string())]
}

#[tokio::test]
async fn a_trusted_proxy_names_the_caller() {
    let s = setup_trusting(&["10.0.0.0/8", "fd00::/8"]);
    let proxy = s.app.from("10.0.0.1:40000");
    let client_id = client(&s.app.from("192.0.2.200:5000")).await;
    // Each caller behind the proxy has its own 30 pages, by either header.
    for i in 0..30 {
        assert!(has_page(&open_page(&proxy, &client_id, &via("203.0.113.9")).await), "{i}");
    }
    limited(&open_page(&proxy, &client_id, &via("203.0.113.9")).await, &["203.0.113.9", "10.0.0.1"]);
    limited(&open_page(&proxy, &client_id, &[("forwarded", "for=203.0.113.9".into())]).await, &["203.0.113.9"]);
    // A forged left part does not change the caller: the first untrusted from the right is the one.
    limited(&open_page(&proxy, &client_id, &via("198.51.100.1, 203.0.113.9")).await, &["198.51.100.1"]);
    limited(&open_page(&proxy, &client_id, &via("203.0.113.9, 10.9.9.9")).await, &[]);
    assert!(has_page(&open_page(&proxy, &client_id, &via("203.0.113.10")).await));
    assert!(has_page(&open_page(&proxy, &client_id, &[("forwarded", "for=203.0.113.11;proto=https".into())]).await));
    assert!(has_page(&open_page(&proxy, &client_id, &[("x-forwarded-for", "203.0.113.12".into()), ("forwarded", "for=\"203.0.113.12:4711\"".into())]).await), "two families, one address");
    // With no header the proxy itself is the caller; through an IPv6 proxy too.
    assert!(has_page(&open_page(&proxy, &client_id, &[]).await));
    assert!(has_page(&open_page(&s.app.from("[fd00::1]:443"), &client_id, &via("203.0.113.13")).await));
    // IPv6: one /64 is one caller, whatever its host bits; the next /64 is another.
    for i in 0..30 {
        assert!(has_page(&open_page(&proxy, &client_id, &via(&format!("2001:db8:1:2::{:x}", i + 1))).await), "{i}");
    }
    limited(&open_page(&proxy, &client_id, &via("2001:db8:1:2:ffff::1")).await, &["2001:db8"]);
    assert!(has_page(&open_page(&proxy, &client_id, &via("[2001:db8:1:3::1]:80")).await));
    assert!(s.tenants.close_all());
}

/// Forwarding headers of a trusted proxy that name no caller: a static 400 that counts nothing, on every path.
#[tokio::test]
async fn unreadable_forwarding_of_a_trusted_proxy_is_refused_and_counts_nothing() {
    let s = setup_trusting(&["10.0.0.0/8"]);
    let proxy = s.app.from("10.0.0.1:40000");
    let file = s.dir.path().join("mcp-logins.json");
    let (code, _) = run_cli("login-code", &["--tenant", "acme", "--logins-file", file.to_str().unwrap()]);
    s.oauth.reload().unwrap();
    let bad: [Vec<(&'static str, String)>; 5] = [
        via("nonsense-7f3a"),
        via("10.0.0.9"),
        via(""),
        vec![("x-forwarded-for", "203.0.113.9".into()), ("forwarded", "for=203.0.113.8".into())],
        vec![("forwarded", format!("for=203.0.113.9;ext=\"{}\"", "x".repeat(4100)))],
    ];
    let quiet = |r: &Resp| {
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
        assert!(r.headers.get("retry-after").is_none() && r.headers.get("location").is_none() && r.headers.get("set-cookie").is_none(), "{:?}", r.headers);
        for n in ["nonsense-7f3a", "203.0.113", "10.0.0", "xxxx"] {
            assert!(!r.body.contains(n), "the answer names {n}: {}", r.body);
        }
    };
    // Registrations: 70 refused (more than the 60 of the whole server), then a caller still has its 10.
    for i in 0..70 {
        let r = register(&proxy.with(bad[i % 5].clone()), &[CALLBACK]).await;
        quiet(&r);
        assert_eq!((r.json()["error"].as_str(), r.header("cache-control")), (Some("invalid_request"), "no-store"));
    }
    for _ in 0..10 {
        assert_eq!(register(&proxy.with(via("203.0.113.9")), &[CALLBACK]).await.status, StatusCode::CREATED);
    }
    let client_id = client(&proxy).await;
    // Pages: 310 refused (more than the 300 of the whole server), then a caller still has its 30.
    for i in 0..310 {
        let r = open_page(&proxy, &client_id, &bad[i % 5]).await;
        quiet(&r);
        assert!(r.body.contains("forwarding headers"), "{}", r.body);
    }
    for _ in 0..30 {
        assert!(has_page(&open_page(&proxy, &client_id, &via("198.51.100.5")).await));
    }
    // The login form: refused before the code is looked at, and no try of the page (10 > 5).
    let r = open_page(&proxy, &client_id, &via("198.51.100.6")).await;
    let p = Page { request: field(&r.body, "request"), csrf: field(&r.body, "csrf"), cookie: r.header("set-cookie").split(';').next().unwrap().to_string() };
    let headers = |extra: &[(&'static str, String)]| [vec![("content-type", "application/x-www-form-urlencoded".to_string()), ("cookie", p.cookie.clone())], extra.to_vec()].concat();
    let body = |credential: &str| form(&[("request", &p.request), ("csrf", &p.csrf), ("action", "check"), ("credential", credential)]);
    for i in 0..10 {
        let r = proxy.send("POST", "/oauth/authorize", &headers(&bad[i % 5]), body("ABCD-EFGH-JKMN")).await;
        quiet(&r);
    }
    // A key does not need the caller: it is checked whatever the headers. A wrong one is the first try of the page.
    let r = proxy.send("POST", "/oauth/authorize", &headers(&bad[0]), body(&format!("mgp_madeup{:040}", 3))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    let r = proxy.send("POST", "/oauth/authorize", &headers(&bad[0]), body(&s.acme)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = proxy.send("POST", "/oauth/authorize", &headers(&via("198.51.100.6")), body(code.trim())).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(s.tenants.close_all());
}

#[tokio::test]
async fn the_whole_server_still_bounds_many_callers() {
    let s = setup();
    let at = |s: &Setup, i: usize| s.app.from(&format!("192.0.2.{}:40000", i + 1));
    // Registrations: 15 of caller 0 (5 refused: they count nothing), 10 each of 5 more, then the server is full.
    for i in 0..15 {
        let r = register(&at(&s, 0), &[CALLBACK]).await;
        if i < 10 { assert_eq!(r.status, StatusCode::CREATED) } else { limited(&r, &["192.0.2"]) }
    }
    for c in 1..6 {
        for _ in 0..10 {
            assert_eq!(register(&at(&s, c), &[CALLBACK]).await.status, StatusCode::CREATED, "{c}");
        }
    }
    limited(&register(&at(&s, 6), &[CALLBACK]).await, &["192.0.2"]);
    // A body that is no registration counts; a body that is not JSON (415) does not.
    let s = setup();
    let a = s.app.from("192.0.2.1:1");
    for _ in 0..20 {
        let r = a.send("POST", "/oauth/register", &[("content-type", "text/plain".into())], "{}".into()).await;
        assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    for _ in 0..10 {
        let r = a.send("POST", "/oauth/register", &[("content-type", "application/json".into())], "{not json".into()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    limited(&register(&a, &[CALLBACK]).await, &[]);
    // Pages: 30 each of 10 callers, then the server is full for an 11th.
    let client_id = client(&s.app.from("198.51.100.1:1")).await;
    for c in 0..10 {
        for _ in 0..30 {
            assert!(has_page(&open_page(&at(&s, c), &client_id, &[]).await), "{c}");
        }
    }
    limited(&open_page(&at(&s, 10), &client_id, &[]).await, &["192.0.2"]);
    // Wrong login codes: 5 each of 6 callers, then the server is full for a 7th; its good key still works.
    let s = setup();
    let client_id = client(&s.app.from("198.51.100.1:1")).await;
    for c in 0..6 {
        let p = page(&at(&s, c), &client_id, &pkce().1).await;
        for i in 1..=5 {
            let r = post_form(&at(&s, c), &p, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await;
            assert_eq!(r.status, if i == 5 { StatusCode::BAD_REQUEST } else { StatusCode::UNAUTHORIZED }, "{c} {i}");
        }
    }
    let p = page(&at(&s, 6), &client_id, &pkce().1).await;
    limited(&post_form(&at(&s, 6), &p, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await, &["192.0.2"]);
    assert_eq!(post_form(&at(&s, 6), &p, &[("action", "check"), ("credential", &s.acme)]).await.status, StatusCode::OK);
    assert!(s.tenants.close_all());
}

/// Only a wrong login code counts: not a good code, a forged form, a wrong key or a token request.
#[tokio::test]
async fn only_wrong_login_codes_count() {
    let s = setup();
    let file = s.dir.path().join("mcp-logins.json");
    let (code, _) = run_cli("login-code", &["--tenant", "acme", "--logins-file", file.to_str().unwrap()]);
    s.oauth.reload().unwrap();
    let a = s.app.from("192.0.2.1:40000");
    let client_id = client(&a).await;
    let p = page(&a, &client_id, &pkce().1).await;
    for _ in 0..8 {
        assert_eq!(post_form(&a, &p, &[("action", "check"), ("credential", code.trim())]).await.status, StatusCode::OK, "a good code");
    }
    let p = page(&a, &client_id, &pkce().1).await;
    let forged = Page { request: p.request.clone(), csrf: "0".repeat(64), cookie: p.cookie.clone() };
    for _ in 0..8 {
        assert_eq!(post_form(&a, &forged, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await.status, StatusCode::FORBIDDEN, "a forged form");
    }
    for _ in 0..3 {
        let p = page(&a, &client_id, &pkce().1).await;
        for _ in 0..4 {
            assert_eq!(post_form(&a, &p, &[("action", "check"), ("credential", &format!("mgp_madeup{:040}", 1))]).await.status, StatusCode::UNAUTHORIZED, "a wrong key");
        }
    }
    for i in 0..20 {
        assert_eq!(token(&a, &[("grant_type", "authorization_code"), ("code", &format!("mgpa_{i:064x}")), ("code_verifier", &"v".repeat(43)), ("redirect_uri", REDIRECT), ("client_id", &client_id)]).await.status, StatusCode::BAD_REQUEST);
    }
    // All 5 wrong codes of the minute are still there: 4 answers 401 and the fifth ends the page, none 429.
    let p = page(&a, &client_id, &pkce().1).await;
    for i in 1..=5 {
        let r = post_form(&a, &p, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await;
        assert_eq!(r.status, if i == 5 { StatusCode::BAD_REQUEST } else { StatusCode::UNAUTHORIZED }, "{i}: {}", r.body);
    }
    // A 429 is no try: 10 of them on a fresh page, then a wrong key is its first try (not the 11th: the page goes
    // on), and the good key approves on it.
    let p = page(&a, &client_id, &pkce().1).await;
    for _ in 0..10 {
        limited(&post_form(&a, &p, &[("action", "check"), ("credential", "ABCD-EFGH-JKMN")]).await, &["192.0.2.1"]);
    }
    assert_eq!(post_form(&a, &p, &[("action", "check"), ("credential", &format!("mgp_madeup{:040}", 2))]).await.status, StatusCode::UNAUTHORIZED);
    let r = post_form(&a, &p, &[("action", "check"), ("credential", &s.acme)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(code_of(&post_form(&a, &p, &[("action", "allow")]).await).len(), 69);
    assert!(s.tenants.close_all());
}

/// One HTTP/1.1 connection, kept open: every request on it comes from the same peer.
struct Conn(std::io::BufReader<std::net::TcpStream>, u16);

impl Conn {
    fn open(port: u16) -> Conn {
        Conn(std::io::BufReader::new(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap()), port)
    }

    /// `GET path` with `headers`: the status, the head in lower case, and the body.
    fn get(&mut self, path: &str, headers: &[(&str, &str)]) -> (u16, String, String) {
        use std::io::{BufRead, Read, Write};
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", self.1);
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        self.0.get_mut().write_all(format!("{req}\r\n").as_bytes()).unwrap();
        let mut head = String::new();
        loop {
            let mut line = String::new();
            assert!(self.0.read_line(&mut line).unwrap() > 0, "the server closed the connection");
            if line == "\r\n" {
                break;
            }
            head += &line.to_ascii_lowercase();
        }
        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).expect("a content-length").trim().parse().unwrap();
        let mut body = vec![0; len];
        self.0.read_exact(&mut body).unwrap();
        (head[9..12].parse().unwrap(), head, String::from_utf8(body).unwrap())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_binary_reads_forwarding_headers_only_from_a_trusted_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    two_tenants(d);
    std::fs::create_dir_all(d.join("conf")).unwrap();
    std::fs::write(d.join("conf/keys.jsonl"), format!("{}\n", new_key("acme", "read").unwrap().1)).unwrap();
    // This test is the proxy, on loopback: three values, in both forms of the flag.
    let mut cmd = binary_cmd(d, PUBLIC);
    cmd.args(["--trusted-proxy", "127.0.0.1", "--trusted-proxy=::1", "--trusted-proxy", "10.0.0.0/8"]);
    let srv = common::start(cmd);
    let row = srv.line.lines().find(|l| l.trim_start().starts_with("MCP proxies")).unwrap_or_else(|| panic!("no row: {}", srv.line));
    assert_eq!(row, "  MCP proxies  3 trusted (--trusted-proxy); the MCP login limits count the caller that their forwarding headers name");
    let client_id = client(&Binary::new(srv.http)).await;
    let path = || authorize_path(&client_id, REDIRECT, &pkce().1, "st-1");
    // One connection: each request is resolved by its own headers.
    let mut conn = Conn::open(srv.http);
    for i in 0..30 {
        assert_eq!(conn.get(&path(), &[("x-forwarded-for", "203.0.113.9")]).0, 200, "{i}");
    }
    let (status, head, body) = conn.get(&path(), &[("x-forwarded-for", "203.0.113.9")]);
    assert_eq!(status, 429, "{body}");
    assert!(head.contains("retry-after: 60\r\n") && head.contains("cache-control: no-store\r\n") && !head.contains("set-cookie") && !head.contains("location"), "{head}");
    assert!(!body.contains("203.0.113") && !body.contains("127.0.0.1"), "{body}");
    assert_eq!(conn.get(&path(), &[("forwarded", "for=203.0.113.10")]).0, 200, "another caller on the same connection");
    assert_eq!(conn.get(&path(), &[]).0, 200, "with no header the proxy is the caller");
    let (status, head, body) = conn.get(&path(), &[("x-forwarded-for", "nonsense-7f3a")]);
    assert!(status == 400 && !body.contains("nonsense-7f3a") && !head.contains("retry-after"), "{status} {head} {body}");
    assert_eq!(conn.get(&path(), &[("x-forwarded-for", "203.0.113.11")]).0, 200, "the connection is still open");
    let log = stop(srv);
    let file = std::fs::read_to_string(d.join("conf/mcp-logins.json")).unwrap();
    for n in ["203.0.113", "nonsense-7f3a", "10.0.0.0"] {
        assert!(!log.contains(n) && !file.contains(n), "{n} is in the log or the logins file: {log}");
    }

    // With no --trusted-proxy: no row, and the headers name no one: all is one caller, 127.0.0.1.
    let srv = common::start(binary_cmd(d, PUBLIC));
    assert!(!srv.line.contains("MCP proxies"), "{}", srv.line);
    let mut conn = Conn::open(srv.http);
    for i in 0..30 {
        assert_eq!(conn.get(&path(), &[("x-forwarded-for", &format!("203.0.113.{i}"))]).0, 200, "{i}");
    }
    assert_eq!(conn.get(&path(), &[("x-forwarded-for", "198.51.100.1")]).0, 429);
    assert_eq!(conn.get(&path(), &[("x-forwarded-for", "nonsense")]).0, 429, "not read: no 400");
    stop(srv);
}
