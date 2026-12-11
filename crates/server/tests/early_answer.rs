//! An answer sent before the body was read (ANU-113). Most clients send the whole body and only then read the answer
//! (such as Python's `urllib`). The server refuses some requests from
//! their head (a wrong or expired key, a key with no write right, a cross-site page, another tenant, a content type,
//! a body over the limit, an unknown path, a method) and does not read their body. Before: hyper read no more of the
//! body, closed the connection after the answer, and the system answered the bytes that still came with a reset, so
//! a client still sending got `Connection reset by peer` or `Broken pipe` and never the answer (seen 10 of 10 at
//! 1 MB, 4 MB and 20 MB). Now the connection reads and drops the rest of such a body (`serve::http`), within the
//! body limit and `--body-timeout` from the head, and the client gets its answer.
//!
//! The tests start the real binary (`common::start`) and speak HTTP/1.1 over a raw `TcpStream`: the head and the
//! WHOLE body first, then the answer, as those clients do.
mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

const MB: usize = 1_000_000;
const SIZES: [usize; 3] = [MB, 4 * MB, 20 * MB];
const TRIES: usize = 10;
/// The body limit of the server that answers 413.
const SMALL_LIMIT: usize = 512 << 10;

/// The binary, killed (SIGINT) when dropped; its folder is removed with it.
struct Bin {
    child: std::process::Child,
    http: u16,
    grpc: u16,
    _dir: tempfile::TempDir,
}

impl Drop for Bin {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        }
        let t = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && t.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The keys of a server: one that may write, one that may only read, one that expired.
struct Keys {
    write: String,
    read: String,
    expired: String,
}

/// The binary with `--auth keys` on one store, and `extra` flags.
fn start(extra: &[&str]) -> (Bin, Keys) {
    start_with(true, extra)
}

/// The binary on one store, with `--auth keys` if `keys`, and `extra` flags. With no keys on a loopback address the
/// host check is on (D266).
fn start_with(with_keys: bool, extra: &[&str]) -> (Bin, Keys) {
    let dir = tempfile::tempdir().unwrap();
    let (write, w) = magpie_server::auth::new_key("default", "write").unwrap();
    let (read, r) = magpie_server::auth::new_key("default", "read").unwrap();
    let (expired, e) = magpie_server::auth::new_key_until("default", "write", Some("2020-01-01")).unwrap();
    let keys = dir.path().join("keys.jsonl");
    std::fs::write(&keys, format!("{w}\n{r}\n{e}\n")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none", "--no-ui"]);
    if with_keys {
        cmd.args(["--auth", "keys", "--keys-file", keys.to_str().unwrap()]);
    }
    cmd.args(extra);
    let s = common::start(cmd);
    (Bin { child: s.child, http: s.http, grpc: s.grpc, _dir: dir }, Keys { write, read, expired })
}

fn connect(port: u16) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(30))).unwrap();
    s
}

/// The head of a request with a body of `len` bytes and the `extra` header lines (`host: 127.0.0.1` unless they name
/// a host).
fn head(method: &str, path: &str, len: usize, extra: &[String]) -> String {
    let mut h = format!("{method} {path} HTTP/1.1\r\ncontent-length: {len}\r\n");
    if !extra.iter().any(|e| e.to_ascii_lowercase().starts_with("host:")) {
        h += "host: 127.0.0.1\r\n";
    }
    for e in extra {
        h += e;
        h += "\r\n";
    }
    h + "\r\n"
}

/// The answer on `s`: its head (lower case) and its body (by its `content-length`). Err: what went wrong.
fn read_answer(s: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::new();
    let mut piece = [0u8; 8192];
    let end = loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        match s.read(&mut piece) {
            Ok(0) => return Err(format!("no answer (closed after {} bytes)", buf.len())),
            Ok(n) => buf.extend_from_slice(&piece[..n]),
            Err(e) => return Err(format!("no answer ({:?} after {} bytes)", e.kind(), buf.len())),
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
    let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len {
        match s.read(&mut piece) {
            Ok(0) => return Err("the answer broke off".into()),
            Ok(n) => body.extend_from_slice(&piece[..n]),
            Err(e) => return Err(format!("the answer broke off ({:?})", e.kind())),
        }
    }
    Ok((head, body))
}

/// The status code of an answer head.
fn status(head: &str) -> u16 {
    head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// One request as those clients send it: the head and the whole body, then the answer. The outcome: the status code
/// (the whole body was sent, then the answer read), or what went wrong.
fn send_whole_then_read(port: u16, head: &str, body: &[u8]) -> String {
    let mut s = connect(port);
    let sent = s.write_all(head.as_bytes()).and_then(|()| s.write_all(body));
    match (sent, read_answer(&mut s)) {
        (Ok(()), Ok((h, _))) => status(&h).to_string(),
        (Ok(()), Err(e)) => format!("sent whole, then {e}"),
        (Err(e), Ok((h, _))) => format!("send failed ({:?}), then {}", e.kind(), status(&h)),
        (Err(e), Err(a)) => format!("send failed ({:?}), then {a}", e.kind()),
    }
}

/// How many times each outcome came, as text.
fn counts(outcomes: &[String]) -> String {
    let mut c = std::collections::BTreeMap::<&str, usize>::new();
    for o in outcomes {
        *c.entry(o.as_str()).or_default() += 1;
    }
    c.iter().map(|(k, n)| format!("{k}: {n}")).collect::<Vec<_>>().join(", ")
}

/// Every answer a client can get from the head of a write, before its body is read: each size, 10 times, on a new
/// connection each. Before the fix (b9b2ef21) every one of 1 MB, 4 MB and 20 MB failed but the 413 (`Drain`, D341).
#[test]
fn a_client_that_sends_its_whole_body_first_gets_the_early_answer() {
    let (bin, keys) = start(&[]);
    let (small, small_keys) = start(&["--max-body-bytes", &SMALL_LIMIT.to_string()]);
    let (open, _) = start_with(false, &[]);
    let bearer = |k: &str| format!("authorization: Bearer {k}");
    let proto = "content-type: application/x-protobuf".to_string();
    // (what, port, method, path, header lines, the early code)
    let cases: Vec<(&str, u16, &str, &str, Vec<String>, u16)> = vec![
        ("401 wrong key", bin.http, "POST", "/v1/traces", vec![proto.clone(), bearer("not-a-key")], 401),
        ("401 expired key", bin.http, "POST", "/v1/traces", vec![proto.clone(), bearer(&keys.expired)], 401),
        ("401 no key", bin.http, "POST", "/v1/scores", vec!["content-type: application/json".into()], 401),
        ("403 read-only key", bin.http, "POST", "/v1/traces", vec![proto.clone(), bearer(&keys.read)], 403),
        ("403 cross-site", bin.http, "POST", "/v1/traces", vec![proto.clone(), bearer(&keys.write), "sec-fetch-site: cross-site".into()], 403),
        ("403 other tenant", bin.http, "POST", "/v1/traces", vec![proto.clone(), bearer(&keys.write), "x-magpie-tenant: other".into()], 403),
        ("403 host name (no keys)", open.http, "POST", "/v1/traces", vec![proto.clone(), "host: rebind.example".into()], 403),
        ("415 content type", bin.http, "POST", "/v1/traces", vec!["content-type: text/plain".into(), bearer(&keys.write)], 415),
        ("413 over --max-body-bytes", small.http, "POST", "/v1/traces", vec![proto.clone(), bearer(&small_keys.write)], 413),
        ("404 unknown path", bin.http, "POST", "/v1/nothing", vec![proto.clone(), bearer(&keys.write)], 404),
        ("405 method", bin.http, "POST", "/v1/storage", vec![proto.clone(), bearer(&keys.write)], 405),
    ];
    let mut table = vec![format!("| answer | {} |", SIZES.map(|n| format!("{} MB", n / MB)).join(" | ")), format!("|---|{}", "---|".repeat(SIZES.len()))];
    let mut failed = Vec::new();
    for (what, port, method, path, lines, want) in &cases {
        let mut row = format!("| {what} |");
        for size in SIZES {
            let body = vec![b'x'; size];
            let outcomes: Vec<String> = (0..TRIES).map(|_| send_whole_then_read(*port, &head(method, path, size, lines), &body)).collect();
            let good = outcomes.iter().filter(|o| **o == want.to_string()).count();
            row += &format!(" {good} of {TRIES} |");
            if good != TRIES {
                failed.push(format!("{what}, {} MB: {}", size / MB, counts(&outcomes)));
            }
        }
        table.push(row);
    }
    eprintln!("{}", table.join("\n"));
    assert!(failed.is_empty(), "the early answer was lost:\n{}\n{}", failed.join("\n"), table.join("\n"));
}

/// After an early answer whose body was read and dropped, the same connection takes the next request (keep-alive).
#[test]
fn the_connection_serves_the_next_request_after_an_early_answer() {
    let (bin, _keys) = start(&[]);
    let mut s = connect(bin.http);
    let body = vec![b'x'; 4 * MB];
    s.write_all(head("POST", "/v1/traces", body.len(), &["content-type: application/x-protobuf".into(), "authorization: Bearer not-a-key".into()]).as_bytes()).unwrap();
    s.write_all(&body).unwrap();
    let (h, _) = read_answer(&mut s).unwrap();
    assert_eq!(status(&h), 401, "{h}");
    s.write_all(head("GET", "/healthz", 0, &[]).as_bytes()).unwrap();
    let (h, b) = read_answer(&mut s).unwrap();
    assert_eq!(status(&h), 200, "{h} {}", String::from_utf8_lossy(&b));
}

/// The bounds of the read of a refused body: what the server reads for a client with no key is no more than what a
/// body may be (the body limit, `--body-timeout` from the head).
#[test]
fn the_read_of_a_refused_body_is_bounded() {
    let (bin, _keys) = start(&["--max-body-bytes", &SMALL_LIMIT.to_string(), "--body-timeout", "2s"]);
    let wrong = || vec!["content-type: application/x-protobuf".to_string(), "authorization: Bearer not-a-key".to_string()];

    // 1. A body that says it is longer than the limit is not read: the answer, then the connection closes at once.
    let mut s = connect(bin.http);
    s.write_all(head("POST", "/v1/traces", SMALL_LIMIT + 1, &wrong()).as_bytes()).unwrap();
    let t = Instant::now();
    let (h, _) = read_answer(&mut s).unwrap();
    assert_eq!(status(&h), 401, "{h}");
    assert!(matches!(s.read(&mut [0u8; 64]), Ok(0) | Err(_)), "the connection was not closed");
    assert!(t.elapsed() < Duration::from_secs(1), "closed after {:?}", t.elapsed());

    // 2. A body that stops coming: the connection closes at `--body-timeout` from the head, not later.
    let mut s = connect(bin.http);
    s.write_all(head("POST", "/v1/traces", SMALL_LIMIT, &wrong()).as_bytes()).unwrap();
    let t = Instant::now();
    s.write_all(&[b'x'; 1000]).unwrap();
    let (h, _) = read_answer(&mut s).unwrap();
    assert_eq!(status(&h), 401, "{h}");
    assert!(matches!(s.read(&mut [0u8; 64]), Ok(0) | Err(_)), "the connection was not closed");
    assert!(t.elapsed() < Duration::from_secs(4), "closed after {:?}", t.elapsed());

    // 3. A chunked body that never ends: the server reads about the limit of it, then closes (the client's send
    // fails), long before 64 MiB.
    let mut s = connect(bin.http);
    let mut lines = wrong();
    lines.push("transfer-encoding: chunked".into());
    let h = head("POST", "/v1/traces", 0, &lines).replace("content-length: 0\r\n", "");
    s.write_all(h.as_bytes()).unwrap();
    let chunk = format!("10000\r\n{}\r\n", "x".repeat(0x10000));
    let mut sent = 0usize;
    let t = Instant::now();
    while sent < 64 << 20 && s.write_all(chunk.as_bytes()).is_ok() {
        sent += chunk.len();
    }
    assert!(sent < 32 << 20, "the server read {sent} bytes of a refused body ({:?})", t.elapsed());
}

/// gRPC (HTTP/2) never had the fault: an answer before the body ends the one stream (RST_STREAM NO_ERROR, RFC 9113
/// section 8.1) and the client reads the answer. Checked here with the same sizes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grpc_gets_the_early_answer_with_a_large_message() {
    let (bin, _keys) = start(&[]);
    let mut table = Vec::new();
    for size in SIZES {
        let mut outcomes = Vec::new();
        for _ in 0..TRIES {
            let channel = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{}", bin.grpc)).unwrap().connect().await.unwrap();
            let mut grpc = tonic::client::Grpc::new(channel).max_encoding_message_size(usize::MAX);
            grpc.ready().await.unwrap();
            let mut req = tonic::Request::new(vec![b'x'; size]);
            req.metadata_mut().insert("authorization", "Bearer not-a-key".parse().unwrap());
            let path = axum::http::uri::PathAndQuery::from_static("/opentelemetry.proto.collector.trace.v1.TraceService/Export");
            let r: Result<tonic::Response<Vec<u8>>, tonic::Status> = grpc.unary(req, path, Raw).await;
            outcomes.push(match r {
                Ok(_) => "OK".to_string(),
                Err(s) => format!("{:?}", s.code()),
            });
        }
        table.push(format!("{} MB: {}", size / MB, counts(&outcomes)));
        assert!(outcomes.iter().all(|o| o == "Unauthenticated"), "{table:?}");
    }
    eprintln!("{}", table.join("\n"));
}

/// The body as it is, both ways.
struct Raw;

impl tonic::codec::Codec for Raw {
    type Encode = Vec<u8>;
    type Decode = Vec<u8>;
    type Encoder = Raw;
    type Decoder = Raw;
    fn encoder(&mut self) -> Raw {
        Raw
    }
    fn decoder(&mut self) -> Raw {
        Raw
    }
}

impl tonic::codec::Encoder for Raw {
    type Item = Vec<u8>;
    type Error = tonic::Status;
    fn encode(&mut self, item: Vec<u8>, buf: &mut tonic::codec::EncodeBuf<'_>) -> Result<(), tonic::Status> {
        prost::bytes::BufMut::put_slice(buf, &item);
        Ok(())
    }
}

impl tonic::codec::Decoder for Raw {
    type Item = Vec<u8>;
    type Error = tonic::Status;
    fn decode(&mut self, buf: &mut tonic::codec::DecodeBuf<'_>) -> Result<Option<Vec<u8>>, tonic::Status> {
        use prost::bytes::Buf;
        let v = buf.chunk().to_vec();
        buf.advance(v.len());
        Ok(Some(v))
    }
}

/// A stop does not wait for a refused body that a client stopped sending. The client sends the head of a long body and
/// a part of it, gets its early answer, and sends nothing more: the read of the rest waits for `--body-timeout`
/// (60 s). A stop (SIGINT) must not wait that long: an orchestrator kills a server that is slow to stop (Kubernetes
/// after 30 s), and the store is closed only after the HTTP connections end. The read ends at the stop and the
/// connection closes (its answer was sent).
#[test]
fn a_stop_does_not_wait_for_a_refused_body_that_stalled() {
    let (mut bin, _keys) = start_with(false, &[]);
    let mut s = connect(bin.http);
    s.write_all(head("POST", "/v1/nothing", MB, &[]).as_bytes()).unwrap();
    s.write_all(&vec![b'x'; 1000]).unwrap();
    let (h, _) = read_answer(&mut s).expect("the early answer");
    assert_eq!(status(&h), 404, "{h}");
    // The read of the rest of the body is waiting now; the client keeps its connection open and sends nothing.
    std::thread::sleep(Duration::from_millis(300));
    Command::new("kill").args(["-INT", &bin.child.id().to_string()]).status().unwrap();
    let t = Instant::now();
    while matches!(bin.child.try_wait(), Ok(None)) && t.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let took = t.elapsed();
    let exited = bin.child.try_wait().unwrap();
    assert!(exited.is_some(), "the server did not stop within {took:?} of SIGINT: it waits for the stalled body");
    assert!(took < Duration::from_secs(10), "the stop took {took:?}");
    drop(s);
}
