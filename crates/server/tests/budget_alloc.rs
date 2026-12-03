//! The count of `budget::json` is an upper bound of what the readers of the server allocate for a JSON body (D272;
//! the third review of ANU-84, item 1). A counting allocator measures the peak of the real decode of the reviewer's
//! bodies: OTLP/JSON with `magpiedb::internals::read_json` (as `POST /v1/traces` and the import read it), and a
//! score body with `magpiedb::internals::plain_json` (scores are read into a `serde_json::Value` first). Its own
//! test binary: the allocator counts every allocation of the process, so it has one test.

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

fn zeros(lists: usize) -> String {
    let one = format!("[{}]", vec!["0"; 10_000].join(","));
    format!("[{}]", vec![one.as_str(); lists].join(","))
}

/// A span with one attribute whose value is `value` (an AnyValue).
fn otlp_with_value(value: &str) -> String {
    format!(
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":[{{"key":"k","value":{value}}}]}}]}}]}}]}}"#
    )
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
    cases.push(("unknown key in an AnyValue, 100 lists of 10,000 zeros".into(), otlp_with_value(&format!(r#"{{"zz":{}}}"#, zeros(100)))));
    // The same under nested arrayValues: each AnyValue around it copies it again.
    for depth in [1, 10, 30] {
        let mut v = format!(r#"{{"zz":{}}}"#, zeros(100));
        for _ in 0..depth {
            v = format!(r#"{{"arrayValue":{{"values":[{v}]}}}}"#);
        }
        cases.push((format!("{depth} nested arrayValues, 100 lists of 10,000 zeros"), otlp_with_value(&v)));
    }
    // The key "value" written with an escape is the same key for serde.
    cases.push(("an escaped key \"value\", unknown key, 100 lists".into(), otlp_with_value(&format!(r#"{{"zz":{}}}"#, zeros(100))).replace(r#""key":"k","value""#, r#""key":"k","valu\u0065""#)));
    let ids = format!(r#"{{"resourceSpans":[{{"resource":{{"entityRefs":[{}]}},"scopeSpans":[]}}]}}"#, vec![format!(r#"{{"schemaUrl":"","type":"t","descriptionKeys":[],"idKeys":[{}]}}"#, vec![r#""""#; 10_000].join(",")); 100].join(","));
    cases.push(("100 entity refs of 10,000 empty id keys".into(), ids));

    for (name, body) in &cases {
        let cost = magpie_server::budget::json(body.as_bytes(), magpie_server::budget::json_object(), true);
        let (used, r) = peak(|| magpiedb::internals::read_json::<ExportTraceServiceRequest>(body.as_bytes()).map(drop));
        assert!(r.is_ok(), "{name}: {r:?}");
        eprintln!("OTLP/JSON {name}: body {} bytes, counted {}, decode peak {used}", body.len(), cost.bytes);
        assert!(used as u64 <= cost.bytes, "{name}: the decode took {used} bytes, the count was {}", cost.bytes);
    }

    // Scores: the body is read into a `serde_json::Value` first.
    let scores = format!(r#"{{"scores":[{{"traceId":"t","name":"n","value":1,"x":{}}}]}}"#, zeros(100));
    let cost = magpie_server::budget::json(scores.as_bytes(), 1024, false);
    let (used, r) = peak(|| magpiedb::internals::plain_json(&scores).map(drop));
    assert!(r.is_ok());
    eprintln!("scores: body {} bytes, counted {}, decode peak {used}", scores.len(), cost.bytes);
    assert!(used as u64 <= cost.bytes, "scores: the decode took {used} bytes, the count was {}", cost.bytes);
}
