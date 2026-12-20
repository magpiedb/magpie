//! The MCP browser login (ANU-116): a small OAuth 2.1 authorization server on the HTTP port, so an AI agent connects
//! to `/mcp` by its URL alone. `claude mcp add --transport http magpie https://magpie.example.com/mcp`: the agent
//! gets a 401 that points at this server's metadata, registers itself, opens the browser on the consent page, the
//! person approves once with an API key that has the `read` right (or a one-time login code from an admin), and the
//! agent gets its own read-only token for that tenant. README "MCP", "Log in from the browser".
//!
//! On only with `--auth keys` and `--public-url` (the https address clients use: the `issuer` and the `resource` of
//! the metadata). What it follows (2026-12-11), from the MCP authorization spec 2025-11-25 and 2026-07-28:
//! - `/mcp` is an OAuth 2.1 resource server: a request with no credential gets `401` with
//!   `WWW-Authenticate: Bearer resource_metadata="..."` (RFC 9728 §5.1); the Protected Resource Metadata is at
//!   `/.well-known/oauth-protected-resource/mcp` (and at the root, for the resource of the whole server).
//! - Authorization Server Metadata (RFC 8414) at `/.well-known/oauth-authorization-server`; `issuer` is the public
//!   URL; `iss` in every authorization response (RFC 9207: Codex checks it).
//! - Registration: Dynamic Client Registration (RFC 7591) at `/oauth/register`. Client ID Metadata Documents are not
//!   offered (`client_id_metadata_document_supported` absent): Claude Code, Codex, Cursor and VS Code then use DCR
//!   (their docs). A CIMD needs the server to fetch any https URL (SSRF guards, egress from a company network).
//! - Authorization code with PKCE `S256` only; exact redirect URIs, a loopback redirect with any port (RFC 8252 §7.3,
//!   for `127.0.0.1`, `[::1]` and `localhost`: Claude Code uses `localhost`), https, or an app's own scheme (Cursor
//!   registers `cursor://...`).
//! - Resource indicators (RFC 8707): `resource` must name this server's `/mcp` (or the server); the token's audience
//!   is the canonical URL of `/mcp`, checked at every use.
//! - Short access tokens (1 h), refresh tokens (30 days) rotated at every use; a rotated refresh token used again ends
//!   its login (reuse detection), except within `REUSE_GRACE` (two refreshes of one agent at once).
//! - Revocation (RFC 7009) at `/oauth/revoke`.
//!
//! Tokens: random 32 bytes, kept only as SHA-256 (`oauth_book.rs`). A token works only on `/mcp`, which only reads:
//! no token of this flow can write. The API key that approved a login is checked at every use: taken out of the key
//! file (or expired), the login ends. Static API keys on `/mcp` work as before.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use ring::digest::{digest, SHA256};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{now_ms, same, sha256_hex, Keys, DEFAULT_TENANT};
use crate::oauth_book::{self, Approver, Book, Login, Token};
use crate::oauth_caller::{self, Caller, Proxies};
use crate::oauth_page as page;
use crate::tenants::TENANT_HEADER;
use crate::{Failure, Server};

pub use crate::oauth_caller::{TrustedProxy, BAD_TRUSTED_PROXY};

/// The paths in the metadata (`routes` writes them as text: `openapi.rs` reads the routes from the source).
pub(crate) const PRM_MCP: &str = "/.well-known/oauth-protected-resource/mcp";
pub(crate) const REGISTER: &str = "/oauth/register";
pub(crate) const AUTHORIZE: &str = "/oauth/authorize";
pub(crate) const TOKEN: &str = "/oauth/token";
pub(crate) const REVOKE: &str = "/oauth/revoke";

/// The one scope: read the traces of the login's tenant through MCP.
pub const SCOPE: &str = "read";
/// Token prefixes: a token is told from an API key (`mgp_`) at a glance, by a person and by a secret scanner.
const ACCESS_PREFIX: &str = "mgpo_";
const REFRESH_PREFIX: &str = "mgpr_";
const CODE_PREFIX: &str = "mgpa_";
pub const ACCESS_MS: i64 = 3_600_000;
pub const REFRESH_MS: i64 = 30 * 86_400_000;
/// An authorization code is redeemed within this time (RFC 6749 §4.1.2: at most 10 minutes).
const CODE_TTL: Duration = Duration::from_secs(120);
/// A consent page is answered within this time.
const PENDING_TTL: Duration = Duration::from_secs(600);
/// Wrong keys or codes on one consent page before it ends.
pub(crate) const TRIES: u32 = 5;
/// A refresh token rotated less than this long ago, sent again: refused, and its login kept (two refreshes of one
/// agent at once). Later: the login ends (a stolen refresh token, RFC 9700 §4.14.2).
pub const REUSE_GRACE_MS: i64 = 30_000;
/// Consent pages and codes held in memory at once (the oldest goes).
const MAX_PENDING: usize = 1_000;
const MAX_GRANTS: usize = 1_000;
/// Rate limits per minute (D701, ANU-117): app registrations, consent pages opened, wrong login codes. Each has a
/// count per caller (`oauth_caller.rs`: an IPv4 address or an IPv6 /64), so one caller cannot use up the minute of
/// the others, and a count for the whole server (`_PER_MIN`), which bounds a caller with many addresses. Not wrong
/// API keys or tokens (256 random bits each): a count of those let anyone stop every login (review of ANU-116).
pub(crate) const REGISTER_PER_CALLER: u32 = 10;
pub(crate) const REGISTER_PER_MIN: u32 = 60;
pub(crate) const PAGES_PER_CALLER: u32 = 30;
pub(crate) const PAGES_PER_MIN: u32 = 300;
pub(crate) const WRONG_APPROVALS_PER_CALLER: u32 = 5;
pub(crate) const WRONG_APPROVALS_PER_MIN: u32 = 30;
/// The window of the rate limits: fixed, it starts again a minute after it started.
const WINDOW: Duration = Duration::from_secs(60);
/// A registration: at most this many redirect URIs, each of at most `MAX_REDIRECT_LEN` characters (Claude Code,
/// Codex and Cursor register one, VS Code two; each well under 255).
const MAX_REDIRECTS: usize = 8;
const MAX_REDIRECT_LEN: usize = 255;
/// The largest bodies: a form or a registration is small.
const FORM_BODY: usize = 16 << 10;
/// A login's last use is written to the file at most this often (it changes at every request).
const FLUSH_USED: Duration = Duration::from_secs(300);

/// The `--public-url`, checked: `https://host[:port]`, or `http://` on a loopback host; no path, query, user or
/// fragment. Returned in canonical form (lower case, no default port, no `/` at the end). The message never quotes
/// the value: it is in the admin's own command line.
pub fn public_url(s: &str) -> Result<String, String> {
    let bad = |why: &str| format!("--public-url {why}: give the address that MCP clients use, such as https://magpie.example.com (http only for 127.0.0.1, [::1] or localhost)");
    let u = reqwest::Url::parse(s.trim()).map_err(|_| bad("is not a URL"))?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad("has a user name or password"));
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err(bad("has a query or a fragment"));
    }
    if u.path() != "/" {
        return Err(bad("has a path: give the server its own host name or port (a path prefix behind a proxy is not supported)"));
    }
    let host = u.host_str().ok_or_else(|| bad("has no host"))?;
    match u.scheme() {
        "https" => {}
        "http" if loopback(host) => {}
        "http" => return Err(bad("is http on a host that is not this computer: the login needs https there (MCP spec, Communication Security)")),
        _ => return Err(bad("must start with https://")),
    }
    Ok(u.as_str().trim_end_matches('/').to_string())
}

fn loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The kind of a redirect URI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Back {
    /// https.
    Web,
    /// http on 127.0.0.1, [::1] or localhost: any port matches (RFC 8252 §7.3).
    Loopback,
    /// An app's own scheme (`cursor://...`, `com.example.app:/cb`, RFC 8252 §7.1).
    App,
}

/// Schemes that are never a redirect target: they run code, read files or are not a place an app listens.
const BAD_SCHEMES: [&str; 14] = ["javascript", "data", "vbscript", "file", "blob", "about", "filesystem", "view-source", "ws", "wss", "ftp", "mailto", "tel", "sms"];

/// Whether `s` may be registered as a redirect URI, and its kind. Err: why not (never quoting it).
pub(crate) fn redirect_kind(s: &str) -> Result<Back, &'static str> {
    if s.is_empty() || s.len() > MAX_REDIRECT_LEN || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("a redirect URI is 1 to 255 printable ASCII characters");
    }
    if s.contains('#') {
        return Err("a redirect URI has no fragment (RFC 6749 §3.1.2)");
    }
    let u = reqwest::Url::parse(s).map_err(|_| "a redirect URI must be an absolute URI")?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err("a redirect URI has no user name or password");
    }
    match u.scheme() {
        "https" if u.host_str().is_some() => Ok(Back::Web),
        "http" if u.host_str().is_some_and(loopback) => Ok(Back::Loopback),
        "http" | "https" => Err("an http redirect URI must be on 127.0.0.1, [::1] or localhost; any other host needs https"),
        s if s.len() < 2 || BAD_SCHEMES.contains(&s) => Err("this scheme cannot be a redirect URI"),
        _ => Ok(Back::App),
    }
}

/// Whether `asked` is one of `registered`: the same text, or for a loopback URI the same but for the port.
pub(crate) fn redirect_matches(registered: &[String], asked: &str) -> bool {
    registered.iter().any(|r| r == asked || loopback_same(r, asked))
}

fn loopback_same(registered: &str, asked: &str) -> bool {
    let (Ok(r), Ok(a)) = (reqwest::Url::parse(registered), reqwest::Url::parse(asked)) else { return false };
    // The asked URI in its normal form only: no second spelling of a path passes by the parse.
    a.as_str() == asked
        && r.scheme() == "http"
        && a.scheme() == "http"
        && r.host_str().is_some_and(loopback)
        && r.host_str() == a.host_str()
        && r.path() == a.path()
        && r.query() == a.query()
        && r.fragment().is_none()
        && a.fragment().is_none()
        && a.username().is_empty()
        && a.password().is_none()
}

/// The counts of one minute: of the whole server and of each caller. Only a counted event adds a caller, so the map
/// holds at most `total` callers: no caller is kept past its minute, and a refused request adds nothing.
struct Window {
    start: Instant,
    total: u32,
    by_caller: HashMap<Caller, u32>,
}

impl Window {
    fn roll(&mut self, now: Instant) {
        if now.saturating_duration_since(self.start) >= WINDOW {
            self.start = now;
            self.total = 0;
            self.by_caller.clear();
        }
    }
}

/// A count per minute, per caller and for the whole server, under one lock.
struct Limiter {
    per_caller: u32,
    total: u32,
    window: Mutex<Window>,
}

impl Limiter {
    fn new(per_caller: u32, total: u32) -> Limiter {
        Limiter::starting(per_caller, total, Instant::now())
    }

    fn starting(per_caller: u32, total: u32, start: Instant) -> Limiter {
        Limiter { per_caller, total, window: Mutex::new(Window { start, total: 0, by_caller: HashMap::new() }) }
    }

    /// The window at `now` (taken under the lock, so a later `now` never rolls back an earlier one), and whether
    /// `caller` may have one more: both counts under their limits.
    fn at(&self, caller: Caller, now: impl FnOnce() -> Instant) -> (std::sync::MutexGuard<'_, Window>, bool) {
        let mut w = self.window.lock().unwrap();
        w.roll(now());
        let allowed = w.total < self.total && w.by_caller.get(&caller).is_none_or(|n| *n < self.per_caller);
        (w, allowed)
    }

    fn charge(w: &mut Window, caller: Caller) {
        w.total += 1;
        *w.by_caller.entry(caller).or_insert(0) += 1;
    }

    /// Counts one for `caller`; false (and nothing counted) when either count of the minute is used up.
    fn hit(&self, caller: Caller) -> bool {
        self.hit_at(caller, Instant::now)
    }

    fn hit_at(&self, caller: Caller, now: impl FnOnce() -> Instant) -> bool {
        let (mut w, allowed) = self.at(caller, now);
        if allowed {
            Limiter::charge(&mut w, caller);
        }
        allowed
    }

    /// `check` if `caller` may have one more, and one counted only when it fails, all under the lock: two checks at
    /// once cannot both take the last place. None: a count is used up, and `check` was not run. `check` must not
    /// wait (no I/O, no await): every check of this limiter waits for it.
    fn count_failure<T, E>(&self, caller: Caller, check: impl FnOnce() -> Result<T, E>) -> Option<Result<T, E>> {
        self.count_failure_at(caller, Instant::now, check)
    }

    fn count_failure_at<T, E>(&self, caller: Caller, now: impl FnOnce() -> Instant, check: impl FnOnce() -> Result<T, E>) -> Option<Result<T, E>> {
        let (mut w, allowed) = self.at(caller, now);
        if !allowed {
            return None;
        }
        let r = check();
        if r.is_err() {
            Limiter::charge(&mut w, caller);
        }
        Some(r)
    }
}

/// A consent page in progress.
struct Pending {
    csrf: String,
    /// The name of this page's cookie, and the SHA-256 of its value.
    cookie_name: String,
    cookie: String,
    client_id: String,
    client_name: String,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    created: Instant,
    tries: u32,
    /// After a good key or code: who approves, and the tenant.
    approved: Option<(Approver, String)>,
}

/// An authorization code, held in memory until it is redeemed and then until it ends (to see it again: a replay).
struct Grant {
    client_id: String,
    client_name: String,
    redirect_uri: String,
    challenge: String,
    tenant: String,
    approver: Approver,
    expires: Instant,
    /// The login made with it, once redeemed.
    login: Option<String>,
}

/// The file as read, with an index of the access tokens and the apps.
struct Mem {
    book: Book,
    access: HashMap<String, usize>,
    clients: HashMap<String, usize>,
}

impl Mem {
    fn new(book: Book) -> Mem {
        let access = book.logins.iter().enumerate().map(|(i, l)| (l.access.sha256.clone(), i)).collect();
        let clients = book.clients.iter().enumerate().map(|(i, c)| (c.id.clone(), i)).collect();
        Mem { book, access, clients }
    }
}

/// The authorization server of one `magpie-server`.
pub struct OAuth {
    public: String,
    resource: String,
    one_store: bool,
    file: oauth_book::File,
    /// One change of the file at a time in this process (the `flock` keeps other processes out).
    writer: Mutex<()>,
    mem: RwLock<Mem>,
    seen: Mutex<Option<(std::time::SystemTime, u64)>>,
    /// The last use of each login since the file was last written (login id -> Unix ms).
    used: Mutex<HashMap<String, i64>>,
    flushed: Mutex<Instant>,
    /// By the SHA-256 of the page's request id, and of the code.
    pending: Mutex<HashMap<String, Pending>>,
    grants: Mutex<HashMap<String, Grant>>,
    registrations: Limiter,
    pages: Limiter,
    wrong_approvals: Limiter,
    /// `--trusted-proxy`: the peers whose forwarding headers name the caller (`oauth_caller.rs`).
    proxies: Proxies,
    /// The last error of `reload`, reported once.
    reload_error: Mutex<Option<String>>,
}

impl OAuth {
    /// The authorization server of `public_url` (`--public-url`), its logins in `file`. `one_store`: the server has one
    /// store (`--dir`), where every login is of tenant `default`. Makes the file if it is not there: a folder the
    /// server cannot write stops the start here.
    pub fn open(public_url: &str, file: impl Into<std::path::PathBuf>, one_store: bool) -> Result<OAuth, String> {
        let public = self::public_url(public_url)?;
        let file = oauth_book::File::new(file);
        let ((), book) = file.change(now_ms(), |_| ())?;
        let seen = file.stamp();
        Ok(OAuth {
            resource: format!("{public}{}", crate::mcp::PATH),
            public,
            one_store,
            file,
            writer: Mutex::new(()),
            mem: RwLock::new(Mem::new(book)),
            seen: Mutex::new(seen),
            used: Mutex::new(HashMap::new()),
            flushed: Mutex::new(Instant::now()),
            pending: Mutex::new(HashMap::new()),
            grants: Mutex::new(HashMap::new()),
            registrations: Limiter::new(REGISTER_PER_CALLER, REGISTER_PER_MIN),
            pages: Limiter::new(PAGES_PER_CALLER, PAGES_PER_MIN),
            wrong_approvals: Limiter::new(WRONG_APPROVALS_PER_CALLER, WRONG_APPROVALS_PER_MIN),
            proxies: Proxies::default(),
            reload_error: Mutex::new(None),
        })
    }

    /// The proxies in front of the server (`--trusted-proxy`) whose `X-Forwarded-For` and `Forwarded` name the caller
    /// of the limits. None by default: the caller is the peer of the connection, as `serve::http` gives it in
    /// `ConnectInfo`. A router served another way gives none (`into_make_service_with_connect_info::<SocketAddr>()`
    /// does): then every request is one caller, `Caller::Unknown`, whose count is full at the smaller limit of one
    /// caller.
    pub fn with_trusted_proxies(mut self, list: Vec<TrustedProxy>) -> OAuth {
        self.proxies = Proxies::new(list);
        self
    }

    /// The number of `--trusted-proxy` values.
    pub fn trusted_proxies(&self) -> usize {
        self.proxies.len()
    }

    /// The public URL (canonical) and the login file.
    pub fn public(&self) -> &str {
        &self.public
    }

    pub fn file(&self) -> &std::path::Path {
        self.file.path()
    }

    /// The number of logins now.
    pub fn logins(&self) -> usize {
        self.mem.read().unwrap().book.logins.len()
    }

    /// Reads the file again when it changed (an admin's code or revocation), and writes the last uses of the logins
    /// now and then. Called every 2 s by the binary. `Ok(Some(n))`: it changed, `n` logins. `Err`: once per bad file;
    /// the logins from before stay in use.
    pub fn reload(&self) -> Result<Option<usize>, String> {
        if self.flushed.lock().unwrap().elapsed() >= FLUSH_USED && !self.used.lock().unwrap().is_empty() {
            let _ = self.change(|_| ());
        }
        let stamp = self.file.stamp();
        if *self.seen.lock().unwrap() == stamp {
            return Ok(None);
        }
        let book = match self.file.read() {
            Ok(b) => b,
            Err(e) => {
                let mut last = self.reload_error.lock().unwrap();
                *self.seen.lock().unwrap() = stamp;
                if last.as_deref() == Some(e.as_str()) {
                    return Ok(None);
                }
                *last = Some(e.clone());
                return Err(e);
            }
        };
        *self.reload_error.lock().unwrap() = None;
        *self.seen.lock().unwrap() = stamp;
        let changed = self.mem.read().unwrap().book.generation != book.generation;
        if !changed {
            return Ok(None);
        }
        let n = book.logins.len();
        *self.mem.write().unwrap() = Mem::new(book);
        Ok(Some(n))
    }

    /// Changes the file (`oauth_book::File::change`, which blocks: call it off the async threads), with the last uses
    /// of the logins merged in, and keeps the new book in memory.
    fn change<R>(&self, f: impl FnOnce(&mut Book) -> R) -> Result<R, Failure> {
        let _one = self.writer.lock().unwrap();
        let used = std::mem::take(&mut *self.used.lock().unwrap());
        let res = self.file.change(now_ms(), |book| {
            for l in book.logins.iter_mut() {
                if let Some(t) = used.get(&l.id) {
                    l.last_used_ms = l.last_used_ms.max(*t);
                }
            }
            f(book)
        });
        match res {
            Ok((r, book)) => {
                *self.seen.lock().unwrap() = self.file.stamp();
                *self.flushed.lock().unwrap() = Instant::now();
                *self.mem.write().unwrap() = Mem::new(book);
                Ok(r)
            }
            Err(e) => {
                // The uses are not lost: back into the map for the next write.
                let mut back = self.used.lock().unwrap();
                for (k, v) in used {
                    back.entry(k).or_insert(v);
                }
                eprintln!("magpie-server: MCP login: {e}");
                Err((StatusCode::SERVICE_UNAVAILABLE, "the MCP login file cannot be written now: try again later".into()))
            }
        }
    }

    /// `change` on a blocking thread.
    async fn change_async<R: Send + 'static>(self: &Arc<Self>, f: impl FnOnce(&mut Book) -> R + Send + 'static) -> Result<R, Failure> {
        let me = self.clone();
        match tokio::task::spawn_blocking(move || me.change(f)).await {
            Ok(r) => r,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    /// `WWW-Authenticate` of a 401 on `/mcp` (RFC 9728 §5.1, RFC 6750 §3). `invalid`: a token was sent and refused.
    pub(crate) fn challenge(&self, invalid: bool) -> HeaderValue {
        let error = if invalid { "error=\"invalid_token\", " } else { "" };
        // The public URL is canonical (`public_url`): no quote or control character.
        HeaderValue::from_str(&format!("Bearer {error}resource_metadata=\"{}{PRM_MCP}\", scope=\"{SCOPE}\"", self.public)).expect("an ASCII header")
    }

    /// The tenant of an access token on `/mcp`, if it is known, not ended, for this server, and its approver still
    /// holds. `tenant`: the `x-magpie-tenant` header, if sent: it must name the login's tenant (else 403).
    pub(crate) fn check_access(&self, token: &str, keys: &Keys, tenant: Option<&[u8]>) -> Result<String, Failure> {
        let unauthorized = |m: &str| (StatusCode::UNAUTHORIZED, m.to_string());
        let hash = sha256_hex(token);
        let now = now_ms();
        let (id, login_tenant) = {
            let mem = self.mem.read().unwrap();
            // The lookup is by the SHA-256 of the token, never by the token: its time tells nothing of the token.
            let l = mem.access.get(&hash).map(|i| &mem.book.logins[*i]).filter(|l| same(l.access.sha256.as_bytes(), hash.as_bytes()));
            let l = l.ok_or_else(|| unauthorized("this MCP login token is not known: it was replaced, or its login was taken back. The agent logs in again"))?;
            if now >= l.access.expires_ms {
                return Err(unauthorized("this MCP login token has ended: the agent gets a new one with its refresh token"));
            }
            if l.resource != self.resource {
                return Err(unauthorized("this MCP login token is for another address of the server (--public-url changed): the agent logs in again"));
            }
            if !approver_holds(&l.approved_by, &l.tenant, keys) {
                return Err(unauthorized("the API key that approved this MCP login was taken back or has ended: the agent logs in again"));
            }
            (l.id.clone(), l.tenant.clone())
        };
        if tenant.is_some_and(|t| t != login_tenant.as_bytes()) {
            return Err((StatusCode::FORBIDDEN, format!("{TENANT_HEADER} is not the tenant of this MCP login")));
        }
        self.used.lock().unwrap().insert(id, now);
        Ok(login_tenant)
    }

    /// Whether `resource` (RFC 8707) names this server's `/mcp`, or the server.
    fn resource_ok(&self, resource: &str) -> bool {
        let Ok(u) = reqwest::Url::parse(resource) else { return false };
        if u.fragment().is_some() || u.query().is_some() || !u.username().is_empty() {
            return false;
        }
        let canon = u.as_str().trim_end_matches('/');
        canon == self.resource || canon == self.public
    }

    fn client(&self, id: &str) -> Option<oauth_book::Client> {
        let mem = self.mem.read().unwrap();
        mem.clients.get(id).map(|i| mem.book.clients[*i].clone())
    }
}

/// Whether the approver of a login still holds: the API key is still in the key file, not ended, with the `read`
/// right and the same tenant. A login code holds until an admin takes the login back.
fn approver_holds(a: &Approver, tenant: &str, keys: &Keys) -> bool {
    match a {
        Approver::Key { sha256 } => keys.read_tenant_of_hash(sha256).as_deref() == Some(tenant),
        Approver::Code { .. } => true,
    }
}

/// The token of `Authorization: Bearer mgpo_...`, if it is one of this flow. Any other value is an API key's case.
pub(crate) fn access_token(value: &[u8]) -> Option<&str> {
    let (scheme, rest) = std::str::from_utf8(value).ok()?.trim().split_once(' ')?;
    let t = rest.trim();
    (scheme.eq_ignore_ascii_case("bearer") && t.starts_with(ACCESS_PREFIX)).then_some(t)
}

pub(crate) fn routes() -> Router<Server> {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(resource_metadata_root))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource_metadata))
        .route("/.well-known/oauth-authorization-server", get(server_metadata))
        .route("/oauth/register", post(register))
        .route("/oauth/authorize", get(authorize_page).post(authorize_form))
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
}

fn oauth_of(srv: &Server) -> Result<Arc<OAuth>, Response> {
    srv.oauth.clone().ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

/// The peer of the connection, as `serve::http` puts it on each request.
type Peer = Option<Extension<ConnectInfo<std::net::SocketAddr>>>;

fn caller_of(o: &OAuth, peer: Peer, h: &HeaderMap) -> Result<Caller, oauth_caller::BadForwarding> {
    oauth_caller::caller(peer.map(|Extension(ConnectInfo(a))| a), h, &o.proxies)
}

/// The answers to a trusted proxy whose forwarding headers name no caller. They quote no header.
const BAD_FORWARDING: &str = "the forwarding headers of the proxy in front of this server cannot be read";

fn bad_forwarding_page() -> Response {
    page::message(StatusCode::BAD_REQUEST, "This request cannot be read", "The proxy in front of this server sent forwarding headers that cannot be read. Ask your admin to check the proxy.")
}

/// A JSON answer that no cache keeps (RFC 6749 §5.1).
fn no_store(status: StatusCode, body: serde_json::Value) -> Response {
    let mut r = (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    r
}

/// An OAuth error (RFC 6749 §5.2, RFC 7591 §3.2.2). The description is the server's own: it never quotes the request.
fn error(status: StatusCode, code: &'static str, description: &str) -> Response {
    let mut r = no_store(status, json!({"error": code, "error_description": description}));
    if status == StatusCode::TOO_MANY_REQUESTS {
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    r
}

/// Metadata documents: public, the same for every caller, kept by a cache for 5 minutes.
fn metadata(body: serde_json::Value) -> Response {
    let mut r = ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    r
}

/// `GET /.well-known/oauth-protected-resource/mcp` (RFC 9728): the resource `/mcp` and its authorization server.
async fn resource_metadata(State(srv): State<Server>) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    metadata(prm(&o, &o.resource))
}

/// `GET /.well-known/oauth-protected-resource`: the same for the resource of the whole server (RFC 9728 §3.3: the
/// `resource` is the URL the document was asked for).
async fn resource_metadata_root(State(srv): State<Server>) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    metadata(prm(&o, &o.public))
}

fn prm(o: &OAuth, resource: &str) -> serde_json::Value {
    json!({
        "resource": resource,
        "authorization_servers": [o.public],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
        "resource_name": "Magpie",
    })
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414).
async fn server_metadata(State(srv): State<Server>) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let p = &o.public;
    metadata(json!({
        "issuer": p,
        "authorization_endpoint": format!("{p}{AUTHORIZE}"),
        "token_endpoint": format!("{p}{TOKEN}"),
        "registration_endpoint": format!("{p}{REGISTER}"),
        "revocation_endpoint": format!("{p}{REVOKE}"),
        "scopes_supported": [SCOPE],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    }))
}

/// The body of `POST /oauth/register` (RFC 7591 §2). Other fields are ignored (§3.1: the server MUST ignore what it
/// does not know).
#[derive(Deserialize)]
struct Registration {
    #[serde(default)]
    redirect_uris: Option<Vec<String>>,
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    grant_types: Option<Vec<String>>,
    #[serde(default)]
    response_types: Option<Vec<String>>,
}

/// A client name as shown on the consent page: control characters out, at most 80 characters, trimmed.
pub(crate) fn clean_name(s: Option<&str>) -> String {
    let s: String = s.unwrap_or("").chars().filter(|c| !c.is_control()).take(80).collect();
    let s = s.trim();
    if s.is_empty() {
        "An app with no name".into()
    } else {
        s.into()
    }
}

fn content_type_is(h: &HeaderMap, want: &str) -> bool {
    h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case(want))
}

/// `POST /oauth/register`: Dynamic Client Registration (RFC 7591). Public: any program may register; the consent
/// page is where a person decides.
async fn register(State(srv): State<Server>, peer: Peer, h: HeaderMap, body: Body) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if !content_type_is(&h, "application/json") {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "invalid_client_metadata", "the body must be application/json (RFC 7591)");
    }
    // Counted before the body is read: a body that is not a registration counts too.
    let Ok(caller) = caller_of(&o, peer, &h) else {
        return error(StatusCode::BAD_REQUEST, "invalid_request", BAD_FORWARDING);
    };
    if !o.registrations.hit(caller) {
        return error(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", "too many apps registered in the last minute: try again in a minute");
    }
    let body = match srv.body_at_most(&h, body, FORM_BODY).await {
        Ok(b) => b,
        Err((status, m)) => return error(status, "invalid_client_metadata", &m),
    };
    let reg: Registration = match magpiedb::internals::read_json(&body) {
        Ok(r) => r,
        Err(e) => return error(StatusCode::BAD_REQUEST, "invalid_client_metadata", &format!("not a registration: {}", crate::redact::json(&e))),
    };
    let uris = reg.redirect_uris.unwrap_or_default();
    if uris.is_empty() || uris.len() > MAX_REDIRECTS {
        return error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris must hold 1 to 8 URIs");
    }
    for (i, u) in uris.iter().enumerate() {
        if let Err(why) = redirect_kind(u) {
            return error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", &format!("redirect_uris[{i}]: {why}"));
        }
    }
    if reg.response_types.as_ref().is_some_and(|r| !r.iter().any(|t| t == "code")) {
        return error(StatusCode::BAD_REQUEST, "invalid_client_metadata", "response_types must hold code: this server has the authorization code flow only");
    }
    if reg.grant_types.as_ref().is_some_and(|g| !g.iter().any(|t| t == "authorization_code")) {
        return error(StatusCode::BAD_REQUEST, "invalid_client_metadata", "grant_types must hold authorization_code");
    }
    let now = now_ms();
    let id = match oauth_book::random_hex(16) {
        Ok(h) => format!("mgpc_{h}"),
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", &e),
    };
    let client = oauth_book::Client { id: id.clone(), name: clean_name(reg.client_name.as_deref()), redirect_uris: uris, created_ms: now, last_used_ms: now };
    let answer = json!({
        "client_id": id,
        "client_id_issued_at": now / 1000,
        "client_name": client.name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        // Every app is a public client (a CLI or a desktop app keeps no secret): PKCE proves who redeems a code.
        "token_endpoint_auth_method": "none",
        "scope": SCOPE,
    });
    match o.change_async(move |b| b.clients.push(client)).await {
        Ok(()) => no_store(StatusCode::CREATED, answer),
        Err((status, m)) => error(status, "temporarily_unavailable", &m),
    }
}

/// The pairs of an `application/x-www-form-urlencoded` text or a query string. Empty values are left out (RFC 6749
/// §3.1). Err: a bad `%` escape, text that is not UTF-8, or a name twice (§3.1: no parameter more than once).
pub(crate) fn form(s: &str) -> Result<HashMap<String, String>, ()> {
    let mut out = HashMap::new();
    for pair in s.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (unescape(k)?, unescape(v)?);
        if v.is_empty() {
            continue;
        }
        if out.insert(k, v).is_some() {
            return Err(());
        }
    }
    Ok(out)
}

fn unescape(s: &str) -> Result<String, ()> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = b.get(i + 1..i + 3).ok_or(())?;
                let v = u8::from_str_radix(std::str::from_utf8(hex).map_err(|_| ())?, 16).map_err(|_| ())?;
                out.push(v);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| ())
}

/// `s` with every byte but the unreserved ones (RFC 3986 §2.3) as `%XX`.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// base64url with no padding (RFC 4648 §5), for PKCE (RFC 7636 §4.2).
fn base64url(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(b.len() * 4 / 3 + 2);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// A PKCE code verifier or challenge: 43 to 128 unreserved characters (RFC 7636 §4.1, §4.2).
fn pkce_text(s: &str) -> bool {
    (43..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// `redirect_uri` with `params` added to its query (RFC 6749 §4.1.2: a query of its own is kept).
fn back_to(redirect_uri: &str, params: &[(&str, &str)]) -> String {
    let mut out = redirect_uri.to_string();
    let mut sep = if redirect_uri.contains('?') { '&' } else { '?' };
    for (k, v) in params {
        out.push(sep);
        out.push_str(k);
        out.push('=');
        out.push_str(&escape(v));
        sep = '&';
    }
    out
}

/// A 303 to `location` (a registered redirect URI with the answer), with the page headers.
fn see_other(location: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    match HeaderValue::from_str(location) {
        Ok(v) => drop(r.headers_mut().insert(header::LOCATION, v)),
        Err(_) => return page::message(StatusCode::BAD_REQUEST, "This login cannot go back to the app", "Its return address cannot be used. Nothing was sent to it."),
    }
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    r
}

/// The error answer of an authorization request, sent back to the app (RFC 6749 §4.1.2.1), with `iss` (RFC 9207).
fn back_error(o: &OAuth, redirect_uri: &str, state: Option<&str>, code: &str, description: &str) -> Response {
    let mut p = vec![("error", code), ("error_description", description)];
    if let Some(s) = state {
        p.push(("state", s));
    }
    p.push(("iss", &o.public));
    see_other(&back_to(redirect_uri, &p))
}

/// The page of a login link with an error found before the person acts: no redirect (see `authorize_page`).
fn bad_link(why: &str) -> Response {
    page::message(StatusCode::BAD_REQUEST, "This login link is not valid", &format!("{why} Nothing was sent to the app. Start the login again from your AI agent; if this comes back, the app has a bug."))
}

/// `GET /oauth/authorize`: checks the request and shows the consent page. Every error is shown on a page and never
/// redirected to: anyone can register a redirect URI, so a redirect before the person acts would make this server an
/// open redirect (RFC 9700 §4.11.2; review of ANU-116). After the person acts ("Deny"), the answer goes to the app.
async fn authorize_page(State(srv): State<Server>, peer: Peer, h: HeaderMap, uri: Uri) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let Ok(q) = form(uri.query().unwrap_or("")) else {
        return page::message(StatusCode::BAD_REQUEST, "This login link is not valid", "A value of the link cannot be read, or one is there twice. Start the login again from your AI agent.");
    };
    let get = |k: &str| q.get(k).map(String::as_str);
    let Some(client) = get("client_id").and_then(|id| o.client(id)) else {
        return page::message(
            StatusCode::BAD_REQUEST,
            "This app is not registered here",
            "This server does not know the app of this login (an app unused for 30 days is removed). In your AI agent, remove the server's login (for example \"Clear authentication\") and connect again.",
        );
    };
    let redirect = match get("redirect_uri") {
        Some(r) if redirect_matches(&client.redirect_uris, r) => r.to_string(),
        None if client.redirect_uris.len() == 1 && redirect_kind(&client.redirect_uris[0]) != Ok(Back::Loopback) => client.redirect_uris[0].clone(),
        _ => {
            return page::message(StatusCode::BAD_REQUEST, "This login cannot go back to the app", "Its return address is not one that this app registered. Nothing was sent to it.");
        }
    };
    let state = get("state");
    if state.is_some_and(|s| s.len() > 1024) {
        return bad_link("Its state is longer than 1024 characters.");
    }
    if get("response_type") != Some("code") {
        return bad_link("It does not ask for an authorization code (response_type=code).");
    }
    let challenge = match (get("code_challenge"), get("code_challenge_method")) {
        (Some(c), Some("S256")) if pkce_text(c) => c.to_string(),
        _ => return bad_link("It has no PKCE: code_challenge (43 to 128 characters) with code_challenge_method S256."),
    };
    if get("resource").is_some_and(|r| !o.resource_ok(r)) {
        return bad_link("Its resource is not this server's MCP endpoint.");
    }
    // Only a valid link of a registered app counts: made-up links use up no page (re-check of the review of ANU-116).
    let Ok(caller) = caller_of(&o, peer, &h) else { return bad_forwarding_page() };
    if !o.pages.hit(caller) {
        return page::message(StatusCode::TOO_MANY_REQUESTS, "Too many logins at once", "Too many login pages were opened in the last minute. Wait a minute, then start the login again from your AI agent.");
    }
    // The scope asked for is not needed: a login reads, and nothing else (RFC 6749 §3.3: the server may ignore it).
    let (request, csrf, cookie) = match (oauth_book::random_hex(32), oauth_book::random_hex(32), oauth_book::random_hex(32)) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c),
        _ => return page::message(StatusCode::SERVICE_UNAVAILABLE, "Try again", "The system gave no random bytes."),
    };
    let key = sha256_hex(&request);
    // One cookie per page, so two logins in two tabs do not overwrite each other's.
    let cookie_name = format!("{}mgp_login_{}", if o.public.starts_with("https:") { "__Host-" } else { "" }, &key[..12]);
    let p = Pending {
        csrf: csrf.clone(),
        cookie_name: cookie_name.clone(),
        cookie: sha256_hex(&cookie),
        client_id: client.id.clone(),
        client_name: client.name.clone(),
        redirect_uri: redirect.clone(),
        state: state.map(str::to_owned),
        challenge,
        created: Instant::now(),
        tries: 0,
        approved: None,
    };
    {
        let mut pending = o.pending.lock().unwrap();
        pending.retain(|_, p| p.created.elapsed() < PENDING_TTL);
        if pending.len() >= MAX_PENDING {
            if let Some(oldest) = pending.iter().min_by_key(|(_, p)| p.created).map(|(k, _)| k.clone()) {
                pending.remove(&oldest);
            }
        }
        pending.insert(key, p);
    }
    let secure = if o.public.starts_with("https:") { "; Secure" } else { "" };
    let set_cookie = format!("{cookie_name}={cookie}; Path=/; Max-Age={}; HttpOnly; SameSite=Strict{secure}", PENDING_TTL.as_secs());
    let ask = page::Ask { client: &client.name, server: &o.public, redirect: &redirect, request: &request, csrf: &csrf, error: None };
    let mut r = page::ask(&ask);
    r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&set_cookie).expect("an ASCII cookie"));
    r
}

/// The value of the cookie `name` in the request's `Cookie` headers.
fn cookie<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}

/// `POST /oauth/authorize`: the consent form. `action` `check` (the key or code: then the page asks for the tenant),
/// `allow` or `deny`. The form must carry the page's CSRF token and come with the page's cookie.
async fn authorize_form(State(srv): State<Server>, peer: Peer, h: HeaderMap, body: Body) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let Some(keys) = srv.keys.clone() else { return StatusCode::NOT_FOUND.into_response() };
    if !content_type_is(&h, "application/x-www-form-urlencoded") {
        return page::message(StatusCode::UNSUPPORTED_MEDIA_TYPE, "This is not the login form", "Start the login again from your AI agent.");
    }
    let body = match srv.body_at_most(&h, body, FORM_BODY).await {
        Ok(b) => b,
        Err((status, _)) => return page::message(status, "This form could not be read", "Start the login again from your AI agent."),
    };
    let Ok(f) = std::str::from_utf8(&body).map_err(|_| ()).and_then(form) else {
        return page::message(StatusCode::BAD_REQUEST, "This form could not be read", "Start the login again from your AI agent.");
    };
    let get = |k: &str| f.get(k).map(String::as_str);
    let key = sha256_hex(get("request").unwrap_or(""));
    let ended = || page::message(StatusCode::BAD_REQUEST, "This login page has ended", "A login page works for 10 minutes and once. Start the login again from your AI agent.");
    // Read before the lock of the map, used only by the check of a login code.
    let who = caller_of(&o, peer, &h);
    // The map is held only in this block (no await in it): an approval takes its page out of the map.
    let allowed = {
        let mut pending = o.pending.lock().unwrap();
        let Some(p) = pending.get_mut(&key).filter(|p| p.created.elapsed() < PENDING_TTL) else {
            return ended();
        };
        // The page's cookie and its CSRF token: a form that another site made a browser send has neither.
        let cookie_ok = cookie(&h, &p.cookie_name).is_some_and(|c| same(sha256_hex(c).as_bytes(), p.cookie.as_bytes()));
        if !cookie_ok || !same(p.csrf.as_bytes(), get("csrf").unwrap_or("").as_bytes()) {
            return page::message(StatusCode::FORBIDDEN, "This form did not come from the login page", "It was not sent by the login page that this browser opened. Nothing was approved.");
        }
        match get("action") {
            Some("deny") => {
                let p = pending.remove(&key).expect("found above");
                drop(pending);
                return back_error(&o, &p.redirect_uri, p.state.as_deref(), "access_denied", "the person did not allow the login");
            }
            Some("check") => {
                // Wrong login codes are counted per caller and for the whole server (a code is short); wrong API keys
                // are not (a key is 256 random bits), so made-up keys stop no one with a good key (review of ANU-116).
                // A refused check is no try of the page.
                let credential = get("credential").unwrap_or("").trim();
                let code = !credential.starts_with("mgp_");
                let checked = if code {
                    let Ok(caller) = who else { return bad_forwarding_page() };
                    match o.wrong_approvals.count_failure(caller, || approver(&o, &keys, credential)) {
                        Some(r) => r,
                        None => return page::message(StatusCode::TOO_MANY_REQUESTS, "Too many wrong login codes", "Too many wrong login codes were sent in the last minute. Wait a minute and try again, or use an API key with the read right."),
                    }
                } else {
                    approver(&o, &keys, credential)
                };
                let request = get("request").unwrap_or("");
                return match checked {
                    Ok((a, tenant)) => {
                        p.approved = Some((a, tenant.clone()));
                        page::confirm(&page::Ask { client: &p.client_name, server: &o.public, redirect: &p.redirect_uri, request, csrf: &p.csrf, error: None }, &tenant, if code { "code" } else { "key" })
                    }
                    Err(()) => {
                        p.tries += 1;
                        if p.tries >= TRIES {
                            pending.remove(&key);
                            return page::message(StatusCode::BAD_REQUEST, "Too many wrong tries", "This login page took 5 wrong keys or codes and has ended. Start the login again from your AI agent.");
                        }
                        // By its form only: the answer is the same for a wrong, used or ended one, and a key with no read right.
                        let error = if !code {
                            "This key was not accepted. Use a Magpie key that can read."
                        } else if oauth_book::normal_code(credential).is_some() {
                            "This code was not accepted. A code works once. Ask your admin for a new one."
                        } else {
                            "This was not accepted. A Magpie key starts with mgp_. A login code looks like XXXX-XXXX-XXXX."
                        };
                        page::ask(&page::Ask { client: &p.client_name, server: &o.public, redirect: &p.redirect_uri, request, csrf: &p.csrf, error: Some(error) })
                    }
                };
            }
            // Out of the map at once: a page approves once, also when two forms arrive together.
            Some("allow") => pending.remove(&key).expect("found above"),
            _ => return page::message(StatusCode::BAD_REQUEST, "This form could not be read", "Start the login again from your AI agent."),
        }
    };
    let Some((approver, tenant)) = allowed.approved.clone() else {
        return page::message(StatusCode::BAD_REQUEST, "Give your key or code first", "Start the login again from your AI agent.");
    };
    allow(&o, &keys, allowed, approver, tenant).await
}

/// Who approves with `credential`, and the tenant: an API key (`mgp_...`) with the `read` right, or a login code
/// that has not been used and has not ended. Err: neither (one answer for every case: nothing is told).
fn approver(o: &OAuth, keys: &Keys, credential: &str) -> Result<(Approver, String), ()> {
    if credential.is_empty() || credential.len() > 200 {
        return Err(());
    }
    if credential.starts_with("mgp_") {
        let tenant = keys.check(Some(format!("Bearer {credential}").as_bytes()), None, false, false).map_err(|_| ())?;
        return Ok((Approver::Key { sha256: sha256_hex(credential) }, tenant));
    }
    let normal = oauth_book::normal_code(credential).ok_or(())?;
    let hash = sha256_hex(&normal);
    let now = now_ms();
    let mem = o.mem.read().unwrap();
    let mut found = None;
    for c in &mem.book.codes {
        if same(c.sha256.as_bytes(), hash.as_bytes()) && c.expires_ms > now {
            found = Some(c);
        }
    }
    let c = found.ok_or(())?;
    // A server with one store reads only it: a code made for a named tenant would read it anyway. Refused.
    if o.one_store && c.tenant != DEFAULT_TENANT {
        return Err(());
    }
    Ok((Approver::Code { id: c.id.clone() }, c.tenant.clone()))
}

/// The second step: the person allowed it. A login code is used up now; an API key is checked again. Then an
/// authorization code goes back to the app.
async fn allow(o: &Arc<OAuth>, keys: &Arc<Keys>, p: Pending, approver: Approver, tenant: String) -> Response {
    match &approver {
        Approver::Code { id } => {
            let (id, now) = (id.clone(), now_ms());
            let used = o
                .change_async(move |b| {
                    let before = b.codes.len();
                    b.codes.retain(|c| !(c.id == id && c.expires_ms > now));
                    b.codes.len() < before
                })
                .await;
            match used {
                Ok(true) => {}
                Ok(false) => return page::message(StatusCode::BAD_REQUEST, "This login code cannot be used", "It was used already, or it has ended. Ask your admin for a new one and start the login again."),
                Err((status, m)) => return page::message(status, "Try again later", &m),
            }
        }
        Approver::Key { .. } => {
            if !approver_holds(&approver, &tenant, keys) {
                return page::message(StatusCode::BAD_REQUEST, "This key cannot be used", "It was taken out of the key file, or it has ended. Start the login again.");
            }
        }
    }
    if o.logins() >= oauth_book::MAX_LOGINS {
        return page::message(StatusCode::SERVICE_UNAVAILABLE, "This server has too many logins", "It keeps at most 10000 MCP logins. Ask your admin to take back old ones (magpie-server mcp logins, magpie-server mcp revoke).");
    }
    let Ok(code) = oauth_book::random_hex(32).map(|h| format!("{CODE_PREFIX}{h}")) else {
        return page::message(StatusCode::SERVICE_UNAVAILABLE, "Try again", "The system gave no random bytes.");
    };
    {
        let mut grants = o.grants.lock().unwrap();
        grants.retain(|_, g| g.expires > Instant::now());
        if grants.len() >= MAX_GRANTS {
            if let Some(oldest) = grants.iter().min_by_key(|(_, g)| g.expires).map(|(k, _)| k.clone()) {
                grants.remove(&oldest);
            }
        }
        grants.insert(
            sha256_hex(&code),
            Grant { client_id: p.client_id, client_name: p.client_name, redirect_uri: p.redirect_uri.clone(), challenge: p.challenge, tenant, approver, expires: Instant::now() + CODE_TTL, login: None },
        );
    }
    let mut params = vec![("code", code.as_str())];
    if let Some(s) = p.state.as_deref() {
        params.push(("state", s));
    }
    params.push(("iss", &o.public));
    see_other(&back_to(&p.redirect_uri, &params))
}

/// `POST /oauth/token`: an authorization code (with its PKCE verifier) or a refresh token for an access token and a
/// new refresh token.
async fn token(State(srv): State<Server>, h: HeaderMap, body: Body) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let Some(keys) = srv.keys.clone() else { return StatusCode::NOT_FOUND.into_response() };
    // No count of failed requests: codes and tokens are 256 random bits, an unknown one is answered from memory, and
    // a count for the whole server let a caller with made-up tokens stop every login (review of ANU-116).
    if !content_type_is(&h, "application/x-www-form-urlencoded") {
        return error(StatusCode::BAD_REQUEST, "invalid_request", "the body must be application/x-www-form-urlencoded (RFC 6749 §4.1.3)");
    }
    let body = match srv.body_at_most(&h, body, FORM_BODY).await {
        Ok(b) => b,
        Err((status, m)) => return error(status, "invalid_request", &m),
    };
    let Ok(f) = std::str::from_utf8(&body).map_err(|_| ()).and_then(form) else {
        return error(StatusCode::BAD_REQUEST, "invalid_request", "the form cannot be read, or a parameter is there twice");
    };
    let answer = match f.get("grant_type").map(String::as_str) {
        Some("authorization_code") => redeem(&o, &keys, &f).await,
        Some("refresh_token") => refresh(&o, &keys, &f).await,
        Some(_) => Err(error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "grant_type must be authorization_code or refresh_token")),
        None => Err(error(StatusCode::BAD_REQUEST, "invalid_request", "grant_type is required")),
    };
    answer.unwrap_or_else(|r| r)
}

/// New tokens: (access, refresh), shown once.
fn new_tokens() -> Result<(String, String), Response> {
    match (oauth_book::random_hex(32), oauth_book::random_hex(32)) {
        (Ok(a), Ok(r)) => Ok((format!("{ACCESS_PREFIX}{a}"), format!("{REFRESH_PREFIX}{r}"))),
        _ => Err(error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", "the system gave no random bytes")),
    }
}

fn tokens_answer(access: &str, refresh: &str) -> Response {
    no_store(StatusCode::OK, json!({"access_token": access, "token_type": "Bearer", "expires_in": ACCESS_MS / 1000, "refresh_token": refresh, "scope": SCOPE}))
}

/// `grant_type=authorization_code`.
async fn redeem(o: &Arc<OAuth>, keys: &Arc<Keys>, f: &HashMap<String, String>) -> Result<Response, Response> {
    let get = |k: &str| f.get(k).map(String::as_str);
    let invalid = |m: &str| error(StatusCode::BAD_REQUEST, "invalid_grant", m);
    let (Some(code), Some(verifier), Some(redirect_uri), Some(client_id)) = (get("code"), get("code_verifier"), get("redirect_uri"), get("client_id")) else {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_request", "code, code_verifier, redirect_uri and client_id are required"));
    };
    if get("resource").is_some_and(|r| !o.resource_ok(r)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_target", "resource must be this server's MCP endpoint"));
    }
    let hash = sha256_hex(code);
    let (grant, replayed) = {
        let mut grants = o.grants.lock().unwrap();
        let Some(g) = grants.get_mut(&hash).filter(|g| g.expires > Instant::now()) else {
            return Err(invalid("the code is not known or has ended"));
        };
        if let Some(login) = &g.login {
            (None, Some(login.clone()))
        } else {
            if g.client_id != client_id {
                return Err(invalid("the code was given to another app"));
            }
            if g.redirect_uri != redirect_uri {
                return Err(invalid("redirect_uri is not the one of the authorization request"));
            }
            let s256 = base64url(digest(&SHA256, verifier.as_bytes()).as_ref());
            if !pkce_text(verifier) || !same(s256.as_bytes(), g.challenge.as_bytes()) {
                return Err(invalid("the code_verifier does not fit the code_challenge (PKCE)"));
            }
            let id = match oauth_book::random_hex(8) {
                Ok(h) => format!("ml_{h}"),
                Err(e) => return Err(error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", &e)),
            };
            g.login = Some(id.clone());
            (Some((id, g.client_id.clone(), g.client_name.clone(), g.redirect_uri.clone(), g.tenant.clone(), g.approver.clone())), None)
        }
    };
    if let Some(login) = replayed {
        // A code sent twice: the login made with it ends too (RFC 6749 §4.1.2).
        let gone = o.change_async(move |b| b.revoke(|l| l.id == login)).await.unwrap_or(0);
        if gone > 0 {
            eprintln!("magpie-server: MCP login ended: its authorization code was sent again");
        }
        return Err(invalid("the code was used already: the login made with it is taken back"));
    }
    let (id, client_id, client_name, redirect_uri, tenant, approver) = grant.expect("a grant when not replayed");
    let (access, refresh) = new_tokens()?;
    let now = now_ms();
    let login = Login {
        id: id.clone(),
        tenant: tenant.clone(),
        client_id: client_id.clone(),
        client_name,
        redirect_uri,
        approved_by: approver.clone(),
        created_ms: now,
        last_used_ms: now,
        resource: o.resource.clone(),
        scope: SCOPE.into(),
        access: Token { sha256: sha256_hex(&access), expires_ms: now + ACCESS_MS },
        refresh: Token { sha256: sha256_hex(&refresh), expires_ms: now + REFRESH_MS },
        previous: None,
    };
    let keys = keys.clone();
    let made = o
        .change_async(move |b| {
            if b.logins.len() >= oauth_book::MAX_LOGINS {
                return Err("this server keeps at most 10000 MCP logins: an admin must take back old ones");
            }
            if !approver_holds(&login.approved_by, &login.tenant, &keys) {
                return Err("the API key that approved this login was taken back or has ended");
            }
            if let Some(c) = b.clients.iter_mut().find(|c| c.id == client_id) {
                c.last_used_ms = now;
            }
            b.logins.push(login);
            Ok(())
        })
        .await;
    match made {
        Ok(Ok(())) => {
            let how = if matches!(approver, Approver::Key { .. }) { "an API key" } else { "a login code" };
            eprintln!("magpie-server: MCP login {id} made for tenant {tenant}, approved with {how}");
            Ok(tokens_answer(&access, &refresh))
        }
        Ok(Err(m)) => Err(invalid(m)),
        Err((status, m)) => Err(error(status, "temporarily_unavailable", &m)),
    }
}

/// What a refresh found in the file.
enum Refreshed {
    Done,
    Refused(&'static str),
    /// A rotated refresh token sent again after `REUSE_GRACE_MS`: the login ended.
    Reused,
}

/// `grant_type=refresh_token`: rotation (a new refresh token each time).
async fn refresh(o: &Arc<OAuth>, keys: &Arc<Keys>, f: &HashMap<String, String>) -> Result<Response, Response> {
    let get = |k: &str| f.get(k).map(String::as_str);
    let invalid = |m: &str| error(StatusCode::BAD_REQUEST, "invalid_grant", m);
    let Some(old) = get("refresh_token") else {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_request", "refresh_token is required"));
    };
    if get("resource").is_some_and(|r| !o.resource_ok(r)) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_target", "resource must be this server's MCP endpoint"));
    }
    if !old.starts_with(REFRESH_PREFIX) {
        return Err(invalid("the refresh token is not known"));
    }
    let hash = sha256_hex(old);
    // An unknown refresh token is answered from memory: no lock and no read of the file (a caller with made-up tokens
    // costs nothing and holds up no one). Only this process makes and rotates logins; another server on the same
    // file is read again within 2 s (`reload`).
    let known = o.mem.read().unwrap().book.logins.iter().any(|l| same(l.refresh.sha256.as_bytes(), hash.as_bytes()) || l.previous.as_ref().is_some_and(|p| same(p.sha256.as_bytes(), hash.as_bytes())));
    if !known {
        return Err(invalid("the refresh token is not known: it ended, or its login was taken back. Log in again"));
    }
    let client_id = get("client_id").map(str::to_owned);
    let (access, refresh) = new_tokens()?;
    let (a_hash, r_hash) = (sha256_hex(&access), sha256_hex(&refresh));
    let (keys, resource) = (keys.clone(), o.resource.clone());
    let res = o
        .change_async(move |b| {
            let now = now_ms();
            if let Some(i) = b.logins.iter().position(|l| same(l.refresh.sha256.as_bytes(), hash.as_bytes())) {
                let l = &b.logins[i];
                if client_id.as_deref().is_some_and(|c| c != l.client_id) {
                    return Refreshed::Refused("this refresh token was given to another app");
                }
                if l.resource != resource {
                    return Refreshed::Refused("this login is for another address of the server (--public-url changed): log in again");
                }
                if !approver_holds(&l.approved_by, &l.tenant, &keys) {
                    b.logins.remove(i);
                    return Refreshed::Refused("the API key that approved this login was taken back or has ended: log in again");
                }
                let l = &mut b.logins[i];
                l.previous = Some(oauth_book::Rotated { sha256: std::mem::take(&mut l.refresh.sha256), rotated_ms: now });
                l.refresh = Token { sha256: r_hash, expires_ms: now + REFRESH_MS };
                l.access = Token { sha256: a_hash, expires_ms: now + ACCESS_MS };
                l.last_used_ms = now;
                return Refreshed::Done;
            }
            let reused = b.logins.iter().position(|l| l.previous.as_ref().is_some_and(|p| same(p.sha256.as_bytes(), hash.as_bytes())));
            match reused {
                Some(i) if now - b.logins[i].previous.as_ref().map_or(0, |p| p.rotated_ms) < REUSE_GRACE_MS => Refreshed::Refused("this refresh token was just replaced by a newer one: use the newer one"),
                Some(i) => {
                    b.logins.remove(i);
                    Refreshed::Reused
                }
                None => Refreshed::Refused("the refresh token is not known: it ended, or its login was taken back. Log in again"),
            }
        })
        .await;
    match res {
        Ok(Refreshed::Done) => Ok(tokens_answer(&access, &refresh)),
        Ok(Refreshed::Refused(m)) => Err(invalid(m)),
        Ok(Refreshed::Reused) => {
            eprintln!("magpie-server: MCP login ended: an old refresh token of it was sent again (stolen, or a copy of the agent's login)");
            Err(invalid("this refresh token was replaced long ago: the login is taken back. Log in again"))
        }
        Err((status, m)) => Err(error(status, "temporarily_unavailable", &m)),
    }
}

/// `POST /oauth/revoke` (RFC 7009): an access or refresh token of a login ends the whole login. Always `200`, also for
/// a token that is not known (§2.2). Whoever holds a token may end its login.
async fn revoke(State(srv): State<Server>, h: HeaderMap, body: Body) -> Response {
    let o = match oauth_of(&srv) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if !content_type_is(&h, "application/x-www-form-urlencoded") {
        return error(StatusCode::BAD_REQUEST, "invalid_request", "the body must be application/x-www-form-urlencoded (RFC 7009)");
    }
    let body = match srv.body_at_most(&h, body, FORM_BODY).await {
        Ok(b) => b,
        Err((status, m)) => return error(status, "invalid_request", &m),
    };
    let Some(t) = std::str::from_utf8(&body).ok().and_then(|s| form(s).ok()).and_then(|mut f| f.remove("token")) else {
        return error(StatusCode::BAD_REQUEST, "invalid_request", "token is required");
    };
    let hash = sha256_hex(&t);
    // A token that no login holds: 200 at once (RFC 7009 §2.2), from memory, with no lock and no read of the file.
    let known = o.mem.read().unwrap().book.logins.iter().any(|l| l.access.sha256 == hash || l.refresh.sha256 == hash || l.previous.as_ref().is_some_and(|p| p.sha256 == hash));
    if !known {
        return no_store(StatusCode::OK, json!({}));
    }
    let gone = o
        .change_async(move |b| b.revoke(|l| l.access.sha256 == hash || l.refresh.sha256 == hash || l.previous.as_ref().is_some_and(|p| p.sha256 == hash)))
        .await;
    match gone {
        Ok(n) => {
            if n > 0 {
                eprintln!("magpie-server: MCP login ended by its app (revocation)");
            }
            no_store(StatusCode::OK, json!({}))
        }
        Err((status, m)) => error(status, "temporarily_unavailable", &m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_url_is_checked() {
        assert_eq!(public_url("https://Magpie.Example.com:443/").unwrap(), "https://magpie.example.com");
        assert_eq!(public_url("https://magpie.example.com:8443").unwrap(), "https://magpie.example.com:8443");
        assert_eq!(public_url("http://127.0.0.1:4318").unwrap(), "http://127.0.0.1:4318");
        assert_eq!(public_url("http://localhost:4318/").unwrap(), "http://localhost:4318");
        assert_eq!(public_url("http://[::1]:4318").unwrap(), "http://[::1]:4318");
        for (bad, why) in [
            ("http://magpie.example.com", "not this computer"),
            ("http://10.0.0.5:4318", "not this computer"),
            ("https://magpie.example.com/magpie", "has a path"),
            ("https://u:p@magpie.example.com", "user name"),
            ("https://magpie.example.com/?a=1", "query"),
            ("ftp://magpie.example.com", "https://"),
            ("magpie.example.com", "not a URL"),
        ] {
            let e = public_url(bad).unwrap_err();
            assert!(e.contains(why) && !e.contains("example.com/"), "{bad}: {e}");
        }
    }

    #[test]
    fn redirect_uris_follow_the_rules_of_the_spec() {
        for (ok, kind) in [
            ("https://vscode.dev/redirect", Back::Web),
            ("http://127.0.0.1:33418/", Back::Loopback),
            ("http://localhost:3118/callback", Back::Loopback),
            ("http://[::1]/cb", Back::Loopback),
            ("http://127.0.0.1/callback", Back::Loopback),
            ("cursor://anysphere.cursor-mcp/oauth/callback", Back::App),
            ("com.example.app:/oauth/callback", Back::App),
        ] {
            assert_eq!(redirect_kind(ok), Ok(kind), "{ok}");
        }
        for bad in ["http://evil.example/cb", "javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "https://a.example/cb#x", "https://u@a.example/cb", "/relative", "", "c:/x", "https://a.example/ cb"] {
            assert!(redirect_kind(bad).is_err(), "{bad}");
        }
        let reg = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // Loopback: any port, the rest exact.
        let r = reg(&["http://127.0.0.1/callback", "https://app.example/cb"]);
        assert!(redirect_matches(&r, "http://127.0.0.1:53123/callback"));
        assert!(redirect_matches(&r, "http://127.0.0.1/callback"));
        assert!(redirect_matches(&r, "https://app.example/cb"));
        for no in ["http://127.0.0.1:53123/callback2", "http://localhost:53123/callback", "https://app.example/cb/", "https://app.example:444/cb", "http://127.0.0.1:53123/callback?x=1", "http://127.0.0.1:53123/a/../callback", "http://u@127.0.0.1:1/callback"] {
            assert!(!redirect_matches(&r, no), "{no}");
        }
        assert!(redirect_matches(&reg(&["http://localhost:8787/callback"]), "http://localhost:3118/callback"), "Claude Code: localhost with another port");
    }

    #[test]
    fn forms_and_pkce_are_read_as_the_rfcs_say() {
        let f = form("a=1&b=x+y%2Fz&empty=&c=%C3%A9").unwrap();
        assert_eq!((f["a"].as_str(), f["b"].as_str(), f["c"].as_str(), f.contains_key("empty")), ("1", "x y/z", "é", false));
        assert!(form("a=1&a=2").is_err(), "a parameter twice");
        assert!(form("a=%zz").is_err() && form("a=%c3").is_err() && form("a=%4").is_err());
        assert_eq!(escape("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        // RFC 7636 Appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(base64url(digest(&SHA256, verifier.as_bytes()).as_ref()), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert!(pkce_text(verifier) && !pkce_text("short") && !pkce_text(&"a".repeat(129)) && !pkce_text(&format!("{}+", "a".repeat(43))));
        assert_eq!(back_to("http://127.0.0.1:1/cb", &[("code", "x y"), ("state", "s&t")]), "http://127.0.0.1:1/cb?code=x%20y&state=s%26t");
        assert_eq!(back_to("https://a.example/cb?keep=1", &[("code", "c")]), "https://a.example/cb?keep=1&code=c");
        assert_eq!(clean_name(Some(" Claude\u{7}\nCode ")), "ClaudeCode");
        assert_eq!(clean_name(None), "An app with no name");
        assert_eq!(clean_name(Some(&"x".repeat(200))).len(), 80);
    }

    fn v4(n: u32) -> Caller {
        Caller::V4(n)
    }

    #[test]
    fn a_limiter_counts_per_caller_and_for_the_whole_server() {
        let t0 = Instant::now();
        let l = Limiter::starting(2, 5, t0);
        let at = |c: u32| l.hit_at(v4(c), || t0);
        assert!(at(1) && at(1) && !at(1), "the third of one caller");
        assert!(at(2) && at(2), "another caller is not held up");
        // Refusals of a caller count nothing: the whole server has 4 of 5.
        for _ in 0..10 {
            assert!(!at(1));
        }
        assert_eq!(l.window.lock().unwrap().total, 4);
        assert!(at(3) && !at(4), "the fifth of the server, then none, also for a new caller");
        assert!(!l.window.lock().unwrap().by_caller.contains_key(&v4(4)), "a refused caller is not kept");
        // Unknown (no peer) is one caller like any other.
        let u = Limiter::starting(2, 5, t0);
        assert!(u.hit_at(Caller::Unknown, || t0) && u.hit_at(Caller::Unknown, || t0) && !u.hit_at(Caller::Unknown, || t0));
    }

    #[test]
    fn a_limiter_starts_again_exactly_a_minute_after_its_start() {
        let t0 = Instant::now();
        let minute = Duration::from_secs(60);
        assert_eq!(WINDOW, minute, "the docs and `Retry-After` say 60");
        let l = Limiter::starting(1, 1, t0);
        assert!(l.hit_at(v4(1), || t0));
        assert!(!l.hit_at(v4(2), || t0 + minute - Duration::from_millis(1)), "59.999 s: the same minute");
        assert!(l.hit_at(v4(2), || t0 + minute), "60 s: a new minute");
        let w = l.window.lock().unwrap();
        assert_eq!((w.start, w.total, w.by_caller.len()), (t0 + minute, 1, 1), "both counts start again together");
        drop(w);
        // A time before the start (sampled before another request took the lock) rolls nothing back.
        assert!(!l.hit_at(v4(3), || t0));
    }

    #[test]
    fn a_limiter_keeps_at_most_one_entry_per_counted_event() {
        let t0 = Instant::now();
        let l = Limiter::starting(PAGES_PER_CALLER, PAGES_PER_MIN, t0);
        // A caller with a new address every request: the map grows only with counted ones.
        let mut ok = 0;
        for i in 0..10_000 {
            ok += u32::from(l.hit_at(v4(i), || t0));
        }
        let w = l.window.lock().unwrap();
        assert_eq!((ok, w.total, w.by_caller.len()), (PAGES_PER_MIN, PAGES_PER_MIN, PAGES_PER_MIN as usize));
        drop(w);
        // All three limiters together: at most 390 callers in memory.
        assert_eq!(REGISTER_PER_MIN + PAGES_PER_MIN + WRONG_APPROVALS_PER_MIN, 390);
        assert!(REGISTER_PER_CALLER < REGISTER_PER_MIN && PAGES_PER_CALLER < PAGES_PER_MIN && WRONG_APPROVALS_PER_CALLER < WRONG_APPROVALS_PER_MIN);
        assert_eq!(WRONG_APPROVALS_PER_CALLER, TRIES, "one caller ends one page before its count is used up");
    }

    #[test]
    fn a_failure_is_counted_only_when_it_fails_and_only_when_allowed() {
        let t0 = Instant::now();
        let l = Limiter::starting(2, 3, t0);
        let check = |c: u32, r: Result<(), ()>| {
            let mut ran = false;
            let out = l.count_failure_at(v4(c), || t0, || {
                ran = true;
                r
            });
            (out, ran)
        };
        assert_eq!(check(1, Ok(())), (Some(Ok(())), true), "a good one counts nothing");
        assert_eq!(check(1, Err(())), (Some(Err(())), true));
        assert_eq!(check(1, Err(())), (Some(Err(())), true));
        assert_eq!(check(1, Ok(())), (None, false), "used up: not even a good one is checked");
        assert_eq!(check(2, Ok(())), (Some(Ok(())), true), "another caller");
        assert_eq!(check(2, Err(())), (Some(Err(())), true));
        assert_eq!(check(3, Ok(())), (None, false), "the whole server is used up");
        assert_eq!(l.window.lock().unwrap().total, 3);
    }

    #[test]
    fn two_requests_at_once_cannot_both_take_the_last_place() {
        for _ in 0..50 {
            let l = Arc::new(Limiter::new(1, 100));
            let go = Arc::new(std::sync::Barrier::new(8));
            let hits: Vec<_> = (0..8)
                .map(|i| {
                    let (l, go) = (l.clone(), go.clone());
                    std::thread::spawn(move || {
                        go.wait();
                        if i % 2 == 0 {
                            l.hit(Caller::Unknown)
                        } else {
                            l.count_failure(Caller::Unknown, || Err::<(), ()>(())).is_some()
                        }
                    })
                })
                .collect();
            let won = hits.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count();
            assert_eq!(won, 1);
            assert_eq!(l.window.lock().unwrap().total, 1);
        }
    }
}
