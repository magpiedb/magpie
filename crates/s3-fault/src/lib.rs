//! A proxy that makes faults on purpose, for the S3 tests (`crates/server/tests/s3.rs`). Not part of the product.
//!
//! It stands between Magpie and an S3 service that speaks plain HTTP (the MinIO of the tests) and passes every
//! request on as it came (the `Host` header too: the signature of a request stays valid). A test adds rules. A rule
//! names requests (method, parts of the path, parts of the body) and a fault:
//!
//! - `Refuse`: the request does not reach the service; the client gets an error answer (503 SlowDown, 500
//!   InternalError, 403 ...), with a body in the shape of AWS.
//! - `Cut`: the request does not reach the service; the connection is reset.
//! - `AnswerLost`: the request REACHES the service (a write happens), and the client gets an error answer instead.
//! - `Lose`: the request REACHES the service, and the connection is reset with no answer.
//! - `Hold`: the request reaches the service, and its answer comes this much later (after the client gave up).
//! - `Delay`: the request waits before it is passed on (a slow service).
//! - `Trickle`: the answer comes in small pieces (a thin line).
//!
//! Real S3 does all of these (AWS: "an InternalError may be returned although the request was done"); MinIO on
//! localhost does none of them by itself. The proxy keeps a list of every request it saw (`Proxy::seen`).
//!
//! Plain threads and blocking sockets: one thread per connection. A thread ends when its client closes, or after
//! `IDLE` with no byte: no thread of a test that was stopped runs on.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A connection with no byte for this long is closed.
const IDLE: Duration = Duration::from_secs(120);
/// A body up to this size is kept in the list of requests seen (a manifest is far below it).
const KEEP_BODY: usize = 1 << 20;

/// The body of an S3 error answer, as AWS sends it.
pub fn aws_error(code: &str, message: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{code}</Code><Message>{message}</Message><RequestId>FAULTPROXY000001</RequestId><HostId>fault-proxy-host-id</HostId></Error>")
}

#[derive(Clone, Debug)]
pub enum Fault {
    /// Not passed on. The client gets `status` and `body`.
    Refuse { status: u16, body: String },
    /// Not passed on. The connection is reset.
    Cut,
    /// Passed on (the service does the request). The client gets `status` and `body` instead of the answer.
    AnswerLost { status: u16, body: String },
    /// Passed on (the service does the request). The connection is then reset: no answer.
    Lose,
    /// Passed on at once; the answer is held back this long, or until the rule is taken away.
    Hold(Duration),
    /// Passed on after this long, or when the rule is taken away.
    Delay(Duration),
    /// Passed on at once; the body of the answer comes in 16 pieces over this time.
    Trickle(Duration),
}

impl Fault {
    /// 503 SlowDown, as S3 answers when it wants fewer requests. Not passed on.
    pub fn slow_down() -> Fault {
        Fault::Refuse { status: 503, body: aws_error("SlowDown", "Please reduce your request rate.") }
    }

    /// 409 ConditionalRequestConflict, as S3 answers a create while another one of the same key is on its way. Not
    /// passed on.
    pub fn conflict() -> Fault {
        Fault::Refuse { status: 409, body: aws_error("ConditionalRequestConflict", "The conditional request cannot succeed due to a conflicting operation against this resource.") }
    }

    /// 500 InternalError. Not passed on.
    pub fn internal_error() -> Fault {
        Fault::Refuse { status: 500, body: aws_error("InternalError", "We encountered an internal error. Please try again.") }
    }

    /// The request is done by the service, and the client gets 500 InternalError.
    pub fn done_then_internal_error() -> Fault {
        Fault::AnswerLost { status: 500, body: aws_error("InternalError", "We encountered an internal error. Please try again.") }
    }

    fn name(&self) -> &'static str {
        match self {
            Fault::Refuse { .. } => "refuse",
            Fault::Cut => "cut",
            Fault::AnswerLost { .. } => "answer-lost",
            Fault::Lose => "lose",
            Fault::Hold(_) => "hold",
            Fault::Delay(_) => "delay",
            Fault::Trickle(_) => "trickle",
        }
    }
}

/// Which requests get a fault. Every condition that is set must hold.
#[derive(Clone, Debug)]
pub struct Rule {
    /// "PUT", "GET", ...; empty: any method.
    method: String,
    /// Each must be in the request target (path and query, as sent: percent-encoded).
    has: Vec<String>,
    /// Each must be in the body.
    body_has: Vec<String>,
    /// None may be in the body.
    body_lacks: Vec<String>,
    /// The first `skip` requests that the rule names pass with no fault.
    skip: u64,
    /// Then this many get the fault; the ones after pass.
    times: u64,
    fault: Fault,
}

impl Rule {
    /// Every request with this method ("" for any) whose target holds `part` gets `fault`, until the rule is
    /// taken away.
    pub fn on(method: &str, part: &str, fault: Fault) -> Rule {
        Rule { method: method.into(), has: vec![part.into()], body_has: Vec::new(), body_lacks: Vec::new(), skip: 0, times: u64::MAX, fault }
    }

    pub fn has(mut self, part: &str) -> Rule {
        self.has.push(part.into());
        self
    }

    pub fn body_has(mut self, part: &str) -> Rule {
        self.body_has.push(part.into());
        self
    }

    pub fn body_lacks(mut self, part: &str) -> Rule {
        self.body_lacks.push(part.into());
        self
    }

    pub fn skip(mut self, n: u64) -> Rule {
        self.skip = n;
        self
    }

    pub fn times(mut self, n: u64) -> Rule {
        self.times = n;
        self
    }

    fn names(&self, method: &str, target: &str, body: &[u8]) -> bool {
        let in_body = |part: &String| body.windows(part.len().max(1)).any(|w| w == part.as_bytes());
        (self.method.is_empty() || self.method == method) && self.has.iter().all(|p| target.contains(p.as_str())) && self.body_has.iter().all(in_body) && !self.body_lacks.iter().any(in_body)
    }
}

/// A request the proxy saw.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The connection it came on: 1 is the first one that the proxy took.
    pub connection: u64,
    pub method: String,
    /// Path and query, as sent.
    pub target: String,
    /// The body, when it is at most 1 MiB (else empty).
    pub body: Vec<u8>,
    pub body_bytes: usize,
    /// The fault it got, if any.
    pub fault: Option<&'static str>,
    /// True: the service got the request.
    pub passed_on: bool,
    /// The status the client was sent. None: no answer (a reset), or the answer could not be sent.
    pub status: Option<u16>,
    pub at: Instant,
}

/// The handle of a rule: to ask how often it fired, and to take it away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleId(u64);

struct Slot {
    id: u64,
    rule: Rule,
    /// Requests the rule named so far.
    named: u64,
    /// Requests that got its fault.
    fired: u64,
    /// Of those: the fault is made. For a fault that passes the request on: the service has done the request.
    done: u64,
    /// The bodies of the requests that got the fault, each once.
    bodies: HashSet<Vec<u8>>,
}

#[derive(Default)]
struct State {
    rules: Vec<Slot>,
    next_id: u64,
    seen: Vec<Seen>,
    connections: u64,
}

struct Shared {
    upstream: String,
    state: Mutex<State>,
    stop: AtomicBool,
}

pub struct Proxy {
    port: u16,
    shared: Arc<Shared>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port)); // wakes the accept loop
    }
}

impl Proxy {
    /// A proxy on a free port of 127.0.0.1 in front of `upstream`: `host:port` or `http://host:port`.
    pub fn start(upstream: &str) -> io::Result<Proxy> {
        let upstream = upstream.strip_prefix("http://").unwrap_or(upstream).trim_end_matches('/').to_string();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared { upstream, state: Mutex::default(), stop: AtomicBool::new(false) });
        let for_loop = shared.clone();
        std::thread::Builder::new().name("fault-proxy".into()).spawn(move || {
            for client in listener.incoming() {
                if for_loop.stop.load(Relaxed) {
                    break;
                }
                let Ok(client) = client else { continue };
                let shared = for_loop.clone();
                let _ = std::thread::Builder::new().name("fault-proxy-conn".into()).spawn(move || {
                    let _ = serve(client, &shared);
                });
            }
        })?;
        Ok(Proxy { port, shared })
    }

    /// `http://127.0.0.1:<port>`: give it to Magpie as the S3 endpoint.
    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Rules are asked in the order they were added. The first one that names a request and is inside its
    /// window (`skip`, `times`) gives the fault.
    pub fn add(&self, rule: Rule) -> RuleId {
        let mut st = self.shared.state.lock().unwrap();
        st.next_id += 1;
        let id = st.next_id;
        st.rules.push(Slot { id, rule, named: 0, fired: 0, done: 0, bodies: HashSet::new() });
        RuleId(id)
    }

    pub fn remove(&self, id: RuleId) {
        self.shared.state.lock().unwrap().rules.retain(|s| s.id != id.0);
    }

    /// Takes every rule away: from now on every request passes.
    pub fn clear(&self) {
        self.shared.state.lock().unwrap().rules.clear();
    }

    /// How many requests got the fault of this rule (also one that still waits in a `Delay`). 0 when the rule is
    /// gone.
    pub fn fired(&self, id: RuleId) -> u64 {
        self.shared.state.lock().unwrap().rules.iter().find(|s| s.id == id.0).map_or(0, |s| s.fired)
    }

    /// How many requests with a body of their own got the fault of this rule: a request that a client sends again,
    /// because no answer came, has the same body and counts once.
    pub fn fired_for(&self, id: RuleId) -> usize {
        self.shared.state.lock().unwrap().rules.iter().find(|s| s.id == id.0).map_or(0, |s| s.bodies.len())
    }

    /// How many faults of this rule are made. For a fault that passes its request on (`AnswerLost`, `Lose`,
    /// `Hold`, `Delay`): the service has done the request, so what it wrote can be read now. A test that looks at
    /// the service after a fault waits for this, not for `fired`: a rule fires before its request is passed on.
    pub fn done(&self, id: RuleId) -> u64 {
        self.shared.state.lock().unwrap().rules.iter().find(|s| s.id == id.0).map_or(0, |s| s.done)
    }

    /// Every request seen so far, oldest first.
    pub fn seen(&self) -> Vec<Seen> {
        self.shared.state.lock().unwrap().seen.clone()
    }

    /// How many requests seen so far `f` says yes to.
    pub fn count(&self, f: impl Fn(&Seen) -> bool) -> usize {
        self.shared.state.lock().unwrap().seen.iter().filter(|s| f(s)).count()
    }
}

/// The head of a message: its first line and its headers, without the empty line.
struct Head {
    raw: Vec<u8>,
    first: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// None: the peer closed before the first byte.
fn read_head(r: &mut BufReader<TcpStream>) -> io::Result<Option<Head>> {
    let mut raw = Vec::new();
    loop {
        let before = raw.len();
        if r.read_until(b'\n', &mut raw)? == 0 {
            return if raw.is_empty() { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        if &raw[before..] == b"\r\n" || &raw[before..] == b"\n" {
            break;
        }
        if raw.len() > 256 << 10 {
            return Err(io::Error::other("a message head above 256 KiB"));
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or_default().to_string();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    Ok(Some(Head { raw, first, headers }))
}

/// The body of a message as it is on the wire (the frames of a chunked body are kept).
fn read_body(r: &mut BufReader<TcpStream>, head: &Head, no_body: bool, to_the_end: bool) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    if no_body {
        return Ok(body);
    }
    if head.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        loop {
            let from = body.len();
            r.read_until(b'\n', &mut body)?;
            let line = String::from_utf8_lossy(&body[from..]).trim().to_string();
            let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16).map_err(|_| io::Error::other(format!("a chunk size that is no number: {line:?}")))?;
            if size == 0 {
                // The trailer: lines up to the empty one.
                loop {
                    let from = body.len();
                    if r.read_until(b'\n', &mut body)? == 0 || &body[from..] == b"\r\n" || &body[from..] == b"\n" {
                        return Ok(body);
                    }
                }
            }
            let at = body.len();
            body.resize(at + size + 2, 0);
            r.read_exact(&mut body[at..])?;
        }
    }
    if let Some(n) = head.get("content-length") {
        let n: usize = n.parse().map_err(|_| io::Error::other("a content-length that is no number"))?;
        body.resize(n, 0);
        r.read_exact(&mut body)?;
    } else if to_the_end {
        r.read_to_end(&mut body)?;
    }
    Ok(body)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        412 => "Precondition Failed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Fault",
    }
}

/// An answer of the proxy itself.
fn answer(client: &mut TcpStream, status: u16, body: &str, head_only: bool) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status} {}\r\ncontent-type: application/xml\r\ncontent-length: {}\r\nx-amz-request-id: FAULTPROXY000001\r\nx-amz-id-2: fault-proxy-host-id\r\n\r\n", reason(status), body.len());
    client.write_all(head.as_bytes())?;
    if !head_only {
        client.write_all(body.as_bytes())?;
    }
    client.flush()
}

/// Ends a connection with a reset (RST), not a normal close: what a client sees when the network breaks.
fn reset(client: &TcpStream) {
    let _ = socket2::SockRef::from(client).set_linger(Some(Duration::ZERO));
    // The drop of the last handle closes the socket, and with linger 0 that is a reset.
}

/// The fault of `rule` is made (`Proxy::done`).
fn done(shared: &Shared, rule: u64) {
    if let Some(slot) = shared.state.lock().unwrap().rules.iter_mut().find(|s| s.id == rule) {
        slot.done += 1;
    }
}

/// Waits `d`, or until the rule is taken away (`Proxy::remove`, `Proxy::clear`): a test that is done with a slow
/// service does not wait for the rest of the delay.
fn wait(shared: &Shared, rule: u64, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && shared.state.lock().unwrap().rules.iter().any(|s| s.id == rule) {
        std::thread::sleep(Duration::from_millis(20).min(end.saturating_duration_since(Instant::now())));
    }
}

/// The service's answer to a request: its head and its body, as on the wire. Answers "100 Continue" are dropped.
fn round_trip(up: &mut Option<BufReader<TcpStream>>, upstream: &str, request: &[u8], head_only: bool) -> io::Result<(Head, Vec<u8>)> {
    for attempt in 0..2 {
        let fresh = up.is_none();
        if fresh {
            let s = TcpStream::connect(upstream)?;
            s.set_read_timeout(Some(IDLE))?;
            s.set_nodelay(true)?;
            *up = Some(BufReader::new(s));
        }
        let r = up.as_mut().expect("connected");
        let sent = r.get_mut().write_all(request).and_then(|()| r.get_mut().flush());
        let head = match sent.and_then(|()| read_head(r)) {
            Ok(Some(h)) => h,
            // A kept connection that the service had closed: once more on a new one.
            Ok(None) | Err(_) if !fresh && attempt == 0 => {
                *up = None;
                continue;
            }
            Ok(None) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e) => return Err(e),
        };
        let mut head = head;
        loop {
            let status: u16 = head.first.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            if (100..200).contains(&status) {
                head = read_head(r)?.ok_or(io::ErrorKind::UnexpectedEof)?;
                continue;
            }
            let closes = head.get("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
            let body = read_body(r, &head, head_only || status == 204 || status == 304, closes)?;
            if closes {
                *up = None;
            }
            return Ok((head, body));
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

fn serve(client: TcpStream, shared: &Shared) -> io::Result<()> {
    client.set_read_timeout(Some(IDLE))?;
    client.set_nodelay(true)?;
    let mut out = client.try_clone()?;
    let mut r = BufReader::new(client);
    let mut up: Option<BufReader<TcpStream>> = None;
    let connection = {
        let mut st = shared.state.lock().unwrap();
        st.connections += 1;
        st.connections
    };
    while let Some(head) = read_head(&mut r)? {
        let mut parts = head.first.split(' ');
        let (method, target) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
        let body = read_body(&mut r, &head, false, false)?;
        // The first rule that names the request and is inside its window.
        let fault = {
            let mut st = shared.state.lock().unwrap();
            let mut fault = None;
            for slot in st.rules.iter_mut() {
                if !slot.rule.names(&method, &target, &body) {
                    continue;
                }
                slot.named += 1;
                if slot.named > slot.rule.skip && slot.fired < slot.rule.times {
                    slot.fired += 1;
                    slot.bodies.insert(body.clone());
                    fault = Some((slot.id, slot.rule.fault.clone()));
                    break;
                }
            }
            fault
        };
        let (rule, fault) = fault.map_or((0, None), |(id, f)| (id, Some(f)));
        let head_only = method == "HEAD";
        let mut seen = Seen { connection, method, target, body_bytes: body.len(), body: if body.len() <= KEEP_BODY { body.clone() } else { Vec::new() }, fault: fault.as_ref().map(Fault::name), passed_on: false, status: None, at: Instant::now() };
        let note = |seen: Seen| shared.state.lock().unwrap().seen.push(seen);
        match &fault {
            Some(Fault::Refuse { status, body }) => {
                seen.status = answer(&mut out, *status, body, head_only).ok().map(|()| *status);
                note(seen);
                done(shared, rule);
                continue;
            }
            Some(Fault::Cut) => {
                note(seen);
                done(shared, rule);
                reset(&out);
                return Ok(());
            }
            Some(Fault::Delay(d)) => wait(shared, rule, *d),
            _ => {}
        }
        let mut request = head.raw;
        request.extend_from_slice(&body);
        let (answer_head, answer_body) = match round_trip(&mut up, &shared.upstream, &request, head_only) {
            Ok(a) => a,
            Err(e) => {
                note(seen);
                reset(&out);
                return Err(e);
            }
        };
        seen.passed_on = true;
        if fault.is_some() {
            done(shared, rule); // the service has done the request
        }
        match &fault {
            Some(Fault::AnswerLost { status, body }) => {
                seen.status = answer(&mut out, *status, body, head_only).ok().map(|()| *status);
                note(seen);
                continue;
            }
            Some(Fault::Lose) => {
                note(seen);
                reset(&out);
                return Ok(());
            }
            Some(Fault::Hold(d)) => {
                // Noted before the wait: a test can see that the service has done the request.
                note(seen.clone());
                wait(shared, rule, *d);
                let _ = out.write_all(&answer_head.raw).and_then(|()| out.write_all(&answer_body));
                let _ = out.shutdown(Shutdown::Both);
                return Ok(());
            }
            Some(Fault::Trickle(d)) => {
                note(seen);
                out.write_all(&answer_head.raw)?;
                for piece in answer_body.chunks(answer_body.len().div_ceil(16).max(1)) {
                    wait(shared, rule, *d / 16);
                    out.write_all(piece)?;
                }
                continue;
            }
            _ => {}
        }
        let status = answer_head.first.split(' ').nth(1).and_then(|c| c.parse().ok());
        let sent = out.write_all(&answer_head.raw).and_then(|()| out.write_all(&answer_body)).and_then(|()| out.flush());
        seen.status = sent.as_ref().ok().and(status);
        note(seen);
        sent?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small service: answers every request with 200 and "did <METHOD> <target> <body bytes>", and notes it.
    /// `chunked`: the answer body is sent in chunks.
    fn service(chunked: bool) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let got = Arc::new(Mutex::new(Vec::new()));
        let noted = got.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { break };
                let noted = noted.clone();
                std::thread::spawn(move || {
                    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                    let mut out = c.try_clone().unwrap();
                    let mut r = BufReader::new(c);
                    while let Ok(Some(head)) = read_head(&mut r) {
                        let Ok(body) = read_body(&mut r, &head, false, false) else { break };
                        let mut p = head.first.split(' ');
                        let text = format!("did {} {} {}", p.next().unwrap(), p.next().unwrap(), body.len());
                        noted.lock().unwrap().push(text.clone());
                        let res = if chunked {
                            let (a, b) = text.split_at(4);
                            write!(out, "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len())
                        } else {
                            write!(out, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{text}", text.len())
                        };
                        if res.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (addr, got)
    }

    /// One request on `conn`; (status, body) of the answer. The answers of the tests have a content-length, or
    /// are chunked with small chunks.
    fn ask(conn: &mut BufReader<TcpStream>, method: &str, target: &str, body: &str) -> io::Result<(u16, String)> {
        write!(conn.get_mut(), "{method} {target} HTTP/1.1\r\nhost: test\r\ncontent-length: {}\r\n\r\n{body}", body.len())?;
        let head = read_head(conn)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let status = head.first.split(' ').nth(1).unwrap().parse().unwrap();
        let raw = read_body(conn, &head, false, false)?;
        let text = String::from_utf8_lossy(&raw).into_owned();
        if head.get("transfer-encoding").is_some() {
            // Take the frames away: size line, data, size line, data, "0".
            let mut out = String::new();
            let mut lines = text.split("\r\n");
            while let Some(size) = lines.next() {
                if size == "0" || size.is_empty() {
                    break;
                }
                out.push_str(lines.next().unwrap_or_default());
            }
            return Ok((status, out));
        }
        Ok((status, text))
    }

    fn connect(p: &Proxy) -> BufReader<TcpStream> {
        let s = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        BufReader::new(s)
    }

    #[test]
    fn a_request_with_no_rule_passes_as_it_is() {
        for chunked in [false, true] {
            let (addr, got) = service(chunked);
            let p = Proxy::start(&addr).unwrap();
            let mut c = connect(&p);
            // Two requests on one connection: the proxy keeps it open.
            assert_eq!(ask(&mut c, "PUT", "/b/manifest/1.json", "hello").unwrap(), (200, "did PUT /b/manifest/1.json 5".into()));
            assert_eq!(ask(&mut c, "GET", "/b?list-type=2", "").unwrap(), (200, "did GET /b?list-type=2 0".into()));
            assert_eq!(*got.lock().unwrap(), ["did PUT /b/manifest/1.json 5", "did GET /b?list-type=2 0"]);
            let seen = p.seen();
            assert_eq!(seen.len(), 2);
            assert!(seen.iter().all(|s| s.passed_on && s.fault.is_none() && s.status == Some(200)));
            assert_eq!(seen[0].body, b"hello");
        }
    }

    #[test]
    fn a_refused_request_does_not_reach_the_service() {
        let (addr, got) = service(false);
        let p = Proxy::start(&addr).unwrap();
        let rule = p.add(Rule::on("PUT", "/manifest/", Fault::slow_down()).times(2));
        let mut c = connect(&p);
        for _ in 0..2 {
            let (status, body) = ask(&mut c, "PUT", "/b/manifest/1.json", "x").unwrap();
            assert!(status == 503 && body.contains("<Code>SlowDown</Code>"), "{status} {body}");
        }
        assert!(got.lock().unwrap().is_empty(), "a refused request reached the service");
        // Another method and another path are not named; the third PUT is past the window.
        assert_eq!(ask(&mut c, "GET", "/b/manifest/1.json", "").unwrap().0, 200);
        assert_eq!(ask(&mut c, "PUT", "/b/seg/1", "x").unwrap().0, 200);
        assert_eq!(ask(&mut c, "PUT", "/b/manifest/1.json", "x").unwrap().0, 200);
        assert_eq!(p.fired(rule), 2);
        assert_eq!(p.count(|s| s.fault == Some("refuse") && !s.passed_on), 2);
    }

    #[test]
    fn an_answer_is_lost_after_the_service_did_the_request() {
        let (addr, got) = service(false);
        let p = Proxy::start(&addr).unwrap();
        p.add(Rule::on("PUT", "/manifest/", Fault::done_then_internal_error()).times(1));
        let mut c = connect(&p);
        let (status, body) = ask(&mut c, "PUT", "/b/manifest/1.json", "abc").unwrap();
        assert!(status == 500 && body.contains("<Code>InternalError</Code>"), "{status} {body}");
        assert_eq!(*got.lock().unwrap(), ["did PUT /b/manifest/1.json 3"], "the service must have done the request");
        // The connection goes on.
        assert_eq!(ask(&mut c, "PUT", "/b/manifest/1.json", "abc").unwrap().0, 200);
    }

    #[test]
    fn a_connection_is_reset_before_or_after_the_service_did_the_request() {
        let (addr, got) = service(false);
        let p = Proxy::start(&addr).unwrap();
        let cut = p.add(Rule::on("PUT", "/cut/", Fault::Cut));
        let lose = p.add(Rule::on("PUT", "/lose/", Fault::Lose));
        // No answer: the read ends with an error or with no byte, never with a status line.
        let mut c = connect(&p);
        assert!(ask(&mut c, "PUT", "/b/cut/1", "x").is_err());
        assert!(got.lock().unwrap().is_empty(), "a cut request reached the service");
        let mut c = connect(&p);
        assert!(ask(&mut c, "PUT", "/b/lose/1", "x").is_err());
        assert_eq!(*got.lock().unwrap(), ["did PUT /b/lose/1 1"], "the service must have done the request");
        assert_eq!((p.fired(cut), p.fired(lose)), (1, 1));
        assert_eq!((p.done(cut), p.done(lose)), (1, 1));
        let seen = p.seen();
        assert!(!seen[0].passed_on && seen[1].passed_on && seen.iter().all(|s| s.status.is_none()));
    }

    #[test]
    fn a_reset_is_a_reset() {
        // The error a client gets is "connection reset", not a clean end: object_store tries a request again
        // after a clean end (it takes it as "not sent"), and not after a reset of a request that is not idempotent.
        let (addr, _) = service(false);
        let p = Proxy::start(&addr).unwrap();
        p.add(Rule::on("PUT", "/lose/", Fault::Lose));
        let mut s = TcpStream::connect(("127.0.0.1", p.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s.write_all(b"PUT /b/lose/1 HTTP/1.1\r\nhost: t\r\ncontent-length: 1\r\n\r\nx").unwrap();
        let mut buf = [0u8; 16];
        let e = s.read(&mut buf).expect_err("a reset must be an error, not the end of the stream");
        assert_eq!(e.kind(), io::ErrorKind::ConnectionReset, "{e}");
    }

    #[test]
    fn a_delay_and_a_held_answer() {
        let (addr, got) = service(false);
        let p = Proxy::start(&addr).unwrap();
        p.add(Rule::on("GET", "/slow/", Fault::Delay(Duration::from_millis(300))));
        p.add(Rule::on("PUT", "/held/", Fault::Hold(Duration::from_millis(600))));
        let mut c = connect(&p);
        let t = Instant::now();
        assert_eq!(ask(&mut c, "GET", "/b/slow/1", "").unwrap().0, 200);
        assert!(t.elapsed() >= Duration::from_millis(300), "the delay was {:?}", t.elapsed());
        // A held answer: the service has done the request long before the answer comes.
        let mut c = connect(&p);
        let t = Instant::now();
        write!(c.get_mut(), "PUT /b/held/1 HTTP/1.1\r\nhost: t\r\ncontent-length: 1\r\n\r\nx").unwrap();
        let held = p.add(Rule::on("PUT", "/held2/", Fault::Hold(Duration::from_secs(60))));
        assert_eq!(p.done(held), 0);
        while got.lock().unwrap().len() < 2 {
            assert!(t.elapsed() < Duration::from_secs(10), "the held request did not reach the service");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(t.elapsed() < Duration::from_millis(500), "the request was passed on only after {:?}", t.elapsed());
        let head = read_head(&mut c).unwrap().unwrap();
        assert!(head.first.contains("200") && t.elapsed() >= Duration::from_millis(600), "{} after {:?}", head.first, t.elapsed());
    }

    #[test]
    fn a_delay_ends_when_its_rule_is_taken_away() {
        let (addr, _) = service(false);
        let p = Arc::new(Proxy::start(&addr).unwrap());
        let rule = p.add(Rule::on("GET", "/slow/", Fault::Delay(Duration::from_secs(60))));
        let later = p.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            later.remove(rule);
        });
        let mut c = connect(&p);
        let t = Instant::now();
        assert_eq!(ask(&mut c, "GET", "/b/slow/1", "").unwrap().0, 200);
        assert!(t.elapsed() >= Duration::from_millis(300) && t.elapsed() < Duration::from_secs(20), "the delay was {:?}", t.elapsed());
    }

    #[test]
    fn a_rule_can_look_at_the_body_and_skip() {
        let (addr, got) = service(false);
        let p = Proxy::start(&addr).unwrap();
        // Manifests of every write number but 7 are refused; the second and later ones of 7 too.
        p.add(Rule::on("PUT", "/manifest/", Fault::internal_error()).body_lacks("\"wal_seq\":7,"));
        p.add(Rule::on("PUT", "/manifest/", Fault::internal_error()).body_has("\"wal_seq\":7,").skip(1));
        let mut c = connect(&p);
        let put = |c: &mut BufReader<TcpStream>, seq: u64| ask(c, "PUT", "/b/manifest/1.json", &format!("{{\"wal_seq\":{seq},\"x\":1}}")).unwrap().0;
        assert_eq!([put(&mut c, 6), put(&mut c, 7), put(&mut c, 7), put(&mut c, 8)], [500, 200, 500, 500]);
        assert_eq!(got.lock().unwrap().len(), 1);
        p.clear();
        assert_eq!(put(&mut c, 8), 200);
    }
}
