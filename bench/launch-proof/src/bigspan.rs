//! `bigspan`: the largest span accepted and searchable through magpie-server. Per size, one trace of one span whose
//! text (input + output) is that many bytes, with a unique needle word at the end of its output. An accepted span
//! must come back byte for byte and be found by its needle and by a phrase of its last words; a refused one must be
//! a documented 413 refusal with nothing of it stored.
//!
//! magpie-proof bigspan --server <magpie-server> --work <new dir> --out <file.json> [--sizes 1M,5M,20M,30M]
//!   [--proto http|http-json|grpc] [--server-args ""] [--must-accept 0] [--seed 1] [--min-free-gb 5]
//!   [--plant none|wrong|refused] [--label TEXT]
//!   --must-accept SIZE: every size up to SIZE must be accepted (0: none must). With the default server limits
//!   (16 MiB body) a 20 MB span is refused: run --must-accept 30M with raised limits, e.g.
//!   --server-args "--max-body-bytes 67108864 --max-mapped-bytes 268435456 --ingest-memory-mb 2048".
//!
//! The helpers at the end (`Sampler`, `needle`, `send`, `get_raw`) are used by `bigtrace` too.

use crate::client::{Answer, Grpc, Http};
use crate::common::*;
use crate::gen::{to_json, to_proto, Gen, Shape, SpanV};
use crate::load::{Proto, Target};
use crate::readback::{read_back, same, wait_committed, Ledger, State};
use crate::server::{version, Server};
use futures_util::StreamExt;
use prost::Message;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The refusals of a request over a documented limit (crates/server/README.md "Limits", "Run it"): the class of
/// `client::word` (the status or gRPC code and the first word of the server's message).
pub const REFUSED_413: [&str; 10] = [
    "413 body",
    "413 MAPPED_TOO_LARGE",
    "413 DECODE_TOO_LARGE",
    "413 TOO_MANY_SPANS",
    "413 LIST_TOO_LONG",
    "ResourceExhausted TOO_LARGE",
    "ResourceExhausted MAPPED_TOO_LARGE",
    "ResourceExhausted DECODE_TOO_LARGE",
    "ResourceExhausted TOO_MANY_SPANS",
    "ResourceExhausted LIST_TOO_LONG",
];

/// The span of size `bytes` (text of input + output, at most) with `needle` as the last word of its output.
pub fn span_with_needle(g: &Gen, t: u64, s: u32, bytes: usize, needle: &str) -> SpanV {
    let mut v = g.span_sized(t, s, bytes.saturating_sub(needle.len() + 1));
    if !v.output.is_empty() {
        v.output.push(' ');
    }
    v.output.push_str(needle);
    v
}

/// The last `n` words of a text, as a phrase.
pub fn last_words(text: &str, n: usize) -> String {
    let w: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
    w[w.len().saturating_sub(n)..].join(" ")
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let sizes = a.list("sizes", "1M,5M,20M,30M")?;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let mut server_args = crate::ingest::split_args(&a.str("server-args", ""))?;
    let must_accept = a.u64("must-accept", 0)?;
    let seed = a.u64("seed", 1)?;
    let min_free = a.u64("min-free-gb", 5)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    a.finish()?;
    if sizes.is_empty() || sizes.iter().any(|s| *s < 64) {
        return usage("--sizes: a list of text sizes of at least 64 bytes");
    }
    match plant {
        Plant::Lost => return usage("bigspan plants: none, wrong (the expected bytes changed) or refused (a tiny --max-body-bytes)"),
        Plant::Refused if !sizes.iter().any(|s| *s <= must_accept) => return usage("--plant refused needs a --must-accept that covers a size"),
        Plant::Refused if server_args.iter().any(|x| x == "--max-body-bytes") => return usage("--plant refused sets --max-body-bytes itself"),
        _ => {}
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let store = work.join("store");
    if plant == Plant::Refused {
        // planted: the server refuses every body over 64 KiB, while --must-accept asks for larger spans
        server_args.extend(["--max-body-bytes".into(), "65536".into()]);
    }
    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    args.extend(server_args.iter().cloned());
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("server_args".into(), json!(args));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let mut srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(60))?;
    let target = Target { http: Http::new(srv.http, Duration::from_secs(600)), grpc_port: srv.grpc };
    let http = Http::new(srv.http, Duration::from_secs(600));
    let g = Gen::new(seed, 0, 1, 1_700_000_000_000, Shape::Plain);
    let mut ledger = Ledger::default();
    let mut grpc = None;
    let mut acked = 0u64;
    let mut rows = Vec::new();
    let mut planted_done = false;
    for (i, &size) in sizes.iter().enumerate() {
        let t = i as u64;
        let nd = needle(seed, t);
        let v = span_with_needle(&g, t, 0, size as usize, &nd);
        let (tid, sid) = (crate::gen::hex(&v.trace_id), crate::gen::hex(&v.span_id));
        let text_bytes = (v.input.len() + v.output.len()) as u64;
        let mut want = g.expected(&v);
        let phrase = last_words(&v.output, 3);
        let name = format!("size {} ({size} bytes)", i + 1);
        let sampler = Sampler::start(srv.pid);
        let cpu0 = crate::server::cpu_secs(srv.pid);
        let sent = rt.block_on(send(&target, proto, &g, std::slice::from_ref(&v), 0, &mut grpc));
        let cpu_write = crate::server::cpu_secs(srv.pid).zip(cpu0).map(|(b, a)| b - a);
        let a = &sent.answer;
        // No answer over HTTP: the server may have answered before the client sent the whole body, and closed. Send
        // it again with a client that reads the answer while it sends (as curl does), to name what the server said.
        let read_while_sending = (a.unknown && proto != Proto::Grpc).then(|| {
            let body = match proto {
                Proto::HttpJson => to_json(&g, std::slice::from_ref(&v)).into_bytes(),
                _ => to_proto(&g, std::slice::from_ref(&v)).encode_to_vec(),
            };
            post_reading_while_sending(srv.http, "/v1/traces", proto == Proto::HttpJson, &body)
        });
        drop(v);
        let server_class = match &read_while_sending {
            Some(Ok(c)) => c.clone(),
            Some(Err(e)) => e.clone(),
            None => a.class.clone(),
        };
        let refused_cleanly = !a.ok && REFUSED_413.contains(&server_class.as_str());
        ledger.set(t, 1, 1, if a.ok { State::Acked } else if sent.unknown { State::Unknown } else { State::Refused });
        eprintln!("magpie-proof bigspan: {name}: {} in {:.0} ms{}", a.class, a.ms, if read_while_sending.is_some() { format!(" (read while sending: {server_class})") } else { String::new() });
        checks.add(&format!("{name}: accepted, or refused by the server with a documented 413 class"), a.ok || refused_cleanly, json!({"class": a.class, "server_class": server_class}));
        if !a.ok {
            // what an OTLP SDK sees: the Rust (reqwest), Python (http.client via requests) and Node (fetch) clients
            // send the whole body before they read the answer
            checks.add(
                &format!("{name}: the refusal reaches a client that reads the answer after its whole body"),
                a.refused && REFUSED_413.contains(&a.class.as_str()),
                json!({"class": a.class, "server_class": server_class}),
            );
        }
        if size <= must_accept {
            // a target: a size the server does not take is a measured limit (the refusal itself is checked above)
            checks.add_target(&format!("{name}: accepted (--must-accept {must_accept})"), a.ok, json!({"class": a.class}));
        }
        let mut row = json!({
            "size_asked": size, "text_bytes": text_bytes, "wire_bytes": sent.wire_bytes, "class": a.class, "accepted": a.ok,
            "class_read_while_sending": read_while_sending.map(|r| r.unwrap_or_else(|e| e)),
            "write_ms": a.ms, "tries": sent.tries, "server_cpu_s_write": cpu_write,
        });
        if a.ok {
            acked += 1;
            let (committed, wait_ms) = rt.block_on(wait_committed(&http, acked, Duration::from_secs(600)));
            row["commit_wait_ms"] = json!(wait_ms);
            checks.add(&format!("{name}: the store counts every accepted span after the commit"), committed == Some(acked), json!({"storage_spans": committed, "accepted": acked}));
            if plant == Plant::Wrong && !planted_done {
                // planted: the expected text differs by one byte
                want["output"] = json!(format!("{}x", want["output"].as_str().unwrap_or("")));
                planted_done = true;
            }
            // (a) the span by its ids: every field, the text byte for byte
            let t0 = Instant::now();
            let r = rt.block_on(http.get(&format!("/v1/traces/{tid}/spans/{sid}")));
            let get_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let (ok, detail) = match &r {
                Ok((200, got)) => match same(got, &want) {
                    None => (true, json!({"ms": get_ms})),
                    Some(f) => (false, json!({"differs": f, "got_len": got[f].as_str().map(str::len), "want_len": want[f].as_str().map(str::len)})),
                },
                Ok((st, _)) => (false, json!({"status": st})),
                Err(e) => (false, json!({"no_answer": e})),
            };
            checks.add(&format!("{name}: GET /v1/traces/{{id}}/spans/{{spanId}} gives the span byte for byte"), ok, detail);
            // (b) the needle at the end of the output
            let (n_needle, needle_ms) = timed_count(&rt, &http, json!({"text": {"words": nd}}));
            checks.add(&format!("{name}: the needle at the end of the output is found once"), n_needle == Some(1), json!({"count": n_needle}));
            // (c) a phrase of the last 3 words
            let (n_phrase, phrase_ms) = timed_count(&rt, &http, json!({"text": {"phrase": phrase}}));
            checks.add(&format!("{name}: a phrase of the last 3 words of the output is found"), n_phrase.is_some_and(|n| n >= 1), json!({"count": n_phrase}));
            row["read_ms"] = json!({"get_span": get_ms, "count_needle": needle_ms, "count_phrase": phrase_ms});
        } else {
            // a refused trace: nothing of it stored (after a commit would have shown it)
            let (_, wait_ms) = rt.block_on(wait_committed(&http, acked, Duration::from_secs(60)));
            let (n_trace, _) = timed_count(&rt, &http, json!({"traceId": tid}));
            checks.add(&format!("{name}: refused, and nothing of its trace is stored"), n_trace == Some(0), json!({"count": n_trace, "wait_ms": wait_ms}));
        }
        let (peak, _) = sampler.stop();
        row["server_peak_footprint_mb"] = json!(peak as f64 / 1048576.0);
        row["server_peak_footprint_since_start_mb"] = json!(srv.footprint().map(|(_, p)| p as f64 / 1048576.0));
        row["server_cpu_s_total"] = json!(crate::server::cpu_secs(srv.pid).zip(cpu0).map(|(b, a)| b - a));
        let alive = srv.alive();
        checks.add(&format!("{name}: the server is alive"), alive, json!({}));
        rows.push(row);
        if !alive {
            break;
        }
    }
    let alive = srv.alive();
    if !alive {
        srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    }
    let http = Http::new(srv.http, Duration::from_secs(3600));
    // every accepted span, read back by an export (each regenerated from its ids)
    let expect = |t: u64, s: u32| g.expected(&span_with_needle(&g, t, s, sizes[t as usize] as usize, &needle(seed, t)));
    let rb = rt.block_on(read_back(&http, &g, &ledger, &expect, false));
    checks.add("every accepted span read back whole and once, no refused one present", rb["ok"] == json!(true), rb.clone());
    let stop = srv.stop(Duration::from_secs(300));
    checks.add("the server stops cleanly (exit 0)", stop["clean"] == json!(true), stop.clone());
    let largest = rows.iter().filter(|r| r["accepted"] == json!(true)).filter_map(|r| r["text_bytes"].as_u64()).max();
    let measured = json!({
        "proto": proto.name(),
        "sizes": rows,
        "largest_accepted_text_bytes": largest,
        "read_back": rb,
        "stop": stop,
        "store_bytes_after": crate::server::dir_bytes(&store),
    });
    finish(&out, "bigspan", &a, &label, head, &checks, measured)
}

fn timed_count(rt: &tokio::runtime::Runtime, http: &Http, filter: Value) -> (Option<u64>, f64) {
    let t0 = Instant::now();
    let r = rt.block_on(http.post("/v1/count", &json!({ "filter": filter })));
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    (r.ok().filter(|(st, _)| *st == 200).and_then(|(_, v)| v["count"].as_u64()), ms)
}

/// A word of 20 letters of a..y for trace `t`: the generator's words have at most 9 letters, so no generated text
/// holds it, and the needles of two traces differ.
pub fn needle(seed: u64, t: u64) -> String {
    let h = mix(seed ^ 0x4E_EED1E ^ t.wrapping_mul(0x9E37_79B9));
    (0..20u64).map(|j| (b'a' + (mix(h.wrapping_add(j)) % 25) as u8) as char).collect()
}

/// The server's memory, read every 50 ms on a thread of its own, until `stop`: the peak of the samples (bytes).
pub struct Sampler {
    on: Arc<AtomicBool>,
    peak: Arc<AtomicU64>,
    first: Option<u64>,
    h: Option<std::thread::JoinHandle<()>>,
}
impl Sampler {
    pub fn start(pid: i32) -> Sampler {
        let (on, peak) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU64::new(0)));
        let first = crate::server::footprint(pid).map(|(now, _)| now);
        let (o, p) = (on.clone(), peak.clone());
        let h = std::thread::spawn(move || {
            while o.load(Ordering::Relaxed) {
                if let Some((now, _)) = crate::server::footprint(pid) {
                    p.fetch_max(now, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        Sampler { on, peak, first, h: Some(h) }
    }
    /// (peak, footprint at the start), bytes.
    pub fn stop(mut self) -> (u64, u64) {
        self.on.store(false, Ordering::Relaxed);
        if let Some(h) = self.h.take() {
            let _ = h.join();
        }
        (self.peak.load(Ordering::Relaxed), self.first.unwrap_or(0))
    }
}

pub struct Sent {
    pub answer: Answer,
    pub tries: u32,
    /// some try had no answer: the request may or may not be stored
    pub unknown: bool,
    pub wire_bytes: u64,
}

/// One OTLP request of these spans, sent again (1 s apart, at most `retries` times) when the OTLP spec says so.
pub async fn send(target: &Target, proto: Proto, g: &Gen, spans: &[SpanV], retries: u32, grpc: &mut Option<Grpc>) -> Sent {
    let (proto_body, json_body) = match proto {
        Proto::HttpJson => (None, Some(to_json(g, spans).into_bytes())),
        _ => (Some(to_proto(g, spans)), None),
    };
    let wire_bytes = proto_body.as_ref().map(|b| b.encoded_len()).or(json_body.as_ref().map(|b| b.len())).unwrap_or(0) as u64;
    let mut unknown = false;
    let mut tries = 0;
    loop {
        tries += 1;
        let a = match proto {
            Proto::Http => target.http.otlp(proto_body.as_ref().unwrap().encode_to_vec(), false).await,
            Proto::HttpJson => target.http.otlp(json_body.clone().unwrap(), true).await,
            Proto::Grpc => {
                if grpc.is_none() {
                    *grpc = Grpc::connect(target.grpc_port, None).await.ok();
                }
                match grpc.as_mut() {
                    Some(c) => {
                        let a = c.export(proto_body.clone().unwrap()).await;
                        if a.unknown {
                            *grpc = None;
                        }
                        a
                    }
                    None => Answer { ok: false, class: "NO_CONNECTION".into(), refused: false, retry: true, unknown: true, ms: 0.0 },
                }
            }
        };
        unknown |= a.unknown;
        if a.ok || !a.retry || tries > retries {
            return Sent { answer: a, tries, unknown, wire_bytes };
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

/// `POST path` over a plain HTTP/1.1 connection that reads the answer WHILE it sends the body, and stops sending
/// when the answer has come (as curl does): an answer the server sends before it has read the whole body (a 413 by
/// `Content-Length`) is seen even when the server then closes the connection. Ok: the class (`413 body`); Err: no
/// answer (`NO_ANSWER_RAW`).
pub fn post_reading_while_sending(port: u16, path: &str, json: bool, body: &[u8]) -> Result<String, String> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|_| "NO_CONNECTION_RAW".to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(300))).ok();
    let ct = if json { "application/json" } else { "application/x-protobuf" };
    let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let mut r = s.try_clone().map_err(|_| "NO_CONNECTION_RAW".to_string())?;
    let answered = Arc::new(AtomicBool::new(false));
    let seen = answered.clone();
    let reader = std::thread::spawn(move || {
        let mut got = Vec::new();
        let mut buf = [0u8; 65536];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            seen.store(true, Ordering::Relaxed);
        }
        got
    });
    if s.write_all(head.as_bytes()).is_ok() {
        for c in body.chunks(65536) {
            if answered.load(Ordering::Relaxed) || s.write_all(c).is_err() {
                break;
            }
        }
    }
    let got = reader.join().unwrap_or_default();
    parse_answer(&got, json).ok_or_else(|| "NO_ANSWER_RAW".to_string())
}

/// The class of a raw HTTP/1.1 answer: the status and the first word of the OTLP error message (protobuf
/// `google.rpc.Status` or JSON `{"message"}`), or `OK` for a 2xx. None when there is no status line.
pub fn parse_answer(raw: &[u8], json: bool) -> Option<String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let status: u16 = head.split(' ').nth(1)?.parse().ok()?;
    if (200..300).contains(&status) {
        return Some("OK".into());
    }
    let mut body = raw[end + 4..].to_vec();
    if head.lines().any(|l| l.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked") {
        body = unchunk(&body);
    } else if let Some(len) = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())) {
        body.truncate(len);
    }
    let msg = if json {
        serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or_default()
    } else {
        <RpcStatus as Message>::decode(&body[..]).map(|s| s.message).unwrap_or_default()
    };
    Some(format!("{status} {}", crate::client::word(&msg)))
}

fn unchunk(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = b[i..].windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&b[i..i + p]).ok().and_then(|x| usize::from_str_radix(x.split(';').next().unwrap_or("").trim(), 16).ok()).unwrap_or(0);
        i += p + 2;
        if size == 0 || i + size > b.len() {
            break;
        }
        out.extend_from_slice(&b[i..i + size]);
        i += size + 2;
        if i >= b.len() {
            break;
        }
    }
    out
}

/// `GET path` read to its end: (status, body bytes, ms). Err: no answer, or the body broke off.
pub async fn get_raw(http: &Http, path: &str) -> Result<(u16, Vec<u8>, f64), String> {
    let t0 = Instant::now();
    let r = http.c.get(format!("{}{path}", http.base)).send().await.map_err(|e| format!("no answer (timeout: {})", e.is_timeout()))?;
    let st = r.status().as_u16();
    let mut body = Vec::new();
    let mut s = r.bytes_stream();
    while let Some(c) = s.next().await {
        body.extend_from_slice(&c.map_err(|e| format!("the body broke off after {} bytes (timeout: {})", body.len(), e.is_timeout()))?);
    }
    Ok((st, body, t0.elapsed().as_secs_f64() * 1000.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needles_are_long_unique_words_the_generator_never_makes() {
        let a = needle(1, 0);
        assert_eq!(a.len(), 20);
        assert!(a.bytes().all(|c| (b'a'..=b'y').contains(&c)));
        assert_ne!(a, needle(1, 1));
        assert_ne!(a, needle(2, 0));
        let g = Gen::new(1, 0, 1, 0, Shape::Plain);
        let v = span_with_needle(&g, 0, 0, 100_000, &a);
        assert!(v.output.ends_with(&format!(" {a}")));
        assert!(v.input.len() + v.output.len() <= 100_000 && v.input.len() + v.output.len() > 99_900);
        // the generator's words are at most 9 letters: the needle is in no text of it
        assert!(g.text(5, 1 << 20).split(' ').all(|w| w.len() <= 9));
        assert_eq!(last_words(&v.output, 3).split(' ').count(), 3);
        assert!(last_words(&v.output, 3).ends_with(&a));
        assert_eq!(last_words("one two", 3), "one two");
    }

    #[test]
    fn a_raw_answer_gives_its_class() {
        let body = RpcStatus { code: 8, message: "body is larger than 16777216 bytes".into() }.encode_to_vec();
        let mut raw = format!("HTTP/1.1 413 Payload Too Large\r\ncontent-type: application/x-protobuf\r\ncontent-length: {}\r\n\r\n", body.len()).into_bytes();
        raw.extend_from_slice(&body);
        assert_eq!(parse_answer(&raw, false).as_deref(), Some("413 body"));
        let j = br#"{"code":8,"message":"MAPPED_TOO_LARGE: the spans"}"#;
        let mut raw = format!("HTTP/1.1 413 Payload Too Large\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n", j.len()).into_bytes();
        raw.extend_from_slice(j);
        raw.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(parse_answer(&raw, true).as_deref(), Some("413 MAPPED_TOO_LARGE"));
        assert_eq!(parse_answer(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n", false).as_deref(), Some("OK"));
        assert_eq!(parse_answer(b"HTTP/1.1 413", false), None);
        assert_eq!(parse_answer(b"", false), None);
    }

    #[test]
    fn refusal_classes_are_413_or_resource_exhausted() {
        for c in REFUSED_413 {
            assert!(c.starts_with("413 ") || c.starts_with("ResourceExhausted "), "{c}");
        }
        assert_eq!(format!("413 {}", crate::client::word("body is larger than 16777216 bytes")), "413 body");
        assert_eq!(format!("ResourceExhausted {}", crate::client::word("TOO_LARGE: the message is larger than 1 bytes")), "ResourceExhausted TOO_LARGE");
    }
}
