//! Very deep input at every door of the REAL server (ANU-79): the binary runs as a child process, with the threads
//! it has in production (tokio worker and blocking threads: 2 MiB of stack each, the default of tokio 1.54
//! `Builder::thread_stack_size`). Each request with a value nested 127, 128, 129, 5,000 and 200,000 levels deep
//! must get an error answer, and the server must answer the next request. A stack overflow ends the server
//! process: the next request then finds no server, and the test fails with the request that came before.
//!
//! The doors: every HTTP route with a body (the JSON query API, the scores, the delete), OTLP/HTTP with a JSON
//! and with a protobuf body, OTLP/gRPC, and `magpie-server import` in its three formats. Run this file in a release
//! AND in a debug build: a debug build needs several times the stack for the same text (F62).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use prost::bytes::{Buf, BufMut};
use serde_json::Value;

const DEPTHS: [usize; 5] = [127, 128, 129, 5_000, 200_000];

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

fn work(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-deep-server-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").expect("a free port").local_addr().expect("address").port()
}

/// One HTTP/1.1 request on a new connection: the status and the body as text.
fn http(port: u16, method: &str, path: &str, content_type: &str, body: &[u8]) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(120)))?;
    write!(s, "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\r\n", body.len())?;
    s.write_all(body)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let code = raw.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((code, raw.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_owned())))
}

struct Srv {
    child: Child,
    port: u16,
    grpc: u16,
    dir: PathBuf,
    /// The requests after which the server had stopped. It is started again, so that one run shows every door
    /// that stops it.
    stopped: Vec<String>,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Srv {
    fn start(dir: &Path) -> Srv {
        let (port, grpc) = (free_port(), free_port());
        let child = server()
            .args(["--dir", dir.to_str().unwrap(), "--durability", "none"])
            .args(["--http-addr", &format!("127.0.0.1:{port}"), "--grpc-addr", &format!("127.0.0.1:{grpc}")])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut srv = Srv { child, port, grpc, dir: dir.to_path_buf(), stopped: Vec::new() };
        let end = Instant::now() + Duration::from_secs(60);
        while !http(port, "GET", "/healthz", "text/plain", b"").is_ok_and(|r| r.0 == 200) {
            if srv.child.try_wait().unwrap().is_some() {
                // Its reason: a port taken by another process between `free_port` and the bind, or another.
                let mut err = String::new();
                let _ = std::io::Read::read_to_string(srv.child.stderr.as_mut().unwrap(), &mut err);
                panic!("the server ended: {err}");
            }
            assert!(Instant::now() < end, "the server did not start in 60 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut err = srv.child.stderr.take().unwrap();
        std::thread::spawn(move || std::io::copy(&mut err, &mut std::io::sink()));
        srv
    }

    /// Does the server still run and answer? If not, the request before (`after`) is written down, and a new
    /// server starts on the same store.
    fn alive(&mut self, after: &str) -> bool {
        let answer = http(self.port, "GET", "/healthz", "text/plain", b"");
        let status = self.child.try_wait().unwrap();
        if status.is_none() && answer.as_ref().is_ok_and(|r| r.0 == 200) {
            return true;
        }
        self.stopped.push(format!("{after}: exit {status:?}"));
        let _ = self.child.kill();
        let _ = self.child.wait();
        let stopped = std::mem::take(&mut self.stopped);
        *self = Srv::start(&self.dir.clone());
        self.stopped = stopped;
        false
    }

    /// The request must get a 4xx answer, and the server must answer the next request.
    fn refused(&mut self, path: &str, content_type: &str, body: &[u8], what: &str) {
        let r = http(self.port, "POST", path, content_type, body);
        if !self.alive(what) {
            return;
        }
        let (code, text) = r.unwrap_or_else(|e| panic!("{what}: no answer: {e}"));
        assert!((400..500).contains(&code), "{what}: {code} {}", &text[..text.len().min(300)]);
    }

    /// No request stopped the server.
    fn finish(mut self) {
        let stopped = std::mem::take(&mut self.stopped);
        drop(self);
        assert!(stopped.is_empty(), "the server STOPPED (a stack overflow ends the process) after {} requests:\n{}", stopped.len(), stopped.join("\n"));
    }
}

/// `open` n times, then `inner`, then `close` n times.
fn nest(open: &str, inner: &str, close: &str, n: usize) -> String {
    let mut s = String::with_capacity(n * (open.len() + close.len()) + inner.len());
    (0..n).for_each(|_| s.push_str(open));
    s.push_str(inner);
    (0..n).for_each(|_| s.push_str(close));
    s
}

/// Span filters n levels deep, of each kind that nests: `not`, `and`, `or`, and a list in a value of `attributes`.
fn span_filters(n: usize) -> Vec<(&'static str, String)> {
    let leaf = r#"{"userId":"u"}"#;
    vec![
        ("not", nest(r#"{"not":"#, leaf, "}", n)),
        ("and", nest(r#"{"and":["#, leaf, "]}", n)),
        ("or", nest(r#"{"or":["#, leaf, "]}", n)),
        ("attributes", format!(r#"{{"attributes":{{"k":{}}}}}"#, nest("[", "0", "]", n))),
    ]
}

/// Trace filters n levels deep: `not`, `and`, `or`, a span condition with a deep span filter, a deep list in an
/// attribute of `root`.
fn trace_filters(n: usize) -> Vec<(&'static str, String)> {
    let leaf = r#"{"userId":"u"}"#;
    vec![
        ("not", nest(r#"{"not":"#, leaf, "}", n)),
        ("and", nest(r#"{"and":["#, leaf, "]}", n)),
        ("or", nest(r#"{"or":["#, leaf, "]}", n)),
        ("anySpan not", format!(r#"{{"anySpan":[{}]}}"#, nest(r#"{"not":"#, leaf, "}", n))),
        ("root attributes", format!(r#"{{"root":{{"attributes":{{"k":{}}}}}}}"#, nest("[", "0", "]", n))),
    ]
}

/// The bodies of every HTTP route with a body, n levels deep, each kind.
fn api_bodies(n: usize) -> Vec<(&'static str, String, String)> {
    let mut out = Vec::new();
    for (kind, f) in span_filters(n) {
        for path in ["/v1/search", "/v1/count", "/v1/aggregate", "/v1/export"] {
            out.push((path, kind.to_string(), format!(r#"{{"filter":{f}}}"#)));
        }
    }
    for (kind, f) in trace_filters(n) {
        out.push(("/v1/traces/find", kind.to_string(), format!(r#"{{"filter":{f}}}"#)));
        out.push(("/v1/traces/delete", kind.to_string(), format!(r#"{{"filter":{f}}}"#)));
        out.push(("/v1/scores/aggregate", kind.to_string(), format!(r#"{{"score":{{"name":"q"}},"traces":{f}}}"#)));
    }
    out.push(("/v1/scores", "a list as the value".into(), format!(r#"{{"scores":[{{"traceId":"t","name":"q","value":{}}}]}}"#, nest("[", "0", "]", n))));
    out.push(("/v1/scores", "an object as the value".into(), format!(r#"{{"scores":[{{"traceId":"t","name":"q","value":{}}}]}}"#, nest(r#"{"a":"#, "0", "}", n))));
    // Routes whose types do not nest: a deep text is still a body.
    for path in ["/v1/sessions/find", "/v1/export/scores", "/v1/search", "/v1/traces/delete", "/v1/scores"] {
        out.push((path, "lists as the body".into(), nest("[", "0", "]", n)));
    }
    out.push(("/v1/sessions/find", "lists in the filter".into(), format!(r#"{{"filter":{}}}"#, nest("[", "0", "]", n))));
    out
}

#[test]
fn a_very_deep_body_of_the_json_api_is_an_error_and_the_server_goes_on() {
    let work = work("api");
    let mut srv = Srv::start(&work.join("store"));
    // A trace to find: the deep queries must not be answered from an empty store by luck.
    let ok = r#"{"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b174","name":"a","startTimeUnixNano":"1764000000000000000","endTimeUnixNano":"1764000000100000000"}]}]}]}"#;
    assert_eq!(http(srv.port, "POST", "/v1/traces", "application/json", ok.as_bytes()).unwrap().0, 200);
    for n in DEPTHS {
        for (path, kind, body) in api_bodies(n) {
            srv.refused(path, "application/json", body.as_bytes(), &format!("{path}, {kind}, {n} levels"));
        }
    }
    // And a plain query still works.
    let (code, text) = http(srv.port, "POST", "/v1/traces/find", "application/json", br#"{"filter":{"not":{"and":[{"userId":"nobody"}]}}}"#).unwrap();
    assert_eq!(code, 200, "{text}");
    srv.finish();
    std::fs::remove_dir_all(work).unwrap();
}

/// One OTLP/JSON request with one span whose attribute `k` has the value `value` (OTLP/JSON `AnyValue`), and
/// `gen_ai.input.messages` = `messages` (a string, which the mapping reads as JSON).
fn otlp_json(value: &str, messages: &str) -> String {
    format!(
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"5b8efff798038103d269b633813fc60d","spanId":"eee19b7ec3c1b175","name":"deep","startTimeUnixNano":"1764000000000000000","attributes":[{{"key":"k","value":{value}}},{{"key":"gen_ai.input.messages","value":{{"stringValue":{}}}}}]}}]}}]}}]}}"#,
        serde_json::to_string(messages).unwrap()
    )
}

/// A JSON text that is a list `n` levels deep around a string that is itself such a text, `layers` times. The
/// GenAI mapping reads a string of a message as JSON, and a string in that as JSON again.
fn texts_in_texts(n: usize, layers: usize) -> String {
    let mut t = String::from("\"x\"");
    for _ in 0..layers {
        t = nest("[", &serde_json::to_string(&t).unwrap(), "]", n);
    }
    t
}

// ---- protobuf, written by hand from the inside out: the encoder of prost calls itself for each level ----

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// A field of wire type 2 (bytes, a message).
fn field(tag: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 12);
    varint(((tag as u64) << 3) | 2, &mut out);
    varint(body.len() as u64, &mut out);
    out.extend_from_slice(body);
    out
}

/// An `AnyValue` that is `n` lists (`array_value`, field 5 of `AnyValue`; `values`, field 1 of `ArrayValue`) or
/// `n` key-value lists (`kvlist_value`, field 6; `KeyValue` key 1, value 2) around the number 7.
fn any_value(n: usize, kvlist: bool) -> Vec<u8> {
    let mut v = vec![0x18, 0x07]; // int_value = 7 (field 3, varint)
    for _ in 0..n {
        v = if kvlist {
            let mut kv = field(1, b"k");
            kv.extend(field(2, &v));
            field(6, &field(1, &kv))
        } else {
            field(5, &field(1, &v))
        };
    }
    v
}

/// An `ExportTraceServiceRequest` with one span whose attribute `k` is `value` (an encoded `AnyValue`).
fn otlp_protobuf(value: &[u8]) -> Vec<u8> {
    let mut span = field(1, &[0x5b; 16]); // trace_id
    span.extend(field(2, &[0xee; 8])); // span_id
    span.extend(field(5, b"deep")); // name
    span.push((7 << 3) | 1); // start_time_unix_nano, fixed64
    span.extend_from_slice(&1_764_000_000_000_000_000u64.to_le_bytes());
    let mut kv = field(1, b"k");
    kv.extend(field(2, value));
    span.extend(field(9, &kv)); // attributes
    field(1, &field(2, &field(2, &span))) // resource_spans { scope_spans { spans } }
}

#[test]
fn a_very_deep_otlp_body_is_an_error_and_the_server_goes_on() {
    let work = work("otlp");
    let mut srv = Srv::start(&work.join("store"));
    for n in DEPTHS {
        // OTLP/JSON: a list in a list is three levels of JSON, a key-value list four.
        let lists = nest(r#"{"arrayValue":{"values":["#, r#"{"intValue":"7"}"#, "]}}", n);
        let kvlists = nest(r#"{"kvlistValue":{"values":[{"key":"k","value":"#, r#"{"intValue":"7"}"#, "}]}}", n);
        for (kind, body) in [("lists", otlp_json(&lists, "[]")), ("kvlists", otlp_json(&kvlists, "[]")), ("lists as the body", nest("[", "0", "]", n))] {
            srv.refused("/v1/traces", "application/json", body.as_bytes(), &format!("OTLP/JSON, {kind}, {n} levels"));
        }
        // A message string that is a JSON text n levels deep: the mapping reads it with the plain reader. 127
        // levels is a text that the reader reads: the span is stored, so it is no error. The server must go on.
        let messages = otlp_json(r#"{"intValue":"7"}"#, &nest("[", r#"{"role":"user","content":"hi"}"#, "]", n));
        let r = http(srv.port, "POST", "/v1/traces", "application/json", messages.as_bytes());
        if srv.alive(&format!("OTLP/JSON, a message text {n} levels deep")) {
            assert!(r.is_ok_and(|r| r.0 == 200 || r.0 == 400), "OTLP/JSON, a message text {n} levels deep");
        }
        // OTLP/protobuf: prost stops at 100 levels of its own (a list in a list is two).
        for (kind, value) in [("lists", any_value(n, false)), ("kvlists", any_value(n, true))] {
            srv.refused("/v1/traces", "application/x-protobuf", &otlp_protobuf(&value), &format!("OTLP/protobuf, {kind}, {n} levels"));
        }
    }
    // Texts in texts: 100 levels of lists around a string that is such a text again, 12 times (the escapes double
    // the size of each layer).
    let body = otlp_json(r#"{"intValue":"7"}"#, &texts_in_texts(100, 12));
    let r = http(srv.port, "POST", "/v1/traces", "application/json", body.as_bytes());
    if srv.alive("OTLP/JSON, texts in texts") {
        assert!(r.is_ok_and(|r| r.0 == 200 || r.0 == 400), "OTLP/JSON, texts in texts");
    }
    srv.finish();
    std::fs::remove_dir_all(work).unwrap();
}

// ---- gRPC with a body made by hand ----

/// Sends the bytes as they are, and keeps the bytes of the answer.
#[derive(Clone, Copy)]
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
    fn encode(&mut self, item: Vec<u8>, dst: &mut tonic::codec::EncodeBuf<'_>) -> Result<(), tonic::Status> {
        dst.put_slice(&item);
        Ok(())
    }
}

impl tonic::codec::Decoder for Raw {
    type Item = Vec<u8>;
    type Error = tonic::Status;
    fn decode(&mut self, src: &mut tonic::codec::DecodeBuf<'_>) -> Result<Option<Vec<u8>>, tonic::Status> {
        let mut out = vec![0; src.remaining()];
        src.copy_to_slice(&mut out);
        Ok(Some(out))
    }
}

#[test]
fn a_very_deep_grpc_export_is_an_error_and_the_server_goes_on() {
    let work = work("grpc");
    let mut srv = Srv::start(&work.join("store"));
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let path = tonic::codegen::http::uri::PathAndQuery::from_static("/opentelemetry.proto.collector.trace.v1.TraceService/Export");
    let export = |port: u16, body: Vec<u8>| {
        rt.block_on(async {
            let channel = tonic::transport::Channel::from_shared(format!("http://127.0.0.1:{port}")).unwrap().connect().await.map_err(|e| e.to_string())?;
            let mut client = tonic::client::Grpc::new(channel).max_encoding_message_size(64 << 20);
            client.ready().await.map_err(|e| e.to_string())?;
            client.unary(tonic::Request::new(body), path.clone(), Raw).await.map(|r| r.into_inner()).map_err(|s| format!("{:?}: {}", s.code(), s.message()))
        })
    };
    assert_eq!(export(srv.grpc, otlp_protobuf(&any_value(3, false))), Ok(vec![]), "a body that fits is taken");
    for n in DEPTHS {
        for (kind, value) in [("lists", any_value(n, false)), ("kvlists", any_value(n, true))] {
            let what = format!("OTLP/gRPC, {kind}, {n} levels");
            let r = export(srv.grpc, otlp_protobuf(&value));
            if !srv.alive(&what) {
                continue;
            }
            // tonic-prost 0.14 answers a body that prost cannot decode with INTERNAL (`codec.rs`, `from_decode_error`),
            // before the service sees it. Not a code that an OTLP exporter sends again.
            let e = r.expect_err(&what);
            assert!(e.starts_with("Internal: ") && e.contains("recursion limit reached"), "{what}: {e}");
        }
    }
    srv.finish();
    std::fs::remove_dir_all(work).unwrap();
}

#[test]
fn a_very_deep_line_of_an_import_is_refused_and_the_import_goes_on() {
    let work = work("import");
    let good = r#"{"traceId":"t","spanId":"good","kind":"tool_call","startedAt":1764000000000}"#;
    for n in DEPTHS {
        let lists = nest("[", "0", "]", n);
        let cases = [
            ("magpie", "attributes", format!(r#"{{"traceId":"t","spanId":"a","kind":"k","startedAt":1,"attributes":{{"k":{lists}}}}}"#), good.to_string()),
            ("magpie", "events", format!(r#"{{"traceId":"t","spanId":"e","kind":"k","startedAt":1,"events":[{lists}]}}"#), good.to_string()),
            ("magpie", "a score value", format!(r#"{{"traceId":"t","name":"q","value":{lists},"at":1}}"#), good.to_string()),
            ("magpie", "lists as the line", lists.clone(), good.to_string()),
            ("otlp", "lists", otlp_json(&nest(r#"{"arrayValue":{"values":["#, r#"{"intValue":"7"}"#, "]}}", n), "[]"), otlp_json(r#"{"intValue":"7"}"#, "[]")),
            ("otlp", "lists as the line", lists.clone(), otlp_json(r#"{"intValue":"7"}"#, "[]")),
            ("langsmith", "inputs", format!(r#"{{"id":"r1","trace_id":"t1","run_type":"llm","name":"n","start_time":"2024-04-29T00:49:12Z","inputs":{{"k":{lists}}}}}"#), r#"{"id":"r2","trace_id":"t2","name":"n","run_type":"llm","start_time":"2024-04-29T00:49:13Z"}"#.to_string()),
            ("langsmith", "lists as the line", lists.clone(), r#"{"id":"r2","trace_id":"t2","name":"n","run_type":"llm","start_time":"2024-04-29T00:49:13Z"}"#.to_string()),
        ];
        for (format, kind, line, after) in cases {
            let file = work.join("lines.ndjson");
            std::fs::write(&file, format!("{line}\n{after}\n")).unwrap();
            let store = work.join(format!("store-{n}"));
            let out = server().args(["import", "--dir", store.to_str().unwrap(), "--format", format, "--memory-mb", "64", file.to_str().unwrap()]).output().unwrap();
            let what = format!("import --format {format}, {kind}, {n} levels");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.code().is_some(), "the import STOPPED (signal) at {what}: {:?} {}", out.status, &err[err.len().saturating_sub(500)..]);
            let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{what}: {e}: {err}"));
            assert_eq!(report["spans"], 1, "{what}: the line after the deep one is imported: {report} {err}");
            assert_eq!(report["skippedLines"].as_u64().unwrap() + report["refused"].as_u64().unwrap(), 1, "{what}: {report}");
            std::fs::remove_dir_all(&store).unwrap();
        }
    }
    std::fs::remove_dir_all(work).unwrap();
}
