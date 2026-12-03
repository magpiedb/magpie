//! The count of `budget::otlp_json` and `budget::json` is an upper bound of what the readers of the server allocate
//! for a JSON body (D272, D275; the third review of ANU-84, item 1, and the re-check of 0cd08d6). The array form of a
//! struct is refused before the decode, and an ordinary batch near the body limit fits the default budget. A counting
//! allocator measures the peak of the real decode of the reviewers' bodies: OTLP/JSON with
//! `magpiedb::internals::read_json` (as `POST /v1/traces` and the import read it), and a score body with
//! `magpiedb::internals::plain_json` (scores are read into a `serde_json::Value` first). Its own test binary: the
//! allocator counts every allocation of the process, so it has one test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(NOW.fetch_add(l.size(), SeqCst) + l.size(), SeqCst);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), SeqCst);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n > l.size() {
            PEAK.fetch_max(NOW.fetch_add(n - l.size(), SeqCst) + n - l.size(), SeqCst);
        } else {
            NOW.fetch_sub(l.size() - n, SeqCst);
        }
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The peak bytes allocated while `f` runs, above what was allocated before it.
fn peak<T>(f: impl FnOnce() -> T) -> (usize, T) {
    let base = NOW.load(SeqCst);
    PEAK.store(base, SeqCst);
    let r = f();
    (PEAK.load(SeqCst) - base, r)
}

/// Lists of 10,000 zeros, in a list (as the reviews sent them; OTLP/JSON refuses an array in an array, D275).
fn zeros(lists: usize) -> String {
    let one = format!("[{}]", vec!["0"; 10_000].join(","));
    format!("[{}]", vec![one.as_str(); lists].join(","))
}

/// The same lists, each in an object (`[{"z": [0, ..]}, ..]`), which OTLP/JSON takes.
fn zero_objects(lists: usize) -> String {
    let one = format!(r#"{{"z":[{}]}}"#, vec!["0"; 10_000].join(","));
    format!("[{}]", vec![one.as_str(); lists].join(","))
}

/// A span with one attribute whose value is `value` (an AnyValue).
fn otlp_with_value(value: &str) -> String {
    format!(
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":[{{"key":"k","value":{value}}}]}}]}}]}}]}}"#
    )
}

/// A span with the attributes `attrs` (a JSON array as it is written).
fn otlp_with_attributes(attrs: &str) -> String {
    format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":{attrs}}}]}}]}}]}}"#)
}

fn kv_s(k: &str, v: &str) -> String {
    format!(r#"{{"key":"{k}","value":{{"stringValue":"{v}"}}}}"#)
}
fn kv_i(k: &str, v: i64) -> String {
    format!(r#"{{"key":"{k}","value":{{"intValue":"{v}"}}}}"#)
}
fn span_with(n: usize, attrs: &[String], events: &str) -> String {
    format!(r#"{{"traceId":"{:032x}","spanId":"{:016x}","parentSpanId":"{:016x}","name":"GET /api/users/[id]","kind":2,"startTimeUnixNano":"1733200000000000000","endTimeUnixNano":"1733200000123000000","attributes":[{}],"events":[{events}],"status":{{"code":1}}}}"#, n + 1, n + 1, n + 7, attrs.join(","))
}
fn http_span(n: usize) -> String {
    let a = [kv_s("http.request.method", "GET"), kv_s("url.full", "https://api.example.com/api/users/12345?expand=orders"), kv_s("url.scheme", "https"), kv_s("server.address", "api.example.com"), kv_i("server.port", 443), kv_i("http.response.status_code", 200), kv_s("network.protocol.version", "1.1"), kv_s("user_agent.original", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36"), kv_s("http.route", "/api/users/[id]"), kv_s("client.address", "10.0.4.21")];
    span_with(n, &a, "")
}
fn dense_span(n: usize) -> String {
    span_with(n, &(0..40).map(|j| kv_i(&format!("a{j}"), j)).collect::<Vec<_>>(), "")
}
fn db_span(n: usize) -> String {
    let events = (0..5).map(|j| format!(r#"{{"timeUnixNano":"1733200000000000{j:03}","name":"log","attributes":[{},{}]}}"#, kv_s("level", "info"), kv_i("n", j))).collect::<Vec<_>>().join(",");
    span_with(n, &[kv_s("db.system", "postgresql"), kv_s("db.statement", "SELECT * FROM users WHERE id = $1"), kv_i("db.rows", 1)], &events)
}
fn genai_span(n: usize) -> String {
    let prompt = "You are a helpful assistant. ".repeat(60);
    span_with(n, &[kv_s("gen_ai.system", "openai"), kv_s("gen_ai.request.model", "gpt-4o"), kv_i("gen_ai.usage.input_tokens", 1200), kv_i("gen_ai.usage.output_tokens", 300), kv_s("gen_ai.prompt", &prompt), kv_s("gen_ai.completion", &prompt[..600])], "")
}
/// Spans made by `one` up to about `target` bytes, in one resource (7 attributes) and one scope.
fn batch(one: fn(usize) -> String, target: usize) -> String {
    let (mut spans, mut len) = (Vec::new(), 0);
    while len < target {
        let s = one(spans.len());
        len += s.len() + 1;
        spans.push(s);
    }
    let res = [kv_s("service.name", "checkout"), kv_s("service.version", "1.4.2"), kv_s("deployment.environment", "prod"), kv_s("host.name", "ip-10-0-3-17"), kv_s("telemetry.sdk.language", "nodejs"), kv_s("telemetry.sdk.name", "opentelemetry"), kv_s("telemetry.sdk.version", "1.30.0")].join(",");
    format!(r#"{{"resourceSpans":[{{"resource":{{"attributes":[{res}]}},"scopeSpans":[{{"scope":{{"name":"@opentelemetry/instrumentation-http","version":"0.57.0"}},"spans":[{}]}}]}}]}}"#, spans.join(","))
}

#[test]
fn the_json_count_is_not_below_the_decode() {
    let mut cases: Vec<(String, String)> = Vec::new();
    let mut ordinary = String::from(r#"{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"svc"}}]},"scopeSpans":[{"spans":["#);
    for i in 0..2000 {
        if i > 0 {
            ordinary.push(',');
        }
        ordinary.push_str(&format!(r#"{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"{:016x}","name":"llm.call","startTimeUnixNano":"1","endTimeUnixNano":"2","attributes":[{{"key":"gen_ai.prompt","value":{{"stringValue":"hello world this is a prompt"}}}},{{"key":"n","value":{{"intValue":"5"}}}}]}}"#, i + 1));
    }
    ordinary.push_str("]}]}]}");
    cases.push(("ordinary, 2,000 spans".into(), ordinary));
    // An unknown key in an AnyValue: serde copies the whole AnyValue (a `flatten` field) before it reads it.
    cases.push(("unknown key in an AnyValue, 100 lists of 10,000 zeros".into(), otlp_with_value(&format!(r#"{{"zz":{}}}"#, zero_objects(100)))));
    // The same under nested arrayValues: each AnyValue around it copies it again.
    for depth in [1, 10, 30] {
        let mut v = format!(r#"{{"zz":{}}}"#, zero_objects(100));
        for _ in 0..depth {
            v = format!(r#"{{"arrayValue":{{"values":[{v}]}}}}"#);
        }
        cases.push((format!("{depth} nested arrayValues, 100 lists of 10,000 zeros"), otlp_with_value(&v)));
    }
    // The key "value" written with an escape is the same key for serde.
    cases.push(("an escaped key \"value\", unknown key, 100 lists".into(), otlp_with_value(&format!(r#"{{"zz":{}}}"#, zero_objects(100))).replace(r#""key":"k","value""#, r#""key":"k","valu\u0065""#)));
    let ids = format!(r#"{{"resourceSpans":[{{"resource":{{"entityRefs":[{}]}},"scopeSpans":[]}}]}}"#, vec![format!(r#"{{"schemaUrl":"","type":"t","descriptionKeys":[],"idKeys":[{}]}}"#, vec![r#""""#; 10_000].join(",")); 100].join(","));
    cases.push(("100 entity refs of 10,000 empty id keys".into(), ids));

    // The array form of a struct (serde takes a struct also as a JSON array of its fields; the third review of
    // 0cd08d6, item 1): a KeyValue as ["k", value], an ArrayValue as [[values]], a span as [].
    let payload = format!(r#"{{"zz":{}}}"#, zeros(100));
    cases.push(("array form: a KeyValue [\"k\", value], unknown key".into(), otlp_with_attributes(&format!(r#"[["k",{payload}]]"#))));
    for depth in [1, 10, 30] {
        let mut v = payload.clone();
        for _ in 0..depth {
            v = format!(r#"{{"arrayValue":[[{v}]]}}"#);
        }
        cases.push((format!("array form: {depth} nested arrayValues [[..]]"), otlp_with_attributes(&format!(r#"[["k",{v}]]"#))));
    }
    let mut v = payload.clone();
    for _ in 0..10 {
        v = format!(r#"{{"kvlistValue":[[["k",{v}]]]}}"#);
    }
    cases.push(("array form: 10 nested kvlistValues".into(), otlp_with_attributes(&format!(r#"[["k",{v}]]"#))));
    cases.push(("array form: 1,000,000 spans []".into(), format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, vec!["[]"; 1_000_000].join(","))));
    // Ordinary batches of the OTel semantic conventions (the review's factor shapes), 4 MiB each, and a dense one
    // near the body limit: the count must stay above the decode, and is printed against the body.
    for (name, one, target) in [
        ("HTTP server spans, 10 attributes, 4 MiB", http_span as fn(usize) -> String, 4 << 20),
        ("40 small int attributes, 4 MiB", dense_span, 4 << 20),
        ("DB spans, 3 attributes, 5 events, 4 MiB", db_span, 4 << 20),
        ("GenAI spans, prompts of 1.7 KB, 4 MiB", genai_span, 4 << 20),
        ("40 small int attributes, 15 MiB", dense_span, 15 << 20),
    ] {
        cases.push((name.into(), batch(one, target)));
    }

    let mut measured = Vec::new();
    for (name, body) in &cases {
        let cost = magpie_server::budget::otlp_json(body.as_bytes());
        let (used, r) = peak(|| magpiedb::internals::read_json::<ExportTraceServiceRequest>(body.as_bytes()).map(drop));
        assert!(r.is_ok(), "{name}: {r:?}");
        let x = |n: u64| n as f64 / body.len() as f64;
        match &cost {
            Ok(c) => eprintln!("OTLP/JSON {name}: body {} bytes, counted {} (x{:.1}), decode peak {used} (x{:.1})", body.len(), c.bytes, x(c.bytes), x(used as u64)),
            Err(m) => eprintln!("OTLP/JSON {name}: body {} bytes, refused before the decode ({m}); decode peak {used} (x{:.1})", body.len(), x(used as u64)),
        }
        measured.push((name, body.len() as u64, cost, used as u64));
    }
    for (name, len, cost, used) in measured {
        match cost {
            // The array form of a struct is refused before the decode (D275): no count can follow serde through it.
            Err(_) => assert!(name.starts_with("array form"), "{name}: refused"),
            Ok(c) => {
                assert!(!name.starts_with("array form"), "{name}: the array form was taken");
                assert!(used <= c.bytes, "{name}: the decode took {used} bytes, the count was {}", c.bytes);
                // An ordinary batch, also a dense one near the body limit of 16 MiB, fits the default budget.
                if name.contains("MiB") {
                    assert!(c.bytes < magpie_server::INGEST_MEMORY, "{name}: counted {} for {len} bytes, more than the budget", c.bytes);
                }
            }
        }
    }

    // Scores: the body is read into a `serde_json::Value` first.
    // Also in the array form of the request (`[[score, ..]]`, which serde takes too): the tree is the same.
    let one = format!(r#"{{"traceId":"t","name":"n","value":1,"x":{}}}"#, zeros(100));
    for scores in [format!(r#"{{"scores":[{one}]}}"#), format!(r#"[[{one}]]"#)] {
        let cost = magpie_server::budget::json(scores.as_bytes(), 1024);
        let (used, r) = peak(|| magpiedb::internals::plain_json(&scores).map(drop));
        assert!(r.is_ok());
        eprintln!("scores: body {} bytes, counted {}, decode peak {used}", scores.len(), cost.bytes);
        assert!(used as u64 <= cost.bytes, "scores: the decode took {used} bytes, the count was {}", cost.bytes);
    }
}
