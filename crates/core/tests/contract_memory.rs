//! The evidence of a contract with `forEach` stays in its bound: each anchor of a PASS can name every span of the trace,
//! so the answers of 200 anchors over 2,000 spans are 400,000 ids. A check keeps none of them, and a verify stops at
//! `LimitHit::EvidenceBytes` with little more than that bound in memory. The allocator counts what the thread of the test
//! holds; one test in this file.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use magpiedb::*;
use serde_json::json;

struct Counting;
thread_local!(static HELD: Cell<(i64, i64)> = const { Cell::new((0, 0)) }); // now, the most

fn add(n: i64) {
    let _ = HELD.try_with(|h| {
        let now = h.get().0 + n;
        h.set((now, h.get().1.max(now)));
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        add(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What `f` gives, and the most bytes it held at one time.
fn peak<T>(f: impl FnOnce() -> T) -> (T, i64) {
    let start = HELD.get().0;
    HELD.set((start, start));
    let out = f();
    (out, HELD.get().1 - start)
}

#[test]
fn the_evidence_of_many_anchors_is_not_kept() {
    let dir = std::env::temp_dir().join(format!("magpie-contract-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let st = Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let mut spans = Vec::new();
    let mut span = |id: String, name: &str, at: i64| {
        let mut s = Span::new("t", id, "tool_call", at);
        s.name = name.into();
        spans.push(s);
    };
    (0..200).for_each(|i| span(format!("request-{i:08}"), "request", 1_000));
    (0..2_000).for_each(|i| span(format!("response{i:08}"), "response", 2_000 + i));
    st.write(spans).unwrap();
    st.commit().unwrap();
    let contract = json!({
        "version": 1, "scope": {}, "minTraces": 1, "mode": "require",
        "forEach": {"as": "request", "span": {"name": "request"}},
        "predicate": {"steps": [{"span": {"name": "response"}, "count": {"min": 1}}]},
    });
    let check: Contract = read_contract(contract.to_string().as_bytes()).unwrap();
    st.check_contract(&check).unwrap(); // warm
    let (r, most) = peak(|| st.check_contract(&check).unwrap());
    assert_eq!((r.verdict, r.passed_traces, r.truncated), (Verdict::Pass, 1, false), "{r:?}");
    assert!(most < 4 << 20, "a check held {most} bytes");
    let verify: VerifyQuery = read_verify(json!({"contract": contract, "knownFailures": [], "knownSuccesses": ["t"]}).to_string().as_bytes()).unwrap();
    let (v, most) = peak(|| st.verify_contract(&verify).unwrap());
    assert_eq!((v.verdict, v.check.limit_hit), (Verdict::Unknown, Some(LimitHit::EvidenceBytes)), "{v:?}");
    assert!(most < 24 << 20, "a verify held {most} bytes");
    st.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
