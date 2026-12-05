//! A full batch of an OpenTelemetry SDK, with the defaults on both sides (ANU-87). An SDK's batch processor sends up
//! to 512 spans in one export (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`), and a span of a model call with its prompt and its
//! answer is about 50 KB: one full export is about 26 MB. The OTLP spec says a client does not send a 413 (gRPC
//! `RESOURCE_EXHAUSTED`) again, so a batch over the body limit is lost. The test starts the real binary with its
//! default flags (`--dir` only) and sends one such batch over OTLP/HTTP protobuf, OTLP/HTTP JSON and OTLP/gRPC; every
//! span must be stored and read back whole.
//!
//! The memory of 16 such exports at once (and of the worst shapes at the new limits) is measured by the ignored test
//! `memory_of_16_exports_at_once` (macOS: the peak footprint of `/usr/bin/time -l`), run by hand.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;

/// The default batch of the SDKs (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`, the SDK configuration spec).
const SPANS: usize = 512;
const SPANS_PER_TRACE: usize = 8;
/// The text of one span: its input (the prompt with the history of the chat) and its output.
const INPUT_BYTES: usize = 40_000;
const OUTPUT_BYTES: usize = 10_000;

/// Made-up words (no text of a real data set), with a line break and a quote now and then, as model text has.
fn text(seed: u64, len: usize) -> String {
    const WORDS: [&str; 16] = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet", "kilo", "lima", "mike", "november", "oscar", "papa"];
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut s = String::with_capacity(len + 16);
    let mut n = 0u32;
    while s.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(WORDS[(x % 16) as usize]);
        n += 1;
        s.push(match n % 40 {
            0 => '\n',
            17 => '"',
            _ => ' ',
        });
    }
    // The mapping trims the white space at the end of a message (`genai::to_text`): the text ends with a dot.
    s.truncate(len - 1);
    s.push('.');
    s
}

fn kv(k: &str, v: any_value::Value) -> KeyValue {
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(v) }), ..Default::default() }
}

fn messages(role: &str, content: &str) -> String {
    serde_json::json!([{"role": role, "parts": [{"type": "text", "content": content}]}]).to_string()
}

/// The ids and texts of span `i` of the batch of `tag` (each encoding sends its own traces).
fn ids(tag: u8, i: usize) -> ([u8; 16], [u8; 8]) {
    let t = (i / SPANS_PER_TRACE) as u32;
    let mut trace = [0u8; 16];
    trace[0] = tag;
    trace[12..].copy_from_slice(&(t + 1).to_be_bytes());
    let mut span = [0u8; 8];
    span[0] = tag;
    span[4..].copy_from_slice(&(i as u32 + 1).to_be_bytes());
    (trace, span)
}

fn texts(tag: u8, i: usize) -> (String, String) {
    let seed = (u64::from(tag) << 32) | i as u64;
    (text(seed, INPUT_BYTES), text(seed ^ 0xFFFF_FFFF, OUTPUT_BYTES))
}

/// One export as an SDK makes it: one resource, one scope, `SPANS` chat spans with the GenAI conventions' messages.
fn batch(tag: u8) -> ExportTraceServiceRequest {
    let spans = (0..SPANS)
        .map(|i| {
            let (trace, span) = ids(tag, i);
            let (input, output) = texts(tag, i);
            let start = 1_764_000_000_000_000_000u64 + i as u64 * 1_000_000;
            Span {
                trace_id: trace.to_vec(),
                span_id: span.to_vec(),
                name: "chat model-x".into(),
                kind: 3, // CLIENT
                start_time_unix_nano: start,
                end_time_unix_nano: start + 900_000_000,
                attributes: vec![
                    kv("gen_ai.operation.name", any_value::Value::StringValue("chat".into())),
                    kv("gen_ai.request.model", any_value::Value::StringValue("model-x".into())),
                    kv("gen_ai.usage.input_tokens", any_value::Value::IntValue(10_000)),
                    kv("gen_ai.usage.output_tokens", any_value::Value::IntValue(2_500)),
                    kv("gen_ai.input.messages", any_value::Value::StringValue(messages("user", &input))),
                    kv("gen_ai.output.messages", any_value::Value::StringValue(messages("assistant", &output))),
                ],
                ..Default::default()
            }
        })
        .collect();
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource { attributes: vec![kv("service.name", any_value::Value::StringValue("sdk-batch-test".into()))], ..Default::default() }),
            scope_spans: vec![ScopeSpans { scope: Some(InstrumentationScope { name: "sdk-batch-test".into(), ..Default::default() }), spans, ..Default::default() }],
            ..Default::default()
        }],
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One HTTP/1.1 request on a new connection, the body written whole before the answer is read (as most SDK clients
/// do). Ok: the status and the body of the answer. Err: no answer came (the server closed the connection).
fn http(port: u16, method: &str, path: &str, content_type: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("connect: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
    let wrote = s.write_all(head.as_bytes()).and_then(|()| s.write_all(body));
    let mut out = Vec::new();
    let read = s.read_to_end(&mut out);
    let Some(end) = out.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(format!("no answer: write {wrote:?}, read {read:?}, {} bytes", out.len()));
    };
    let status = String::from_utf8_lossy(&out[..end]).split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, out[end + 4..].to_vec()))
}

/// The answer to an export, in a few words: `200`, or the status and the start of its text.
fn outcome(r: Result<(u16, Vec<u8>), String>) -> String {
    match r {
        Ok((200, _)) => "200".into(),
        Ok((code, body)) => format!("{code} {}", String::from_utf8_lossy(&body).chars().filter(|c| !c.is_control()).take(160).collect::<String>()),
        Err(e) => e,
    }
}

fn grpc_export(port: u16, req: ExportTraceServiceRequest) -> String {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        let mut client = match TraceServiceClient::connect(format!("http://127.0.0.1:{port}")).await {
            Ok(c) => c,
            Err(e) => return format!("connect: {e}"),
        };
        match client.export(req).await {
            Ok(r) if r.get_ref().partial_success.is_none() => "200".into(),
            Ok(r) => format!("partial success: {:?}", r.get_ref().partial_success),
            Err(s) => format!("{:?} {}", s.code(), s.message()),
        }
    })
}

/// Waits until the store counts `n` spans (the next commit), for at most 60 s. The count it saw last.
fn wait_for_count(port: u16, n: u64) -> u64 {
    let t = Instant::now();
    loop {
        let count = http(port, "POST", "/v1/count", "application/json", b"{}")
            .ok()
            .and_then(|(_, b)| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);
        if count >= n || t.elapsed() > Duration::from_secs(60) {
            return count;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The spans of the batch of `tag` that do not come back whole (`GET /v1/traces/{id}/spans/{span}`): their numbers.
fn not_read_back(port: u16, tag: u8) -> Vec<usize> {
    (0..SPANS)
        .filter(|&i| {
            let (trace, span) = ids(tag, i);
            let (input, output) = texts(tag, i);
            let got = http(port, "GET", &format!("/v1/traces/{}/spans/{}", hex(&trace), hex(&span)), "application/json", b"");
            let Ok((200, body)) = got else { return true };
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            v["input"].as_str() != Some(&format!("user: {input}")) || v["output"].as_str() != Some(&format!("assistant: {output}"))
        })
        .collect()
}

/// ANU-87: before, every full batch was refused on default flags: OTLP/HTTP `413` (or a connection closed with no
/// answer, the body still being sent), OTLP/gRPC `RESOURCE_EXHAUSTED TOO_LARGE`; 0 spans stored.
#[test]
fn a_full_sdk_batch_of_50_kb_spans_is_taken_with_the_default_flags() {
    let dir = std::env::temp_dir().join(format!("magpie-sdk-batch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.join("store").to_str().unwrap()]); // nothing else: the defaults
    let started = common::start(cmd);

    let proto = batch(1).encode_to_vec();
    let json = serde_json::to_vec(&batch(2)).unwrap();
    let grpc = batch(3);
    let sizes = format!("protobuf {} bytes, JSON {} bytes, gRPC message {} bytes", proto.len(), json.len(), grpc.encoded_len());
    eprintln!("one batch of {SPANS} spans: {sizes}");
    // About 26 MB: more than the old default body limit of 16 MiB, in every encoding.
    assert!([proto.len(), json.len(), grpc.encoded_len()].iter().all(|n| *n > 16 << 20), "{sizes}");

    let answers = [
        ("OTLP/HTTP protobuf", outcome(http(started.http, "POST", "/v1/traces", "application/x-protobuf", &proto))),
        ("OTLP/HTTP JSON", outcome(http(started.http, "POST", "/v1/traces", "application/json", &json))),
        ("OTLP/gRPC", grpc_export(started.grpc, grpc)),
    ];
    let stored = wait_for_count(started.http, 3 * SPANS as u64);
    let missing: Vec<(u8, usize)> = (1..=3u8).map(|tag| (tag, not_read_back(started.http, tag).len())).collect();

    assert!(Command::new("kill").args(["-INT", &started.child.id().to_string()]).status().unwrap().success());
    let mut child = started.child;
    let status = child.wait().unwrap();
    let report = format!("answers {answers:?}; spans stored {stored} of {}; not read back whole (tag, spans) {missing:?}; {sizes}", 3 * SPANS);
    eprintln!("{report}");
    assert!(status.success(), "the server's exit: {status:?}; {report}");
    assert!(answers.iter().all(|(_, a)| a == "200"), "{report}");
    assert_eq!(stored, 3 * SPANS as u64, "{report}");
    assert!(missing.iter().all(|(_, n)| *n == 0), "{report}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Sends `head`, then `body` in pieces of 1 MiB (`chunked`: as chunks of HTTP/1.1), then reads the answer. Whether the
/// whole body could be sent, and the answer (empty: none).
fn send_whole_then_read(port: u16, head: &str, body_len: usize, chunked: bool) -> (std::io::Result<()>, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(60))).unwrap();
    let piece = vec![0u8; 1 << 20];
    let wrote = (|| {
        s.write_all(head.as_bytes())?;
        let mut left = body_len;
        while left > 0 {
            let n = left.min(piece.len());
            if chunked {
                s.write_all(format!("{n:x}\r\n").as_bytes())?;
            }
            s.write_all(&piece[..n])?;
            if chunked {
                s.write_all(b"\r\n")?;
            }
            left -= n;
        }
        if chunked {
            s.write_all(b"0\r\n\r\n")?;
        }
        Ok(())
    })();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    (wrote, String::from_utf8_lossy(&out).into_owned())
}

/// A body over the limit: the server reads the rest and drops it, so a client that sends its whole body before it
/// reads gets the 413 (ANU-87). Before, the server read no more of it and closed the connection after its answer: the
/// client's send failed (a reset) and, depending on the client and the system, the 413 was lost (the launch proof: 3
/// "no answer" of 13 with reqwest). The rest is bounded: a body over the limit by more than 64 MiB is not read (the
/// send fails), and a client that asks `Expect: 100-continue` gets the 413 at once, before it sends its body.
#[test]
fn a_body_over_the_limit_gets_its_413_after_it_is_sent_whole() {
    let dir = std::env::temp_dir().join(format!("magpie-sdk-batch-drain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--no-ui", "--max-body-bytes", "1048576"]);
    let started = common::start(cmd);
    let port = started.http;
    let head = |len: Option<usize>, extra: &str| {
        let length = len.map_or("transfer-encoding: chunked\r\n".to_owned(), |n| format!("content-length: {n}\r\n"));
        format!("POST /v1/traces HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/x-protobuf\r\n{length}{extra}connection: close\r\n\r\n")
    };
    let is_413 = |out: &str| out.starts_with("HTTP/1.1 413") && out.contains("larger than 1048576");
    let mut report = Vec::new();
    // 32 MiB with its length, and 32 MiB in chunks (no length): sent whole, then the 413.
    for (what, len, chunked) in [("length", Some(32 << 20), false), ("chunked", None, true)] {
        let (wrote, out) = send_whole_then_read(port, &head(len, ""), 32 << 20, chunked);
        report.push(format!("{what}: sent {wrote:?}, answer {:?}", out.lines().next().unwrap_or("")));
        assert!(wrote.is_ok() && is_413(&out), "{report:?}");
    }
    // Over the limit by more than 64 MiB: not read (the send fails), and the server goes on.
    let (wrote, out) = send_whole_then_read(port, &head(Some(100 << 20), ""), 100 << 20, false);
    report.push(format!("100 MiB: sent {wrote:?}, answer {:?}", out.lines().next().unwrap_or("")));
    assert!(wrote.is_err(), "the server read a body over its limit by 99 MiB: {report:?}");
    // Expect: 100-continue: the 413 with no body sent.
    let (_, out) = send_whole_then_read(port, &head(Some(32 << 20), "expect: 100-continue\r\n"), 0, false);
    report.push(format!("expect: answer {:?}", out.lines().next().unwrap_or("")));
    assert!(is_413(&out) && !out.contains("100 Continue"), "{report:?}");
    // The server still takes a body within its limit.
    let (code, _) = http(port, "POST", "/v1/traces", "application/json", br#"{"resourceSpans":[]}"#).unwrap();
    assert_eq!(code, 200, "{report:?}");
    eprintln!("{report:?}");
    assert!(Command::new("kill").args(["-INT", &started.child.id().to_string()]).status().unwrap().success());
    let mut child = started.child;
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---- memory (run by hand; macOS) ----

/// `n` spans of the GenAI conventions (50 KB of text each), as `batch` makes them, for a body at the limit.
fn spans_of(tag: u8, n: usize) -> ExportTraceServiceRequest {
    let mut req = batch(tag);
    let one = req.resource_spans[0].scope_spans[0].spans.clone();
    let spans = &mut req.resource_spans[0].scope_spans[0].spans;
    spans.clear();
    for i in 0..n {
        let mut s = one[i % SPANS].clone();
        s.span_id[1] = (i / SPANS) as u8 + 1;
        s.trace_id[1] = (i / SPANS) as u8 + 1;
        spans.push(s);
    }
    req
}

/// A small request that maps to just under `cap` bytes (`genai::check`): one resource with one text of 100,000 bytes,
/// copied into each of its small spans. The shape of D261 (the audit of ANU-84).
fn mapped_to(tag: u8, cap: u64) -> ExportTraceServiceRequest {
    let resource = Resource { attributes: vec![kv("resource.text", any_value::Value::StringValue(text(u64::from(tag), 100_000)))], ..Default::default() };
    let scope = InstrumentationScope { name: "s".into(), ..Default::default() };
    let span = |i: usize| Span { trace_id: ids(tag, i).0.to_vec(), span_id: ids(tag, i).1.to_vec(), name: "s".into(), start_time_unix_nano: 1_764_000_000_000_000_000, ..Default::default() };
    let each = resource.encoded_len() as u64 + scope.name.len() as u64;
    let n = ((cap - 2 * each) / (each + span(0).encoded_len() as u64 + 8)) as usize;
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(resource),
            scope_spans: vec![ScopeSpans { scope: Some(scope), spans: (0..n).map(span).collect(), ..Default::default() }],
            ..Default::default()
        }],
    }
}

/// What one client sends, made before the start: it gets the HTTP and gRPC ports and returns its answer.
type Client = Box<dyn FnOnce(u16, u16) -> String + Send>;

/// The peak memory footprint of the server (`/usr/bin/time -l`; not RSS: docs/agents/lessons.md) while 16 clients each
/// send one export at the same moment (each made by `prepare` before the start), with the default flags but `extra`,
/// and the answers. Then the server stops (SIGINT: it commits what it took).
fn peak_with_16(extra: &[&str], prepare: &(dyn Fn(u8) -> Client + Sync)) -> (u64, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("magpie-sdk-batch-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cmd = Command::new("/usr/bin/time");
    cmd.args(["-l", env!("CARGO_BIN_EXE_magpie-server"), "--dir", dir.join("store").to_str().unwrap()]).args(extra);
    let started = common::start(cmd);
    let barrier = std::sync::Barrier::new(16);
    let answers: Vec<String> = std::thread::scope(|s| {
        let all: Vec<_> = (0..16u8)
            .map(|i| {
                let barrier = &barrier;
                s.spawn(move || {
                    let send = prepare(10 + i);
                    barrier.wait();
                    send(started.http, started.grpc)
                })
            })
            .collect();
        all.into_iter().map(|h| h.join().unwrap()).collect()
    });
    // The server is the child of `time`: stop it, and `time` writes its numbers.
    let out = Command::new("pgrep").args(["-P", &started.child.id().to_string()]).output().unwrap();
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(Command::new("kill").args(["-INT", &pid]).status().unwrap().success(), "server pid {pid:?}");
    let mut child = started.child;
    assert!(child.wait().unwrap().success());
    let err = started.err.join().unwrap();
    let peak = err.lines().find(|l| l.contains("peak memory footprint")).and_then(|l| l.split_whitespace().next()?.parse().ok()).expect("peak memory footprint");
    std::fs::remove_dir_all(&dir).unwrap();
    (peak, answers)
}

/// The memory of the server with 16 exports at once (ANU-87; D-anu87): the full SDK batch (protobuf, JSON, gRPC),
/// bodies at the new limit of 64 MiB, and small requests that map to the new `--max-mapped-bytes` (and to the old 64
/// MiB). One JSON line per case: the peak footprint in bytes and the answers. Not a timed run, but heavy (about 5 GB
/// sent, and stored; the server of the mapped cases peaks near 6 GB): run it alone, by hand:
///
///   cargo test --release -p magpie-server --test sdk_batch -- --ignored --nocapture memory_of_16_exports_at_once
#[test]
#[ignore = "by hand: heavy (16 exports of up to 64 MiB at once, about 5 GB in all); macOS /usr/bin/time"]
fn memory_of_16_exports_at_once() {
    fn post(ct: &'static str, body: Vec<u8>) -> Client {
        Box::new(move |port, _| outcome(http(port, "POST", "/v1/traces", ct, &body)))
    }
    let proto = |req: ExportTraceServiceRequest| post("application/x-protobuf", req.encode_to_vec());
    // As many spans of 50 KB as fit in the body limit, as protobuf and as JSON.
    let limit_proto = |tag| {
        let one = batch(tag).encode_to_vec().len() / SPANS;
        spans_of(tag, (magpie_server::MAX_BODY - (256 << 10)) / one)
    };
    let limit_json = |tag| {
        let mut n = (magpie_server::MAX_BODY - (256 << 10)) / (serde_json::to_vec(&batch(tag)).unwrap().len() / SPANS);
        loop {
            let body = serde_json::to_vec(&spans_of(tag, n)).unwrap();
            if body.len() <= magpie_server::MAX_BODY {
                return body;
            }
            n -= 16;
        }
    };
    let mapped_cap = magpie_server::MAX_BODY as u64 * magpie_server::MAPPED_PER_BODY;
    type Case<'a> = (&'a str, Vec<&'a str>, Box<dyn Fn(u8) -> Client + Sync + 'a>);
    let cases: Vec<Case> = vec![
        ("idle (no request)", vec![], Box::new(|_| Box::new(|_, _| "none".to_owned()))),
        ("SDK batch, OTLP/HTTP protobuf", vec![], Box::new(move |t| proto(batch(t)))),
        ("SDK batch, OTLP/HTTP JSON", vec![], Box::new(|t| post("application/json", serde_json::to_vec(&batch(t)).unwrap()))),
        ("SDK batch, OTLP/gRPC", vec![], Box::new(|t| {
            let req = batch(t);
            Box::new(move |_, grpc| grpc_export(grpc, req))
        })),
        ("64 MiB body of 50 KB spans, OTLP/HTTP protobuf", vec![], Box::new(move |t| proto(limit_proto(t)))),
        ("64 MiB body of 50 KB spans, OTLP/HTTP JSON", vec![], Box::new(move |t| post("application/json", limit_json(t)))),
        ("small requests that map to --max-mapped-bytes (default)", vec![], Box::new(move |t| proto(mapped_to(t, mapped_cap)))),
        ("small requests that map to 64 MiB (--max-mapped-bytes 67108864, the old default)", vec!["--max-mapped-bytes", "67108864"], Box::new(move |t| proto(mapped_to(t, 64 << 20)))),
    ];
    for (name, extra, prepare) in &cases {
        let (peak, answers) = peak_with_16(extra, prepare.as_ref());
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for a in &answers {
            *counts.entry(a.as_str()).or_default() += 1;
        }
        println!("{}", serde_json::json!({"case": name, "flags": extra, "peak_footprint_bytes": peak, "answers": counts}));
    }
}
