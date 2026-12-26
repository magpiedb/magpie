//! The JSON of a big answer is not written on a thread of the runtime: there every other request waits for it, also
//! `/healthz` and the answers to OTLP exports. No clock here: the runtime of the test has one thread, the one of the
//! test, and a counting allocator says how many bytes that thread allocated while a request ran. A body that is
//! written there is allocated there. The allocator counts the process too (the peak memory of `GET /v1/traces/{id}`),
//! so this file has one test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use magpie_server::Server;
use magpiedb::{Durability, Options, Span, Store};
use tower::ServiceExt;

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// The bytes this thread asked for so far.
    static HERE: Cell<usize> = const { Cell::new(0) };
}

fn more(n: usize) {
    PEAK.fetch_max(NOW.fetch_add(n, SeqCst) + n, SeqCst);
    let _ = HERE.try_with(|h| h.set(h.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        more(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), SeqCst);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n > l.size() {
            more(n - l.size());
        } else {
            NOW.fetch_sub(l.size() - n, SeqCst);
        }
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// What a request may allocate on the thread of the runtime: the router, the headers, the read of a small query. The
/// answers of this test are larger, each at least four times.
const SMALL: usize = 24 * 1024;

const SPANS: usize = 400;

fn spans() -> Vec<Span> {
    let at = 1_790_000_000_000;
    let mut out = Vec::new();
    for i in 0..SPANS {
        let mut s = Span::new("big", format!("s{i:04}"), "model_generation", at + i as i64);
        s.ended_at = Some(at + i as i64 + 5);
        s.input = format!("line {i}\n\"é\" \u{2028} ").repeat(300);
        s.output = "a short answer".into();
        s.cost = Some(0.25);
        out.push(s);
        // Many traces: each in a session of its own, or all in the session `many`.
        for (name, session) in [("own", format!("own{i}")), ("many", "many".into())] {
            let mut s = Span::new(format!("{name}{i}"), "r", "agent_run", at + i as i64);
            s.name = "a run of an agent".into();
            s.session_id = Some(session);
            s.input = "the question of a person ".repeat(4);
            out.push(s);
        }
    }
    out
}

#[test]
fn a_big_answer_is_not_written_on_a_thread_of_the_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path(), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    store.write(spans()).unwrap();
    store.commit().unwrap();
    let app = Server::new(store.clone(), 1 << 20).http();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    // The answer; what this thread allocated until the answer was there; the peak of the process above the start.
    let call = |method: &str, path: &str, body: &str| -> (StatusCode, Vec<u8>, usize, usize) {
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
        rt.block_on(async {
            let (here, base) = (HERE.get(), NOW.load(SeqCst));
            PEAK.store(base, SeqCst);
            let resp = app.clone().oneshot(req).await.unwrap();
            let (here, peak) = (HERE.get() - here, PEAK.load(SeqCst) - base);
            assert_eq!(resp.headers()["content-type"], "application/json", "{path}");
            (resp.status(), axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec(), here, peak)
        })
    };

    // The answer of the trace is the answers of its spans, in the order of the store, byte for byte.
    let one = |id: &str| {
        let (status, body, ..) = call("GET", &format!("/v1/traces/big/spans/{id}"), "");
        assert_eq!(status, StatusCode::OK);
        String::from_utf8(body).unwrap().strip_suffix('\n').unwrap().to_string()
    };
    let each: Vec<String> = store.get_trace("big").unwrap().iter().map(|s| one(&s.span_id)).collect();
    assert_eq!(each.len(), SPANS);
    let expected = format!("{{\"spans\":[{}]}}\n", each.join(","));
    let (_, body, _, peak) = call("GET", "/v1/traces/big", "");
    assert!(body == expected.as_bytes(), "the bytes of the answer");
    // With all spans kept until the body is whole, the peak was 2.48 times the body; now 1.83 (bytes asked for).
    println!("GET /v1/traces/big: peak {peak} bytes for a body of {}", body.len());
    let mut wrong = Vec::new();
    if peak > body.len() * 21 / 10 {
        wrong.push(format!("GET /v1/traces/big: a peak of {peak} bytes, a body of {}", body.len()));
    }

    let list = r#"{"limit": 1000}"#;
    for (method, path, body) in [
        ("GET", "/v1/traces/big", ""),
        ("GET", "/v1/traces/big/spans?limit=1000", ""),
        ("GET", "/v1/sessions/many", ""),
        ("POST", "/v1/search", list),
        ("POST", "/v1/traces/find", list),
        ("POST", "/v1/sessions/find", list),
    ] {
        call(method, path, body); // the first call also makes what stays (the router, a thread)
        let (status, answer, here, _) = call(method, path, body);
        println!("{method} {path}: {here} bytes on the thread of the runtime, a body of {}", answer.len());
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(answer.len() >= 4 * SMALL && answer.ends_with(b"}\n"), "{path}: {} bytes", answer.len());
        if here > SMALL {
            wrong.push(format!("{method} {path}: {here} bytes on the thread of the runtime, a body of {}", answer.len()));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    let (status, answer, ..) = call("GET", "/v1/traces/none", "");
    assert_eq!((status, &answer[..]), (StatusCode::NOT_FOUND, &b"{\"error\":\"no spans with this trace id\"}\n"[..]));
}
