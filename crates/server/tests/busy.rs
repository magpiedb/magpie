//! A write refused because the server is busy (D263: 16 writes run and 64 wait; the next gets `429 BUSY` with
//! `Retry-After: 1`, gRPC `UNAVAILABLE`). The OTLP spec says a client sends a 429 again after its `Retry-After`; a
//! client that gets a broken connection instead does not see that answer.
//!
//! The launch proof (2026-12-06, row L1-ingest-http-1k: 500 spans of 1 KB per request, bodies of about 500 KB) saw
//! it: with 128 clients 2,585 answers `429` and 797 exports with no answer; with 256 clients 9,861 and 2,694. The
//! server answered the 429 before it read the body and closed the connection with the body unread; the client, still
//! sending, got a reset. Each test here starts the real binary, holds all 80 places with exports that send their
//! headers and then nothing, and sends refused exports of about 512 KiB: every one must get its whole body out and
//! then read the answer.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;

/// The places of writes: 16 that run and 64 that wait (`INGEST_SLOTS`, `INGEST_QUEUE` in `src/lib.rs`).
const PLACES: usize = 80;

/// An export of `n` spans of about 1 KB each (one text attribute of 1,000 bytes), as the launch proof's row sends.
fn spans(n: usize) -> ExportTraceServiceRequest {
    let span = |i: usize| {
        let mut trace = [0u8; 16];
        trace[8..].copy_from_slice(&(i as u64 / 8 + 1).to_be_bytes());
        let text = "x".repeat(1_000);
        Span {
            trace_id: trace.to_vec(),
            span_id: (i as u64 + 1).to_be_bytes().to_vec(),
            name: "chat".into(),
            start_time_unix_nano: 1_764_000_000_000_000_000 + i as u64,
            end_time_unix_nano: 1_764_000_000_000_000_000 + i as u64 + 1_000,
            attributes: vec![KeyValue { key: "text".into(), value: Some(AnyValue { value: Some(any_value::Value::StringValue(text)) }), ..Default::default() }],
            ..Default::default()
        }
    };
    ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans: (0..n).map(span).collect(), ..Default::default() }], ..Default::default() }] }
}

/// A server whose places are all held: the binary, the connections that hold the places, its folder. Dropped: the
/// holders close, the server stops (SIGINT, then a kill if it does not end), the folder is deleted.
struct Busy {
    child: std::process::Child,
    http: u16,
    grpc: u16,
    held: Vec<TcpStream>,
    dir: PathBuf,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.held.clear();
        let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        let t = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) && t.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The head of an OTLP/HTTP export with a body of `len` bytes.
fn head(path: &str, content_type: &str, len: usize, extra: &str) -> String {
    format!("POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: {content_type}\r\ncontent-length: {len}\r\n{extra}\r\n")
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

/// `429 BUSY` with `Retry-After: 1`: the answer the test asks for. Else what the answer was.
fn judge(answer: &Result<(String, Vec<u8>), String>) -> Result<(), String> {
    match answer {
        Ok((head, body)) if head.starts_with("http/1.1 429") && head.lines().any(|l| l == "retry-after: 1") && String::from_utf8_lossy(body).contains("BUSY") => Ok(()),
        Ok((head, _)) => Err(format!("answer {:?}", head.lines().next().unwrap_or(""))),
        Err(e) => Err(e.clone()),
    }
}

/// One refused write, as most clients send it: the head and the whole body, then the answer. The outcome: `429` (the
/// whole body was sent, then the 429 BUSY read), or what went wrong (the send failed, and what a read then got).
fn refused(s: &mut TcpStream, head: &str, body: &[u8]) -> String {
    let sent = s.write_all(head.as_bytes()).and_then(|()| s.write_all(body));
    let answer = judge(&read_answer(s));
    match (sent, answer) {
        (Ok(()), Ok(())) => "429".into(),
        (Ok(()), Err(e)) => format!("sent whole, then {e}"),
        (Err(e), Ok(())) => format!("send failed ({:?}), then the 429", e.kind()),
        (Err(e), Err(a)) => format!("send failed ({:?}), then {a}", e.kind()),
    }
}

fn connect(port: u16) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(30))).unwrap();
    s
}

/// Starts the binary with `extra` (bodies may take 10 minutes, so a held place stays held) and holds all its places
/// with exports that send their heads and then no body. Done when a small export gets the 429.
fn busy(name: &str, extra: &[&str]) -> Busy {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
    let dir = std::env::temp_dir().join(format!("magpie-busy-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--no-ui", "--body-timeout", "600s"]).args(extra);
    let started = common::start(cmd);
    let mut b = Busy { child: started.child, http: started.http, grpc: started.grpc, held: Vec::new(), dir };
    for _ in 0..PLACES {
        let mut s = connect(b.http);
        s.write_all(head("/v1/traces", "application/x-protobuf", 1 << 20, "").as_bytes()).unwrap();
        b.held.push(s);
    }
    // A small export: a 429 says every place is held. A 200 took a free place and gave it back; one that waits (no
    // answer in 2 s) waits for a place and holds it: it is kept with the holders.
    let t = Instant::now();
    loop {
        let mut s = connect(b.http);
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let answer = s.write_all(format!("{}{{}}", head("/v1/traces", "application/json", 2, "connection: close\r\n")).as_bytes()).map_err(|e| e.to_string()).and_then(|()| read_answer(&mut s));
        match answer {
            Ok((head, _)) if head.starts_with("http/1.1 429") => break,
            Ok((head, _)) if head.starts_with("http/1.1 200") => {}
            Ok((head, _)) => panic!("a small export got {:?}", head.lines().next()),
            Err(_) => b.held.push(s),
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the places were not all held in 60 s");
        std::thread::sleep(Duration::from_millis(100));
    }
    b
}

/// How many times each outcome came, as text.
fn counts(outcomes: &[String]) -> String {
    let mut c = std::collections::BTreeMap::<&str, usize>::new();
    for o in outcomes {
        *c.entry(o.as_str()).or_default() += 1;
    }
    format!("{c:?}")
}

/// OTLP/HTTP and `POST /v1/scores`, refused with `429 BUSY`: the client sends its whole body and then reads the 429
/// with `Retry-After: 1`, every time. Before (main at cacf9eea), the send failed with a reset and the 429 was lost.
/// The read of a refused body is bounded: a body that says it is longer than `--max-body-bytes` is not read.
#[test]
fn a_busy_server_reads_a_refused_body_so_its_client_gets_the_429() {
    const LIMIT: usize = 16 << 20;
    let b = busy("http", &["--max-body-bytes", &LIMIT.to_string()]);
    let port = b.http;
    let otlp = spans(500).encode_to_vec(); // about 512 KiB, as the launch proof's row
    assert!((450 << 10..1 << 20).contains(&otlp.len()), "{}", otlp.len());
    let big = spans(8_000).encode_to_vec(); // about 8 MiB
    let scores = format!("{{\"scores\": [{}]}}", vec!["{\"traceId\": \"t\", \"name\": \"q\", \"value\": 1}"; 10_000].join(", ")).into_bytes();
    let close = "connection: close\r\n";
    let mut report = Vec::new();

    // 1. One after another, each on a new connection.
    let seq: Vec<String> = (0..100).map(|_| refused(&mut connect(port), &head("/v1/traces", "application/x-protobuf", otlp.len(), close), &otlp)).collect();
    report.push(format!("one after another, 100 x {} bytes: {}", otlp.len(), counts(&seq)));

    // 2. 128 clients at once, 2 exports each, as the launch proof's 128 clients.
    let at_once: Vec<String> = std::thread::scope(|s| {
        let all: Vec<_> = (0..128).map(|_| s.spawn(|| (0..2).map(|_| refused(&mut connect(port), &head("/v1/traces", "application/x-protobuf", otlp.len(), close), &otlp)).collect::<Vec<_>>())).collect();
        all.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    report.push(format!("128 clients at once, 256 x {} bytes: {}", otlp.len(), counts(&at_once)));

    // 3. A client that keeps its connection: 20 exports on one connection.
    let mut s = connect(port);
    let mut kept = Vec::new();
    for _ in 0..20 {
        let o = refused(&mut s, &head("/v1/traces", "application/x-protobuf", otlp.len(), ""), &otlp);
        let stop = o != "429";
        kept.push(o);
        if stop {
            break;
        }
    }
    report.push(format!("one kept connection, up to 20 x {} bytes: {}", otlp.len(), counts(&kept)));

    // 4. Larger bodies, and scores (a write that shares the places).
    let large: Vec<String> = (0..10).map(|_| refused(&mut connect(port), &head("/v1/traces", "application/x-protobuf", big.len(), close), &big)).collect();
    report.push(format!("10 x {} bytes: {}", big.len(), counts(&large)));
    let sc: Vec<String> = (0..20).map(|_| refused(&mut connect(port), &head("/v1/scores", "application/json", scores.len(), close), &scores)).collect();
    report.push(format!("scores, 20 x {} bytes: {}", scores.len(), counts(&sc)));

    // 5. `Expect: 100-continue`: the 429 at once, with no body sent, and no `100 Continue`.
    let mut s = connect(port);
    s.write_all(head("/v1/traces", "application/x-protobuf", otlp.len(), "expect: 100-continue\r\nconnection: close\r\n").as_bytes()).unwrap();
    let expect = read_answer(&mut s);
    report.push(format!("expect: {:?}", judge(&expect)));

    // 6. A body with no length (chunks of 64 KiB, 1 MiB in all): read to its end too.
    let mut chunked = Vec::new();
    for piece in otlp.chunks(64 << 10).chain(otlp.chunks(64 << 10)) {
        chunked.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        chunked.extend_from_slice(piece);
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let chunked_head = format!("POST /v1/traces HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/x-protobuf\r\ntransfer-encoding: chunked\r\n{close}\r\n");
    let no_length: Vec<String> = (0..10).map(|_| refused(&mut connect(port), &chunked_head, &chunked)).collect();
    report.push(format!("no length, 10 x {} bytes in chunks: {}", 2 * otlp.len(), counts(&no_length)));

    // 7. The bound: a body that says it is longer than the limit is not read. The server closes at once, and the
    // client's send fails (a reset, not a time-out of the client).
    let over = vec![0u8; 2 * LIMIT];
    let not_read: Vec<String> = (0..3).map(|_| refused(&mut connect(port), &head("/v1/traces", "application/x-protobuf", over.len(), close), &over)).collect();
    report.push(format!("over the limit, 3 x {} bytes: {}", over.len(), counts(&not_read)));

    eprintln!("{report:#?}");
    let all_429 = |o: &[String]| o.iter().all(|o| o == "429");
    assert!(all_429(&seq) && all_429(&at_once) && all_429(&large) && all_429(&sc) && all_429(&no_length), "{report:#?}");
    // Any failed send but a time-out: macOS can also give EPROTOTYPE on a socket that is closing (no io::ErrorKind of
    // its own), and a time-out would mean the server kept the connection open and did not close it.
    let closed = |o: &String| o.starts_with("send failed (") && !o.contains("TimedOut") && !o.contains("WouldBlock");
    assert!(not_read.iter().all(closed), "{report:#?}");
    assert_eq!(kept.len(), 20, "{report:#?}");
    assert!(all_429(&kept), "{report:#?}");
    assert!(judge(&expect).is_ok(), "{report:#?}");

    // The holders go: their places are free again, and a small export is taken.
    let mut b = b;
    b.held.clear();
    let t = Instant::now();
    loop {
        let mut s = connect(port);
        s.write_all(format!("{}{{}}", head("/v1/traces", "application/json", 2, close)).as_bytes()).unwrap();
        match read_answer(&mut s) {
            Ok((h, _)) if h.starts_with("http/1.1 200") => break,
            other => assert!(t.elapsed() < Duration::from_secs(30), "no place came free: {other:?}"),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// gRPC: an export refused with `UNAVAILABLE BUSY` before its message is read. HTTP/2 ends one stream, not the
/// connection: the client gets the status, also with a message larger than the stream's window, also many at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_server_answers_a_grpc_export_with_unavailable() {
    let b = tokio::task::spawn_blocking(|| busy("grpc", &[])).await.unwrap();
    let url = format!("http://127.0.0.1:{}", b.grpc);
    let small = spans(500);
    let big = spans(8_000);
    let outcome = |r: Result<tonic::Response<_>, tonic::Status>| match r {
        Err(s) if s.code() == tonic::Code::Unavailable && s.message().contains("BUSY") => "UNAVAILABLE BUSY".to_string(),
        Err(s) => format!("{:?} {}", s.code(), s.message().chars().take(80).collect::<String>()),
        Ok(_) => "OK".into(),
    };
    let mut report = Vec::new();

    // 1. One connection, one export after another.
    let mut client = TraceServiceClient::connect(url.clone()).await.unwrap();
    let mut seq = Vec::new();
    for _ in 0..50 {
        seq.push(outcome(client.export(small.clone()).await));
    }
    report.push(format!("one connection, 50 x {} bytes: {}", small.encoded_len(), counts(&seq)));

    // 2. Larger than the stream's window, one connection.
    let mut large = Vec::new();
    for _ in 0..10 {
        large.push(outcome(client.export(big.clone()).await));
    }
    report.push(format!("one connection, 10 x {} bytes: {}", big.encoded_len(), counts(&large)));

    // 3. 128 clients at once, each on its own connection, 2 exports each.
    let tasks: Vec<_> = (0..128)
        .map(|_| {
            let (url, req) = (url.clone(), small.clone());
            tokio::spawn(async move {
                let mut c = TraceServiceClient::connect(url).await.unwrap();
                let mut out = Vec::new();
                for _ in 0..2 {
                    out.push(c.export(req.clone()).await);
                }
                out
            })
        })
        .collect();
    let mut at_once = Vec::new();
    for t in tasks {
        at_once.extend(t.await.unwrap().into_iter().map(outcome));
    }
    report.push(format!("128 clients at once, 256 x {} bytes: {}", small.encoded_len(), counts(&at_once)));

    eprintln!("{report:#?}");
    let all = |o: &[String]| o.iter().all(|o| o == "UNAVAILABLE BUSY");
    assert!(all(&seq) && all(&large) && all(&at_once), "{report:#?}");
    tokio::task::spawn_blocking(move || drop(b)).await.unwrap();
}

/// Metrics and logs take a place of the writes as `/v1/traces` does (they are read and counted, never stored;
/// `tests/metrics_logs.rs`): on a busy server they get `429 BUSY` with `Retry-After: 1` over HTTP, and `UNAVAILABLE
/// BUSY` over gRPC. Before: 404 / UNIMPLEMENTED, busy or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metrics_and_logs_get_busy_as_traces_do() {
    use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
    use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
    use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_client::MetricsServiceClient;
    use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
    let b = tokio::task::spawn_blocking(|| busy("signals", &[])).await.unwrap();
    let http = b.http;
    let outcomes = tokio::task::spawn_blocking(move || {
        ["/v1/metrics", "/v1/logs"].map(|path| {
            let mut s = connect(http);
            refused(&mut s, &head(path, "application/x-protobuf", 0, "connection: close\r\n"), b"")
        })
    })
    .await
    .unwrap();
    assert_eq!(outcomes, ["429", "429"]);
    let url = format!("http://127.0.0.1:{}", b.grpc);
    let busy = |s: tonic::Status| s.code() == tonic::Code::Unavailable && s.message().contains("BUSY");
    let m = MetricsServiceClient::connect(url.clone()).await.unwrap().export(ExportMetricsServiceRequest::default()).await;
    assert!(m.as_ref().is_err_and(|s| busy(s.clone())), "{m:?}");
    let l = LogsServiceClient::connect(url).await.unwrap().export(ExportLogsServiceRequest::default()).await;
    assert!(l.as_ref().is_err_and(|s| busy(s.clone())), "{l:?}");
    tokio::task::spawn_blocking(move || drop(b)).await.unwrap();
}
