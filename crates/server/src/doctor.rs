//! `magpie-server doctor`: checks a running server from the terminal, for a person or a coding agent. Five checks,
//! always in this order and with these names:
//!
//! - `server`: it answers on the OTLP/HTTP port and takes writes (`GET /healthz`).
//! - `auth`: does it need an API key, and does it take the one given (`GET /v1/version`, without and with the key).
//! - `version`: the server's build is this build (`GET /v1/version`).
//! - `send`: ONE test span over OTLP/HTTP with protobuf, the default of the SDKs (`POST /v1/traces`).
//! - `query`: the test span is found again by a word of its input (`POST /v1/search`), after the server's commit.
//!
//! A check that cannot run after a failed one is `skip`. The test span is the only thing the command changes; the
//! report says how to delete it. A key is never printed: the delete command names the variable or the file it came
//! from.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use opentelemetry_proto::tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse};
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{span::SpanKind, ResourceSpans, ScopeSpans, Span};
use prost::Message;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use serde_json::{json, Value};

use crate::tenants::TENANT_HEADER;

/// The OTLP/HTTP address of a server with the default flags.
pub const DEFAULT_URL: &str = "http://127.0.0.1:4318";
/// `service.name` of the test span.
pub const SERVICE: &str = "magpie-doctor";
/// The names of the checks, in their order.
pub const CHECKS: [&str; 5] = ["server", "auth", "version", "send", "query"];
/// Each request: the most time to connect, and to get the whole answer.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the query asks again while the span is not searchable yet (the server commits every 0.5 s).
const POLL: Duration = Duration::from_millis(200);

pub struct Options {
    /// `http(s)://host:port`, with no path and no `/` at the end.
    pub url: String,
    /// The key of the test span (the `write` right). With no `read_key`, also of the reads.
    pub key: Option<Key>,
    pub read_key: Option<Key>,
    /// `x-magpie-tenant`: a server with `--tenants-dir --auth trusted-header`.
    pub tenant: Option<String>,
    /// A PEM file of the CA that signed the server's certificate: then only it is trusted (as
    /// `OTEL_EXPORTER_OTLP_CERTIFICATE`). None: the system's roots (only an `https://` URL needs them).
    pub ca: Option<PathBuf>,
    /// How long the query looks for the test span.
    pub wait: Duration,
}

/// An API key, and how a shell gets it (`$MAGPIE_KEY`, `$(cat 'key.txt')`) for the delete command.
pub struct Key {
    pub secret: String,
    pub shell: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub message: String,
    /// What to do about a failed check. None when it passed or was skipped.
    pub fix: Option<String>,
}

/// The test span, once the server took it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestSpan {
    pub trace_id: String,
    pub span_id: String,
    /// The word of its input that the query looks for.
    pub word: String,
    pub service: &'static str,
    /// The request that deletes its trace, and the same as a curl command.
    pub delete: Value,
}

/// The answer of the command; `--json` prints it as it is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Every check passed (the exit code is 0 only then).
    pub ok: bool,
    pub url: String,
    pub doctor_version: &'static str,
    /// What `GET /v1/version` answered, when it did.
    pub server: Option<Value>,
    pub checks: Vec<Check>,
    pub test_span: Option<TestSpan>,
}

/// The status and the body of an answer.
struct Answer {
    status: u16,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).trim().chars().take(300).collect()
    }

    /// The message of an error: `{"error": ..}` of the query API, `google.rpc.Status` of OTLP, or the text.
    fn error(&self) -> String {
        if let Ok(v) = magpiedb::internals::plain_json(&String::from_utf8_lossy(&self.body)) {
            if let Some(e) = v.get("error").or_else(|| v.get("message")).and_then(Value::as_str) {
                return e.to_owned();
            }
        }
        match crate::RpcStatus::decode(self.body.as_slice()) {
            Ok(s) if !s.message.is_empty() => s.message,
            _ => self.text(),
        }
    }
}

struct Doctor<'a> {
    o: &'a Options,
    client: reqwest::Client,
    /// Why the system has no CA roots for `client`, when it has none (`client`).
    no_roots: Option<String>,
    /// The proxy variables that are set for this address (`proxies`).
    proxies: Vec<&'static str>,
    checks: Vec<Check>,
}

/// What `auth_and_version` found out for `send`.
enum Next {
    /// Send the test span: the server is magpie-server (its `/v1/version`), or it refused the key (401 or 403), and
    /// `send` says what the key may do.
    Send,
    /// Do not send it, for this reason: the server did not show that it is magpie-server, and the key and the span go
    /// only to magpie-server.
    Skip(String),
}

/// The `send` message when `/v1/version` did not show magpie-server (the test looks for "not magpie-server").
const NOT_MAGPIE: &str = "not sent: the answer of GET /v1/version is not magpie-server's (see version), and the key and the span go only to magpie-server";

impl Doctor<'_> {
    fn add(&mut self, name: &'static str, status: Status, message: impl Into<String>, fix: Option<String>) {
        self.checks.push(Check { name, status, message: message.into(), fix });
    }

    fn pass(&mut self, name: &'static str, message: impl Into<String>) {
        self.add(name, Status::Pass, message, None);
    }

    fn fail(&mut self, name: &'static str, message: impl Into<String>, fix: impl Into<String>) {
        self.add(name, Status::Fail, message, Some(fix.into()));
    }

    fn skip(&mut self, name: &'static str, message: impl Into<String>) {
        self.add(name, Status::Skip, message, None);
    }

    fn failed(&self, name: &str) -> bool {
        self.checks.iter().any(|c| c.name == name && c.status == Status::Fail)
    }

    /// One request with the key and the tenant. Err: no answer, with the reason.
    async fn call(&self, req: reqwest::RequestBuilder, key: Option<&Key>) -> Result<Answer, String> {
        let req = match key {
            Some(k) => req.header("authorization", format!("Bearer {}", k.secret)),
            None => req,
        };
        let req = match &self.o.tenant {
            Some(t) => req.header(TENANT_HEADER, t),
            None => req,
        };
        let resp = req.send().await.map_err(|e| chain(&e))?;
        let status = resp.status().as_u16();
        let body = resp.bytes().await.map_err(|e| chain(&e))?.to_vec();
        Ok(Answer { status, body })
    }

    async fn get(&self, path: &str, key: Option<&Key>) -> Result<Answer, String> {
        self.call(self.client.get(format!("{}{path}", self.o.url)), key).await
    }

    /// `server`. False: there is nothing to check further (no answer, or not magpie-server).
    async fn server(&mut self) -> bool {
        let url = self.o.url.clone();
        if let (true, Some(e)) = (url.starts_with("https://"), self.no_roots.clone()) {
            // No root can trust the server's certificate: nothing is sent.
            self.fail("server", format!("no CA certificates on this system, so the TLS certificate of {url} cannot be checked ({e})"), no_ca_fix());
            return false;
        }
        match self.get("/healthz", None).await {
            Err(e) => {
                let fix = no_answer_fix(&e, &url, &self.proxies);
                self.fail("server", format!("no answer from {url}: {e}"), fix);
                false
            }
            Ok(a) if a.status == 200 && a.text() == crate::local::HEALTHY.trim() => {
                // Not "takes writes": a read-only server on a bucket says `ok` too (its `send` gets 405).
                self.pass("server", "it answers, and its store does not refuse writes (GET /healthz: ok)");
                true
            }
            Ok(a) if a.status == 503 => {
                let text = a.text();
                // The two lines of `upgrading.rs`: no other check can pass meanwhile, and none says more.
                let upgrade = match &text {
                    t if t.starts_with("the store is being upgraded") => Some("wait: the server takes writes and queries by itself when the upgrade is done"),
                    t if t.starts_with("the upgrade of the store failed") => Some("see the server's log: it says why, and what to do now"),
                    _ => None,
                };
                self.fail("server", format!("it answers, but GET /healthz says: {text}"), upgrade.unwrap_or("see the server's log; a full disk: free space (https://docs.magpiedb.com/operations/disk-full)"));
                upgrade.is_none()
            }
            Ok(a) if a.status == 403 && a.text().contains("HOST_NOT_ALLOWED") => {
                self.fail("server", "it does not answer to this host name (HOST_NOT_ALLOWED)", "use the server's IP address in --url, or start the server with --allowed-host <name>");
                false
            }
            Ok(a) => {
                let fix = "give --url the OTLP/HTTP address of magpie-server (default http://127.0.0.1:4318; 4317 is the gRPC port)";
                let fix = match proxy_note(&self.proxies) {
                    Some(note) => format!("{fix}; {note}"),
                    None => fix.to_owned(),
                };
                self.fail("server", format!("{url} answers GET /healthz with {}: it is not the OTLP/HTTP port of magpie-server", a.status), fix);
                false
            }
        }
    }

    /// `auth` and `version`. Returns the answer of `GET /v1/version` when it is magpie-server's, and whether `send`
    /// may run.
    async fn auth_and_version(&mut self) -> (Option<Value>, Next) {
        let read_key = self.o.read_key.as_ref().or(self.o.key.as_ref());
        let no_answer = |e: &str| (format!("no answer: {e}"), Next::Skip("not sent: GET /v1/version got no answer (see auth)".into()));
        let open = match self.get("/v1/version", None).await {
            Ok(a) => a,
            Err(e) => {
                let (message, next) = no_answer(&e);
                self.fail("auth", message, "run the doctor again; if it fails again, see the server's log");
                self.skip("version", "no answer");
                return (None, next);
            }
        };
        let answer = match open.status {
            200 => {
                let extra = if read_key.is_some() { " (the key given is not needed)" } else { "" };
                self.pass("auth", format!("the server takes requests with no API key{extra}"));
                open
            }
            401 => {
                let Some(key) = read_key else {
                    // `send` goes without a key too, and says what the key needs.
                    self.fail("auth", "the server needs an API key, and none was given", KEY_FIX);
                    self.skip("version", "it needs a key with the read right");
                    return (None, Next::Send);
                };
                let a = match self.get("/v1/version", Some(key)).await {
                    Ok(a) => a,
                    Err(e) => {
                        let (message, next) = no_answer(&e);
                        self.fail("auth", message, "run the doctor again; if it fails again, see the server's log");
                        self.skip("version", "no answer");
                        return (None, next);
                    }
                };
                match a.status {
                    200 => {
                        self.pass("auth", "the server needs an API key, and takes this one");
                        a
                    }
                    401 => {
                        self.fail("auth", "the server needs an API key, and does not know this one", UNKNOWN_KEY_FIX);
                        self.skip("version", "it needs a key with the read right");
                        return (None, Next::Send);
                    }
                    403 if a.error().contains(TENANT_HEADER) => {
                        self.fail("auth", format!("the server refused --tenant: {}", a.error()), TENANT_OF_KEY);
                        self.skip("version", "the server refused the request (see auth)");
                        return (None, Next::Send);
                    }
                    403 => {
                        self.fail(
                            "auth",
                            format!("the key has no read right: {}", a.error()),
                            "the check reads its test span back: use a key with read,write, or set MAGPIE_READ_KEY to a key with read",
                        );
                        self.skip("version", "it needs a key with the read right");
                        return (None, Next::Send);
                    }
                    404 => return (None, self.no_version()),
                    s => {
                        self.fail("auth", format!("GET /v1/version answers {s}: {}", a.error()), "see the server's log");
                        self.skip("version", "no version");
                        return (None, Next::Skip(format!("not sent: GET /v1/version answers {s} (see auth)")));
                    }
                }
            }
            404 => return (None, self.no_version()),
            s => {
                self.fail("auth", format!("GET /v1/version answers {s}: {}", open.error()), "see the server's log");
                self.skip("version", "no version");
                return (None, Next::Skip(format!("not sent: GET /v1/version answers {s} (see auth)")));
            }
        };
        let mine = env!("CARGO_PKG_VERSION");
        let v = magpiedb::internals::plain_json(&String::from_utf8_lossy(&answer.body)).ok().filter(|v| v.get("name").and_then(Value::as_str) == Some("magpie-server"));
        let Some(v) = v else {
            self.fail("version", "GET /v1/version did not answer as magpie-server does", "give --url the OTLP/HTTP address of magpie-server");
            return (None, Next::Skip(NOT_MAGPIE.into()));
        };
        let theirs = v.get("version").and_then(Value::as_str).unwrap_or("?").to_owned();
        if theirs == mine {
            self.pass("version", format!("{theirs}, the same as this doctor (store format {}, GenAI mapping v{})", v["storeFormat"], v["genaiMapping"]));
        } else {
            self.fail("version", format!("the server is {theirs}, this doctor is {mine}"), SAME_RELEASE);
        }
        (Some(v), Next::Send)
    }

    /// `auth` and `version` when the server has no `GET /v1/version`: an older magpie-server, or another program.
    fn no_version(&mut self) -> Next {
        self.skip("auth", "cannot tell: the server has no GET /v1/version");
        self.fail("version", format!("the server has no GET /v1/version: it is older than this doctor ({}), or not magpie-server", env!("CARGO_PKG_VERSION")), SAME_RELEASE);
        Next::Skip(NOT_MAGPIE.into())
    }

    /// `send`: the test span. True: the server took it.
    async fn send(&mut self, span: &Made) -> bool {
        let body = span.request().encode_to_vec();
        let req = self.client.post(format!("{}/v1/traces", self.o.url)).header("content-type", "application/x-protobuf").body(body);
        let a = match self.call(req, self.o.key.as_ref()).await {
            Ok(a) => a,
            Err(e) => {
                self.fail("send", format!("no answer: {e}"), "run the doctor again; if it fails again, see the server's log");
                return false;
            }
        };
        if a.status == 200 {
            let refused = ExportTraceServiceResponse::decode(a.body.as_slice()).ok().and_then(|r| r.partial_success).filter(|p| p.rejected_spans > 0);
            if let Some(p) = refused {
                self.fail("send", format!("the server refused the test span: {}", p.error_message), "a bug: please report it with this output");
                return false;
            }
            self.pass("send", format!("1 test span taken over OTLP/HTTP (protobuf): trace {}", span.trace_id));
            return true;
        }
        let error = a.error();
        let fix = match a.status {
            401 if self.o.key.is_none() => KEY_FIX.to_owned(),
            401 => UNKNOWN_KEY_FIX.to_owned(),
            403 if error.contains(TENANT_HEADER) => TENANT_OF_KEY.into(),
            403 => "an app needs a key with the write right (and the doctor read,write)".into(),
            400 if error.contains("is required") && error.contains(TENANT_HEADER) => "this server keeps one store per tenant: give --tenant <id>".into(),
            400 if error.contains("no tenants") => "this server has one store: leave out --tenant".into(),
            405 => "this server is read-only (it reads its store from a bucket): check the writer server".into(),
            429 => "the server is busy: run the doctor again in a moment".into(),
            503 => "the store cannot write now: see the server's log (a full disk: https://docs.magpiedb.com/operations/disk-full)".into(),
            _ => "see the server's log".into(),
        };
        self.fail("send", format!("POST /v1/traces answers {}: {error}", a.status), fix);
        false
    }

    /// `query`: looks for the test span by its word until it is found or `wait` is over.
    async fn query(&mut self, span: &Made, sent: Instant) {
        let key = self.o.read_key.as_ref().or(self.o.key.as_ref());
        let body = json!({"filter": {"text": {"words": span.word}}, "limit": 10}).to_string();
        loop {
            let req = self.client.post(format!("{}/v1/search", self.o.url)).header("content-type", "application/json").body(body.clone());
            let a = match self.call(req, key).await {
                Ok(a) => a,
                Err(e) => return self.fail("query", format!("no answer: {e}"), "run the doctor again; if it fails again, see the server's log"),
            };
            if a.status != 200 {
                return self.fail("query", format!("POST /v1/search answers {}: {}", a.status, a.error()), "see the server's log");
            }
            let found = magpiedb::internals::plain_json(&String::from_utf8_lossy(&a.body))
                .ok()
                .and_then(|v| v.get("spans").and_then(Value::as_array).cloned())
                .is_some_and(|spans| spans.iter().any(|s| s["traceId"] == span.trace_id.as_str() && s["spanId"] == span.span_id.as_str()));
            if found {
                return self.pass("query", format!("the test span is found by its word, {:.1} s after it was sent", sent.elapsed().as_secs_f64()));
            }
            if sent.elapsed() >= self.o.wait {
                return self.fail(
                    "query",
                    format!("the server took the test span, but a search does not find it after {} s", self.o.wait.as_secs_f64()),
                    "a span is found after the next commit (0.5 s, and the time of the commit): on a busy machine give --wait 60s; else see the server's log",
                );
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

/// The request that deletes the test trace, and the same as a curl command.
fn delete(o: &Options, trace_id: &str) -> Value {
    let body = json!({"traceIds": [trace_id]});
    // `-sS`: quiet, but an error shows. A local server: `--noproxy '*'`, as the doctor itself takes no proxy there;
    // curl reads `http_proxy` also for a local address, and the delete failed with no word (re-check, F1).
    let mut curl = "curl -sS".to_owned();
    if loopback(&o.url) {
        curl.push_str(" --noproxy '*'");
    }
    if let Some(ca) = &o.ca {
        curl.push_str(&format!(" --cacert {}", quote(&ca.display().to_string())));
    }
    // Quoted: `[::1]` of an IPv6 address is a glob in zsh ("no matches found").
    curl.push_str(&format!(" {} -H 'content-type: application/json'", quote(&format!("{}/v1/traces/delete", o.url))));
    if let Some(k) = &o.key {
        curl.push_str(&format!(" -H \"authorization: Bearer {}\"", k.shell));
    }
    if let Some(t) = &o.tenant {
        curl.push_str(&format!(" -H {}", quote(&format!("{TENANT_HEADER}: {t}"))));
    }
    curl.push_str(&format!(" -d '{body}'"));
    json!({"method": "POST", "path": "/v1/traces/delete", "body": body, "curl": curl})
}

const KEY_FIX: &str = "set MAGPIE_KEY to a key with the rights read,write (or give --key-file <file>); make one where the server runs: magpie-server keygen --rights read,write --keys-file keys.jsonl (the file of its --keys-file)";
const UNKNOWN_KEY_FIX: &str = "check the key: keygen shows it once, and it starts with mgp_; its line must be in the server's --keys-file (read again every 2 s)";
const SAME_RELEASE: &str = "use the same release of magpie-server for the server and the doctor (https://docs.magpiedb.com/install)";
/// A server with API keys and tenants takes the tenant from the key: `x-magpie-tenant` may only name that same one.
const TENANT_OF_KEY: &str = "leave out --tenant: with API keys the tenant comes from the key (or use a key of that tenant)";

/// The proxy variables that the HTTP client reads for `url` and that are set. reqwest 0.13 reads them with hyper-util
/// 0.1 (`client/proxy/matcher.rs`): `HTTP_PROXY` or `HTTPS_PROXY`, else `ALL_PROXY`, each name in capitals or not,
/// and none at all in a CGI program (`REQUEST_METHOD` is set). Empty for a host of this machine: `client` sends to it
/// with no proxy. The values are never shown: a proxy URL can hold a password.
fn proxies(url: &str) -> Vec<&'static str> {
    if loopback(url) || std::env::var_os("REQUEST_METHOD").is_some() {
        return Vec::new();
    }
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let scheme = if url.starts_with("https://") { ["HTTPS_PROXY", "https_proxy"] } else { ["HTTP_PROXY", "http_proxy"] };
    scheme.into_iter().chain(["ALL_PROXY", "all_proxy"]).filter(|n| set(n)).collect()
}

/// The host of `url` is this machine: `localhost`, a name in `.localhost`, `127.0.0.0/8` or `::1`. A proxy cannot
/// reach it: its `127.0.0.1` is the proxy's own machine.
fn loopback(url: &str) -> bool {
    let Some(host) = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase())) else {
        return false;
    };
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    }
}

/// A line about the proxy variables, when one is set for the address.
fn proxy_note(proxies: &[&str]) -> Option<String> {
    (!proxies.is_empty()).then(|| format!("a proxy variable is set ({}), so the request may go through that proxy: check the proxy, or add the server's host to NO_PROXY", proxies.join(", ")))
}

/// What to do when a request got no answer, from the words of the error and the proxy variables that are set.
fn no_answer_fix(error: &str, url: &str, proxies: &[&str]) -> String {
    let e = error.to_ascii_lowercase();
    let tls = url.starts_with("https://") && ["certificate", "unknownissuer", "issuer", "invalidcontenttype", "corrupt message", "wrong version"].iter().any(|w| e.contains(w));
    match proxy_note(proxies) {
        // Through a proxy, "refused" and a timeout are of the proxy. A TLS error is of the server, or of a proxy that
        // reads TLS.
        Some(note) if tls => format!("{}; {note}", direct_fix(&e, url)),
        Some(note) => note,
        None => direct_fix(&e, url),
    }
}

/// `no_answer_fix` with no proxy. `e`: the error in small letters.
fn direct_fix(e: &str, url: &str) -> String {
    let https = url.starts_with("https://");
    if e.contains("refused") {
        "nothing listens there. Start the server: magpie-server --dir ./traces (or give --url with its address)".into()
    } else if https && (e.contains("certificate") || e.contains("unknownissuer") || e.contains("issuer")) {
        "the server's TLS certificate is not trusted here: give --ca <the PEM file of the CA that signed it>".into()
    } else if https && (e.contains("invalidcontenttype") || e.contains("corrupt message") || e.contains("wrong version")) {
        "the server has no TLS: use http:// in --url".into()
    } else if !https && (e.contains("closed") || e.contains("invalid http version") || e.contains("parse") || e.contains("unexpected message") || e.contains("connection was not ready")) {
        "the answer is not HTTP/1.1: give the OTLP/HTTP port (default 4318; 4317 is gRPC), or, if the server uses TLS (--tls-cert), https:// (and --ca for a private CA)".into()
    } else if e.contains("timed out") || e.contains("timeout") {
        format!("no answer in {} s: check the address, and that no firewall is in the way", REQUEST_TIMEOUT.as_secs())
    } else {
        "check --url: the OTLP/HTTP address of magpie-server (default http://127.0.0.1:4318)".into()
    }
}

/// An error and its causes, in one line.
fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let t = s.to_string();
        if !out.contains(&t) {
            out.push_str(": ");
            out.push_str(&t);
        }
        source = s.source();
    }
    out
}

/// The key of `--key-file <file>`, else of the variable `var`; None: neither. Err: the file cannot be used.
pub fn key(file: Option<&std::path::Path>, var: &'static str) -> Result<Option<Key>, String> {
    let Some(path) = file else {
        return Ok(std::env::var(var).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).map(|secret| Key { secret, shell: format!("${var}") }));
    };
    let secret = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?.trim().to_owned();
    if secret.is_empty() {
        return Err(format!("{}: the file is empty; it must hold the key (mgp_...)", path.display()));
    }
    if secret.starts_with('{') || secret.contains('\n') {
        return Err(format!("{}: give a file with the key itself (mgp_...), not the server's key file (it holds only hashes)", path.display()));
    }
    Ok(Some(Key { secret, shell: format!("$(cat {})", quote(&path.display().to_string())) }))
}

/// A shell word: `'...'`, with each `'` in it closed and opened again.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The test span: new random ids, and a new random word in its input.
struct Made {
    trace_id: String,
    span_id: String,
    word: String,
    trace: [u8; 16],
    span: [u8; 8],
}

impl Made {
    fn new() -> Made {
        let rng = SystemRandom::new();
        let (mut trace, mut span, mut letters) = ([0u8; 16], [0u8; 8], [0u8; 12]);
        for b in [&mut trace[..], &mut span[..], &mut letters[..]] {
            rng.fill(b).expect("random bytes");
        }
        // Letters only: one word for the tokenizer, whatever it does with digits.
        let word = format!("magpiedoctor{}", letters.iter().map(|b| (b'a' + b % 26) as char).collect::<String>());
        Made { trace_id: hex(&trace), span_id: hex(&span), word, trace, span }
    }

    fn request(&self) -> ExportTraceServiceRequest {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let text = |k: &str, v: String| KeyValue { key: k.into(), value: Some(AnyValue { value: Some(any_value::Value::StringValue(v)) }), ..Default::default() };
        let span = Span {
            trace_id: self.trace.to_vec(),
            span_id: self.span.to_vec(),
            name: "magpie-server doctor".into(),
            kind: SpanKind::Internal as i32,
            start_time_unix_nano: now,
            end_time_unix_nano: now + 1_000_000,
            attributes: vec![text("gen_ai.prompt", format!("magpie-server doctor test span {}", self.word))],
            ..Default::default()
        };
        ExportTraceServiceRequest {
            resource_spans: vec![ResourceSpans {
                resource: Some(Resource { attributes: vec![text("service.name", SERVICE.into())], ..Default::default() }),
                scope_spans: vec![ScopeSpans { scope: Some(InstrumentationScope { name: "magpie-server doctor".into(), ..Default::default() }), spans: vec![span], ..Default::default() }],
                ..Default::default()
            }],
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The HTTP client, and the error of the system's CA roots when it has none (then the client trusts no TLS server,
/// and `server` fails an `https://` URL). Err: `--ca` cannot be used.
pub(crate) fn client(o: &Options) -> Result<(reqwest::Client, Option<String>), String> {
    let builder = || {
        let b = reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT).timeout(REQUEST_TIMEOUT).user_agent(concat!("magpie-server-doctor/", env!("CARGO_PKG_VERSION")));
        // A proxy cannot reach this machine's server; with a proxy variable set, a server that runs here failed.
        if loopback(&o.url) {
            b.no_proxy()
        } else {
            b
        }
    };
    if let Some(path) = &o.ca {
        let pem = std::fs::read(path).map_err(|e| format!("--ca {}: {e}", path.display()))?;
        let certs = reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| format!("--ca {}: {}", path.display(), chain(&e)))?;
        if certs.is_empty() {
            return Err(format!("--ca {}: no certificate in the file (PEM is needed)", path.display()));
        }
        let c = builder().tls_certs_only(certs).build().map_err(|e| format!("the HTTP client: {}", chain(&e)))?;
        return Ok((c, None));
    }
    // reqwest 0.13 (rustls) reads the system's roots when it builds the client, for http:// too (rustls-platform-verifier
    // 0.7.1 `Verifier::new`). On Linux that is rustls-native-certs 0.8.5: the files of SSL_CERT_FILE and SSL_CERT_DIR
    // when one is set, else the usual places (openssl-probe), and none at all is an error. A slim container
    // (debian:bookworm-slim) has none, and every doctor run stopped with exit code 2, "wrong flags" (customer test of
    // 0.1.0). The client with an empty root list differs only in that, and builds: it serves http://.
    let e = match builder().build() {
        Ok(c) => return Ok((c, None)),
        Err(e) => chain(&e),
    };
    let c = builder().tls_certs_only(Vec::<reqwest::Certificate>::new()).build().map_err(|_| format!("the HTTP client: {e}"))?;
    Ok((c, Some(e)))
}

/// The fix of an `https://` URL with no `--ca` on a system with no CA certificates.
fn no_ca_fix() -> String {
    let fix = "install the system's CA certificates (Debian/Ubuntu, as root: apt-get update && apt-get install -y ca-certificates), or give --ca <the PEM file of the CA that signed the server's certificate>";
    // rustls-native-certs reads only these when one is set (SSL_CERT_FILE even when empty; SSL_CERT_DIR is a list of
    // folders, and an empty one is not set).
    let set: Vec<&str> = [("SSL_CERT_FILE", true), ("SSL_CERT_DIR", false)].into_iter().filter(|(name, empty)| std::env::var_os(name).is_some_and(|v| *empty || !v.is_empty())).map(|(name, _)| name).collect();
    match set[..] {
        [] => fix.into(),
        [name] => format!("{fix}. {name} is set, and then only it is read: check it, or unset it"),
        _ => format!("{fix}. {} are set, and then only they are read: check them, or unset them", set.join(" and ")),
    }
}

/// Runs the checks. Err: the options cannot be used (`--ca`).
pub async fn run(o: &Options) -> Result<Report, String> {
    let (client, no_roots) = client(o)?;
    let mut d = Doctor { o, client, no_roots, proxies: proxies(&o.url), checks: Vec::new() };
    let mut server = None;
    let mut test_span = None;
    if d.server().await {
        let next;
        (server, next) = d.auth_and_version().await;
        let span = Made::new();
        let sent = match next {
            Next::Send => d.send(&span).await,
            Next::Skip(why) => {
                d.skip("send", why);
                false
            }
        };
        let at = Instant::now();
        if sent {
            test_span = Some(TestSpan { trace_id: span.trace_id.clone(), span_id: span.span_id.clone(), word: span.word.clone(), service: SERVICE, delete: delete(o, &span.trace_id) });
        }
        if !sent {
            d.skip("query", "no test span was taken");
        } else if d.failed("auth") {
            d.skip("query", "it needs a key with the read right (see auth)");
        } else {
            d.query(&span, at).await;
        }
    } else {
        for name in &CHECKS[1..] {
            d.skip(name, "the server check failed");
        }
    }
    let ok = d.checks.iter().all(|c| c.status == Status::Pass);
    Ok(Report { ok, url: o.url.clone(), doctor_version: env!("CARGO_PKG_VERSION"), server, checks: d.checks, test_span })
}

/// The report in short lines, for a person.
pub fn human(r: &Report) -> String {
    let mut out = format!("magpie-server doctor {}: {}\n", r.doctor_version, r.url);
    for c in &r.checks {
        let status = match c.status {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Skip => "SKIP",
        };
        out.push_str(&format!("{status}  {:<7}  {}\n", c.name, c.message));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("      {:<7}  fix: {fix}\n", ""));
        }
    }
    let failed = r.checks.iter().filter(|c| c.status == Status::Fail).count();
    let skipped = r.checks.iter().filter(|c| c.status == Status::Skip).count();
    if r.ok {
        out.push_str(&format!("All {} checks passed.\n", r.checks.len()));
    } else {
        out.push_str(&format!("{failed} of {} checks failed, {skipped} skipped.\n", r.checks.len()));
    }
    if let Some(t) = &r.test_span {
        out.push_str(&format!("The test span stays in the store (trace {}, service {}). To delete it:\n  {}\n", t.trace_id, t.service, t.delete["curl"].as_str().unwrap_or("")));
    }
    out
}

/// `--url`: `http(s)://host:port`. A `/` at the end and the OTLP path `/v1/traces` are taken off (the value of
/// `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` works too).
pub fn url(s: &str) -> Result<String, String> {
    let s = s.trim().trim_end_matches('/');
    let s = s.strip_suffix("/v1/traces").unwrap_or(s);
    let parsed = reqwest::Url::parse(s).map_err(|e| format!("--url {s:?}: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("--url {s:?}: must be http://host:port or https://host:port"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("--url: no user or password in the address (an API key goes in MAGPIE_KEY)".into());
    }
    if parsed.path() != "/" || parsed.query().is_some() {
        return Err(format!("--url {s:?}: give the address of the server with no path (http://127.0.0.1:4318)"));
    }
    // The parsed form: `http://h:` and `http://h:80` are `http://h`, a host name in lower case.
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_takes_the_otlp_path_off() {
        assert_eq!(url("http://127.0.0.1:4318/").unwrap(), "http://127.0.0.1:4318");
        assert_eq!(url("https://magpie-host:4318/v1/traces").unwrap(), "https://magpie-host:4318");
        assert_eq!(url("http://Magpie-Host:").unwrap(), "http://magpie-host");
        assert!(url("http://user:pw@host:4318").is_err(), "a password is not printed back");
        assert!(url("127.0.0.1:4318").is_err());
        assert!(url("ftp://host:1").is_err());
        assert!(url("http://host:4318/other").is_err());
    }

    #[test]
    fn the_test_word_is_one_new_word_of_letters() {
        let (a, b) = (Made::new(), Made::new());
        assert_ne!(a.word, b.word);
        assert_ne!(a.trace_id, b.trace_id);
        assert!(a.word.len() == 24 && a.word.bytes().all(|c| c.is_ascii_lowercase()), "{}", a.word);
        assert_eq!((a.trace_id.len(), a.span_id.len()), (32, 16));
    }

    /// The delete command of an IPv6 address runs in zsh, the default shell of macOS: `[::1]` unquoted is a glob
    /// there, and zsh stops with "no matches found" (the review of the doctor). Each part of the command is one word
    /// for the shell: run with `printf` for `curl`, it prints them one per line.
    #[test]
    fn the_delete_command_of_an_ipv6_address_runs_in_zsh() {
        let o = Options { url: "http://[::1]:4318".into(), key: None, read_key: None, tenant: Some("acme".into()), ca: Some("my ca.pem".into()), wait: Duration::from_secs(1) };
        let curl = delete(&o, "0af7651916cd43dd8448eb211c80319c")["curl"].as_str().unwrap().to_owned();
        assert!(curl.contains(" 'http://[::1]:4318/v1/traces/delete' "), "{curl}");
        for shell in ["zsh", "sh"] {
            let Ok(out) = std::process::Command::new(shell).arg("-c").arg(curl.replacen("curl", "printf '%s\\n'", 1)).output() else {
                eprintln!("{shell} is not here: not run");
                continue;
            };
            let printed = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{shell}: {curl}: {}", String::from_utf8_lossy(&out.stderr));
            let words: Vec<&str> = printed.lines().collect();
            assert_eq!(words[..6], ["-sS", "--noproxy", "*", "--cacert", "my ca.pem", "http://[::1]:4318/v1/traces/delete"], "{shell}");
            assert!(words.contains(&"x-magpie-tenant: acme") && words.last() == Some(&r#"{"traceIds":["0af7651916cd43dd8448eb211c80319c"]}"#), "{shell}: {words:?}");
        }
    }

    /// `--url` with the gRPC port by mistake: the gRPC server speaks first (HTTP/2 SETTINGS), and the HTTP/1.1 client
    /// gets bytes it did not ask for. On Linux that error says "received unexpected message from connection" (the
    /// first CI run on GitHub's Linux runners, 2026-12-06); on macOS it said "closed". Both give the gRPC hint.
    #[test]
    fn the_grpc_port_by_mistake_gets_the_grpc_hint_on_linux_too() {
        let linux = "error sending request for url (http://127.0.0.1:37805/healthz): client error (SendRequest): received unexpected message from connection";
        // The same mistake, when the server's first HTTP/2 frame ends the connection before the request is sent
        // (CI on Linux, run 47640463259 of 0bc96c5b): a race, so either error can come.
        let not_ready = "error sending request for url (http://127.0.0.1:38705/healthz): client error (Canceled): operation was canceled: connection was not ready";
        for error in [linux, not_ready] {
            let fix = no_answer_fix(error, "http://127.0.0.1:4317", &[]);
            assert!(fix.contains("default 4318; 4317 is gRPC"), "{error}: {fix}");
            // Over TLS the same words are not a gRPC port: the hint stays the general one.
            assert!(!no_answer_fix(error, "https://127.0.0.1:4317", &[]).contains("4317 is gRPC"));
        }
    }

    #[test]
    fn a_quoted_word_survives_the_shell() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
    }
}
