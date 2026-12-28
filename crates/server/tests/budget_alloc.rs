//! The counts of `budget` (`otlp_json`, `json`, `protobuf`) are not below what the readers of the server allocate for
//! any body here (D272, D275, D276; the reviews of ANU-84). The array form of a struct is refused before the decode,
//! and an ordinary batch fits the default budget: small spans up to 15 MiB, model calls of 50 KB up to the body limit
//! of 64 MiB (ANU-87). A counting allocator measures the peak of the
//! real decode (the sizes the program asks for; the allocator's rounding is not in it): OTLP/JSON with
//! `magpie_server::otlp_json::read` (as `POST /v1/traces` and the import read it; with a lone UTF-16 surrogate it
//! makes a copy of the body first, D-ur-1), the same request as protobuf with
//! prost (as HTTP and gRPC read it), and a score body with `magpiedb::internals::plain_json` (scores are read into a
//! `serde_json::Value` first), and the body of the run diff (`DiffQuery`, ANU-110). OTLP logs (ANU-97) too: the read (`otlp_json::read_logs` or prost), the grouping of the
//! GenAI events (`logs::map`) and their mapping (`logs::spans`), all under one count (`budget::otlp_json` or
//! `budget::protobuf_logs`, with `budget::LOG_RECORD_MAPPED` for each record), as `signals::store_logs` holds them under its place. Its own test binary: the allocator counts every allocation of the process, so it has
//! one test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use magpie_server::budget::Cost;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use prost::Message;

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
fn genai_cut_span(n: usize) -> String {
    let prompt = "You are a helpful assistant. ".repeat(60);
    span_with(n, &[kv_s("gen_ai.request.model", "gpt-4o"), kv_s("gen_ai.prompt", &prompt), kv_s("gen_ai.completion", r"Your parcel is on its way now \ud83d")], "")
}
/// An attribute whose value is an array of `n` ints, and one of strings.
fn kv_ints(k: &str, n: usize) -> String {
    format!(r#"{{"key":"{k}","value":{{"arrayValue":{{"values":[{}]}}}}}}"#, (0..n).map(|v| format!(r#"{{"intValue":"{v}"}}"#)).collect::<Vec<_>>().join(","))
}
fn kv_strs(k: &str, vs: &[&str]) -> String {
    format!(r#"{{"key":"{k}","value":{{"arrayValue":{{"values":[{}]}}}}}}"#, vs.iter().map(|v| format!(r#"{{"stringValue":"{v}"}}"#)).collect::<Vec<_>>().join(","))
}
fn int_arrays_span(n: usize) -> String {
    span_with(n, &(0..10).map(|j| kv_ints(&format!("a{j}"), 5)).collect::<Vec<_>>(), "")
}
fn int_array_100_span(n: usize) -> String {
    span_with(n, &[kv_ints("a", 100)], "")
}
fn str_arrays_span(n: usize) -> String {
    span_with(n, &(0..10).map(|j| kv_strs(&format!("s{j}"), &["alpha", "beta", "gamma"])).collect::<Vec<_>>(), "")
}
/// Made-up words of `len` bytes with a line break and a quote now and then, as model text has (ANU-87).
fn words(seed: usize, len: usize) -> String {
    const W: [&str; 8] = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel"];
    let mut s = String::with_capacity(len + 16);
    let mut i = seed;
    while s.len() < len {
        i = i.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        s.push_str(W[(i >> 61) as usize]);
        s.push(match s.len() % 40 {
            0..=1 => '\n',
            2 => '"',
            _ => ' ',
        });
    }
    s.truncate(len - 1);
    s.push('.');
    s
}
/// A model call of the GenAI conventions with 50 KB of text in its messages (40,000 bytes in, 10,000 out): the span of
/// an SDK's full batch of ANU-87. The messages are JSON in a string attribute, so their quotes are escaped twice.
fn messages_span(n: usize) -> String {
    let msgs = |role: &str, len: usize| {
        let m = format!(r#"[{{"role":"{role}","parts":[{{"type":"text","content":{}}}]}}]"#, serde_json::to_string(&words(n * 2 + len, len)).unwrap());
        format!(r#"{{"key":"gen_ai.{}.messages","value":{{"stringValue":{}}}}}"#, if role == "user" { "input" } else { "output" }, serde_json::to_string(&m).unwrap())
    };
    span_with(n, &[kv_s("gen_ai.operation.name", "chat"), kv_s("gen_ai.request.model", "model-x"), kv_i("gen_ai.usage.input_tokens", 10_000), kv_i("gen_ai.usage.output_tokens", 2_500), msgs("user", 40_000), msgs("assistant", 10_000)], "")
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

/// What `ingest` holds under the place of an OTLP/JSON request: the read, the mapping, the text of the answer. Returns
/// the spans stored, the spans refused and the text.
fn read_and_map(body: &[u8]) -> (usize, usize, String) {
    let magpie_server::otlp_json::Read { req, refused, .. } = magpie_server::otlp_json::read(body).unwrap();
    let (spans, refused) = magpie_server::genai::spans_with(req, &refused);
    let message = magpie_server::refused_message(&refused);
    (spans.len(), refused.count, message)
}

/// The OTLP trace bodies. `push` measures one as JSON and as protobuf and drops it, so there are never two of them in
/// memory. `check` compares the numbers when all of them are measured and printed.
#[derive(Default)]
struct Cases {
    /// The name, the bytes of the body, the count, the peak of the decode.
    json: Vec<(String, u64, Result<Cost, &'static str>, u64)>,
    protobuf: Vec<(String, Cost, u64)>,
}

impl Cases {
    fn push(&mut self, (name, body): (String, String)) {
        let cost = magpie_server::budget::otlp_json(body.as_bytes());
        let (used, r) = peak(|| magpie_server::otlp_json::read(body.as_bytes()).map(drop));
        // The array form of a span is no object: the reader refuses the request too (it is refused before it).
        assert!(r.is_ok() || name.starts_with("array form"), "{name}: {r:?}");
        let x = |n: u64| n as f64 / body.len() as f64;
        match &cost {
            Ok(c) => eprintln!("OTLP/JSON {name}: body {} bytes, counted {} (x{:.1}{}), decode peak {used} (x{:.1})", body.len(), c.bytes, x(c.bytes), if c.bytes > magpie_server::INGEST_MEMORY { ", over the default budget" } else { "" }, x(used as u64)),
            Err(m) => eprintln!("OTLP/JSON {name}: body {} bytes, refused before the decode ({m}); decode peak {used} (x{:.1})", body.len(), x(used as u64)),
        }
        self.json.push((name.clone(), body.len() as u64, cost, used as u64));

        // The same request as OTLP/protobuf: `budget::protobuf` against prost's decode.
        // The serde form of `opentelemetry-proto` makes the protobuf body. A value that only JSON can hold wrong (an
        // id that is not hex) has no protobuf form: skipped.
        let Ok(req) = magpiedb::internals::read_json::<ExportTraceServiceRequest>(body.as_bytes()) else { return };
        drop(body);
        let bytes = req.encode_to_vec();
        drop(req);
        let cost = magpie_server::budget::protobuf(&bytes).unwrap();
        let (used, r) = peak(|| ExportTraceServiceRequest::decode(&bytes[..]).map(drop));
        assert!(r.is_ok(), "{name}: {r:?}");
        let x = |n: u64| n as f64 / bytes.len() as f64;
        eprintln!("OTLP/protobuf {name}: body {} bytes, counted {} (x{:.1}), decode peak {used} (x{:.1})", bytes.len(), cost.bytes, x(cost.bytes), x(used as u64));
        self.protobuf.push((name, cost, used as u64));
    }

    fn check(self) {
        for (name, len, cost, used) in self.json {
            match cost {
                // The array form of a struct is refused before the decode (D275): no count can follow serde through it.
                Err(_) => assert!(name.starts_with("array form"), "{name}: refused"),
                Ok(c) => {
                    assert!(!name.starts_with("array form"), "{name}: the array form was taken");
                    assert!(used <= c.bytes, "{name}: the decode took {used} bytes, the count was {}", c.bytes);
                    // An ordinary batch fits the default budget: small spans up to 15 MiB (also a dense one), the GenAI
                    // spans of 50 KB up to the body limit of 64 MiB.
                    if name.contains("MiB") && !name.starts_with("array attributes") {
                        assert!(c.bytes < magpie_server::INGEST_MEMORY, "{name}: counted {} for {len} bytes, more than the budget", c.bytes);
                    }
                }
            }
        }
        for (name, cost, used) in self.protobuf {
            assert!(used <= cost.bytes, "{name}, protobuf: the decode took {used} bytes, the count was {}", cost.bytes);
            if name.starts_with("GenAI messages") {
                assert!(cost.bytes < magpie_server::INGEST_MEMORY, "{name}, protobuf: counted {}, more than the budget", cost.bytes);
            }
        }
    }
}

#[test]
fn the_json_count_is_not_below_the_decode() {
    let mut cases = Cases::default();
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
    // Lists of one item (the re-check of dfc6731): a Rust `Vec` that holds one item has room for 4 (`RawVec` starts at
    // 4 for items of 1 to 1,024 bytes), so a scope or a resource with one span takes 4 times the struct, not 2.
    let rep = |s: &str, n: usize| vec![s; n].join(",");
    let resources = |scope: &str, scopes: usize, n: usize| format!(r#"{{"resourceSpans":[{}]}}"#, rep(&format!(r#"{{"scopeSpans":[{}]}}"#, rep(scope, scopes)), n));
    cases.push(("lists of one: 10 resources x 10,000 scopes x 1 span".into(), resources(r#"{"spans":[{}]}"#, 10_000, 10)));
    cases.push(("lists of one: 10,000 resources x 1 scope x 1 span".into(), resources(r#"{"spans":[{}]}"#, 1, 10_000)));
    cases.push(("lists of one: 10 resources x 10,000 scopes x 1 span of 1 link".into(), resources(r#"{"spans":[{"links":[{}]}]}"#, 10_000, 10)));
    let refs = format!(r#"{{"resourceSpans":[{{"resource":{{"entityRefs":[{}]}},"scopeSpans":[]}}]}}"#, rep(r#"{"schemaUrl":"","type":"t","idKeys":[""],"descriptionKeys":[""]}"#, 10_000));
    cases.push(("lists of one: 10,000 entity refs of 1 id key and 1 description key".into(), refs));

    // Spans that the reader refuses one by one (D-ur-2): each keeps its reason, not a span. A wrong id in each, and a
    // wrong value of the resource for all of them.
    let refused = |span: &str, resource: &str| format!(r#"{{"resourceSpans":[{{"resource":{{"attributes":[{resource}]}},"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, rep(span, 100_000));
    cases.push(("100,000 spans with an id that is not hex".into(), refused(r#"{"traceId":"zz"}"#, "")));
    cases.push(("100,000 empty spans of a resource with a wrong value".into(), refused("{}", r#"{"key":"k","value":{"doubleValue":"x"}}"#)));
    cases.push(("100,000 spans with 100 null attributes".into(), refused(&format!(r#"{{"attributes":[{}]}}"#, rep("null", 100)), "")));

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
        // A text cut inside an emoji in every span: the reader copies the body to write U+FFFD (D-ur-1).
        ("GenAI spans, a cut emoji in each, 15 MiB", genai_cut_span, 15 << 20),
        ("40 small int attributes, 15 MiB", dense_span, 15 << 20),
        // Arrays in attributes: each item is in two AnyValues, so it counts 3 times (the re-check of dfc6731, later
        // item 2). These need not fit the budget (F78 limits).
        ("array attributes: 10 arrays of 5 ints, 15 MiB", int_arrays_span, 15 << 20),
        ("array attributes: 10 arrays of 5 ints, 16 MiB", int_arrays_span, (16 << 20) - 8192),
        ("array attributes: 1 array of 100 ints, 15 MiB", int_array_100_span, 15 << 20),
        ("array attributes: 10 arrays of 3 strings, 16 MiB", str_arrays_span, (16 << 20) - 8192),
        // ANU-87: an SDK's full batch of model calls of 50 KB (512 spans), and the same spans up to the body limit of
        // 64 MiB (D341): both fit the default budget, as JSON and as protobuf.
        ("GenAI messages, 50 KB spans, 24 MiB (an SDK batch of 512 spans of 50,000 bytes of text)", messages_span, 512 * 50_000),
        ("GenAI messages, 50 KB spans, 64 MiB", messages_span, (64 << 20) - (128 << 10)),
    ] {
        cases.push((name.into(), batch(one, target)));
    }

    cases.check();

    // A refused resource with a wrong value deep in an attribute (review of the branch, m1): its reason holds the path
    // of the value, and every one of its spans is refused for it. The read, the mapping and the text of the answer
    // (what `ingest` holds under the place of the request) must stay under the count: the reason is kept once, and
    // only the first reasons are made into text. Before, each span copied it twice (191 MB for a body of 300 KB).
    for levels in [0usize, 20, 38] {
        let mut value = String::from(r#"{"doubleValue":"x"}"#);
        for _ in 0..levels {
            value = format!(r#"{{"arrayValue":{{"values":[{value}]}}}}"#);
        }
        let body = format!(r#"{{"resourceSpans":[{{"resource":{{"attributes":[{{"key":"k","value":{value}}}]}},"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, vec!["{}"; 100_000].join(","));
        let cost = magpie_server::budget::otlp_json(body.as_bytes()).unwrap();
        let (used, (stored, refused, message)) = peak(|| read_and_map(body.as_bytes()));
        assert_eq!((stored, refused), (0, 100_000), "{levels} levels");
        assert!(message.starts_with("100000 span(s) refused. span 0: resource.attributes[0].value."), "{levels} levels: {}", &message[..message.len().min(200)]);
        eprintln!("OTLP/JSON a refused resource, a wrong value under {levels} levels, 100,000 spans: body {} bytes, counted {}, read+map peak {used} (x{:.2} of the count)", body.len(), cost.bytes, used as f64 / cost.bytes as f64);
        assert!(used as u64 <= cost.bytes, "{levels} levels: the read and the mapping took {used} bytes, the count was {}", cost.bytes);
    }

    // The arguments of a tool as the SDKs send them: JSON text in an attribute, with objects in lists in objects. The
    // mapping writes every key on a line, with an indent (F171): the read and the mapping stay under the count.
    let edits = (0..40).map(|i| format!(r#"{{"old_string":"{}","new_string":"{}","range":{{"from":{i},"to":{}}}}}"#, words(i, 120).replace(['\n', '"'], " "), words(i + 99, 120).replace(['\n', '"'], " "), i + 9)).collect::<Vec<_>>().join(",");
    let args = serde_json::to_string(&format!(r#"{{"file":{{"id":"f-1","path":"src/a.rs"}},"edits":[{edits}]}}"#)).unwrap();
    let tool = |n: usize| span_with(n, &[kv_s("gen_ai.operation.name", "execute_tool"), format!(r#"{{"key":"gen_ai.tool.call.arguments","value":{{"stringValue":{args}}}}}"#)], "");
    let body = format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, (0..400).map(tool).collect::<Vec<_>>().join(","));
    let cost = magpie_server::budget::otlp_json(body.as_bytes()).unwrap();
    let (used, (stored, refused, _)) = peak(|| read_and_map(body.as_bytes()));
    assert_eq!((stored, refused), (400, 0));
    eprintln!("OTLP/JSON 400 tool calls with nested arguments: body {} bytes, counted {}, read+map peak {used} (x{:.2} of the count)", body.len(), cost.bytes, used as f64 / cost.bytes as f64);
    assert!(used as u64 <= cost.bytes, "tool calls: the read and the mapping took {used} bytes, the count was {}", cost.bytes);

    // OTLP logs (ANU-97): what `store_logs` holds under its place is the read, the events grouped into spans and the
    // mapped spans. Bodies: GenAI events of one span, of 100,000 spans (one record each: the most new spans), records
    // that are no GenAI event (each refused), records with an id that is not hex (refused by the reader), and an
    // unknown key with 100 lists of 10,000 zeros.
    let ev = |i: usize, name: &str| format!(r#"{{"timeUnixNano":"{}","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"{:016x}","eventName":"{name}","attributes":[{{"key":"gen_ai.system","value":{{"stringValue":"openai"}}}}],"body":{{"kvlistValue":{{"values":[{{"key":"content","value":{{"stringValue":"where is my parcel {i}"}}}}]}}}}}}"#, i + 1, i + 1);
    let logs = |records: String| format!(r#"{{"resourceLogs":[{{"resource":{{"attributes":[{{"key":"service.name","value":{{"stringValue":"svc"}}}}]}},"scopeLogs":[{{"scope":{{"name":"opentelemetry.instrumentation.openai_v2"}},"logRecords":[{records}]}}]}}]}}"#);
    let one_span = |i: usize| ev(i, "gen_ai.user.message").replacen(&format!(r#""spanId":"{:016x}""#, i + 1), r#""spanId":"0000000000000001""#, 1);
    let log_cases: Vec<(&str, String)> = vec![
        ("logs: 2,000 GenAI events of one span", logs((0..2000).map(one_span).collect::<Vec<_>>().join(","))),
        ("logs: 100,000 GenAI events, each of its own span", logs((0..100_000).map(|i| ev(i, "gen_ai.choice")).collect::<Vec<_>>().join(","))),
        ("logs: 20,000 GenAI events with 40 small int attributes each", logs((0..20_000).map(|i| ev(i, "gen_ai.choice").replacen(r#""attributes":["#, &format!(r#""attributes":[{},"#, (0..40).map(|j| kv_i(&format!("a{j}"), j)).collect::<Vec<_>>().join(",")), 1)).collect::<Vec<_>>().join(","))),
        ("logs: 100,000 records that are no GenAI event", logs((0..100_000).map(|i| ev(i, "app.log")).collect::<Vec<_>>().join(","))),
        ("logs: 100,000 records with an id that is not hex", logs(rep(r#"{"traceId":"zz","eventName":"gen_ai.choice"}"#, 100_000))),
        ("logs: unknown key, 100 lists of 10,000 zeros", logs(format!(r#"{{"timeUnixNano":"1","eventName":"gen_ai.choice","body":{{"zz":{}}}}}"#, zero_objects(100)))),
    ];
    let read_map = |req: ExportLogsServiceRequest| {
        let mapped = magpie_server::logs::map(req);
        let (message, scores) = (mapped.message(), mapped.scores.len());
        let (spans, refused) = magpie_server::logs::spans(mapped.traces);
        (spans.len(), refused.count, scores, message)
    };
    for (name, body) in &log_cases {
        let cost = magpie_server::budget::otlp_json_logs(body.as_bytes()).unwrap();
        let (used, r) = peak(|| magpie_server::otlp_json::read_logs(body.as_bytes()).map(|read| read_map(read.req)));
        let (stored, refused, _, _) = r.unwrap_or_else(|e| panic!("{name}: {e}"));
        let records = name.split(' ').nth(1).unwrap().replace(',', "").parse::<u64>().unwrap_or(1);
        assert_eq!(cost.spans, records, "{name}: the log records are counted as spans");
        eprintln!("OTLP/JSON {name}: body {} bytes, counted {} (x{:.1}), read+map peak {used} (x{:.1}), {stored} spans, {refused} refused", body.len(), cost.bytes, cost.bytes as f64 / body.len() as f64, used as f64 / body.len() as f64);
        assert!(used as u64 <= cost.bytes, "{name}: the read and the mapping took {used} bytes, the count was {}", cost.bytes);
        let Ok(req) = magpiedb::internals::read_json::<ExportLogsServiceRequest>(body.as_bytes()) else { continue };
        let bytes = req.encode_to_vec();
        let cost = magpie_server::budget::protobuf_logs(&bytes).unwrap();
        let (used, r) = peak(|| ExportLogsServiceRequest::decode(&bytes[..]).map(read_map));
        assert!(r.is_ok(), "{name}: {r:?}");
        eprintln!("OTLP/protobuf {name}: body {} bytes, counted {}, decode+map peak {used}", bytes.len(), cost.bytes);
        assert!(used as u64 <= cost.bytes, "{name}, protobuf: the decode and the mapping took {used} bytes, the count was {}", cost.bytes);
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

    // The body of `POST /v1/traces/diff` and of the MCP tool `diff_traces` (ANU-110): read straight into `DiffQuery`
    // with `internals::read_json`; a body that this read refuses is read again with `plain_json` (`input::read` looks
    // for a short form). Long trace ids with every field, and a value of the wrong type (both reads). The count with
    // no price per object, the smallest.
    let long = "t".repeat(1 << 20);
    let all = r#""maxSteps":2000,"previewChars":1000,"thresholds":{"durationRatio":2,"durationMs":250,"tokenRatio":2,"tokens":100,"costRatio":2,"cost":0.001}"#;
    for (name, diff) in [("every field", format!(r#"{{"a":"{long}","b":"{long}",{all}}}"#)), ("a value of the wrong type", format!(r#"{{"a":"{long}","b":{}}}"#, zeros(100)))] {
        let cost = magpie_server::budget::json(diff.as_bytes(), 0);
        let (used, typed) = peak(|| match magpiedb::internals::read_json::<magpiedb::DiffQuery>(diff.as_bytes()) {
            Ok(q) => q.a.len() == long.len(),
            Err(_) => !magpiedb::internals::plain_json(&diff).is_ok_and(|v| v.is_object()),
        });
        assert!(typed == (name == "every field"), "{name}");
        eprintln!("diff ({name}): body {} bytes, counted {}, decode peak {used} (x{:.2} of the count)", diff.len(), cost.bytes, used as f64 / cost.bytes as f64);
        assert!(used as u64 <= cost.bytes, "diff ({name}): the decode took {used} bytes, the count was {}", cost.bytes);
    }

    // The body of `POST /v1/traces/why` and of the MCP tool `why_traces` (ANU-135): two lists of many short trace ids,
    // read straight into `WhyQuery`; with a short form (`"from": "24h"`) it is read again with `plain_json`.
    let ids = vec![r#""t12345""#; 100_000].join(",");
    for (name, why) in [("ids", format!(r#"{{"a":{{"traceIds":[{ids}]}},"b":{{"traceIds":[{ids}]}}}}"#)), ("a short form", format!(r#"{{"a":{{"traceIds":[{ids}],"from":"24h"}}}}"#))] {
        let cost = magpie_server::budget::json(why.as_bytes(), 0);
        let (used, typed) = peak(|| match magpiedb::internals::read_json::<magpiedb::WhyQuery>(why.as_bytes()) {
            Ok(q) => q.a.trace_ids.is_some_and(|v| v.len() == 100_000),
            Err(_) => !magpiedb::internals::plain_json(&why).is_ok_and(|v| v.is_object()),
        });
        assert!(typed == (name == "ids"), "{name}");
        eprintln!("why ({name}): body {} bytes, counted {}, decode peak {used} (x{:.2} of the count)", why.len(), cost.bytes, used as f64 / cost.bytes as f64);
        assert!(used as u64 <= cost.bytes, "why ({name}): the decode took {used} bytes, the count was {}", cost.bytes);
    }
}
