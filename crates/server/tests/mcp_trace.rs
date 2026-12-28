//! `get_trace` of MCP reads the stored spans of its page together (`magpiedb::internals::map_spans`): the answer is
//! the one of `Store::get_span` for each row, and a block of the doc store is unpacked once, not once for each span.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpie_server::Server;
use magpiedb::{testing, Durability, Options, Span, Store, TraceSpansQuery};
use serde_json::{json, Value};
use tower::ServiceExt;

/// The size of a block (`Options::docstore_block_bytes`, the default).
const BLOCK: usize = 1 << 20;

/// Counts allocations of a block (bytes: alignment 1; no text of these tests is near its size), and the most bytes
/// at one time, on every thread: a tool runs on a thread of tokio.
struct Counting;
static ON: AtomicBool = AtomicBool::new(false);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
/// One test at a time: the counts are of the process.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn change(new: Option<(usize, usize)>, by: isize) {
    if ON.load(SeqCst) {
        BLOCKS.fetch_add(usize::from(new.is_some_and(|(align, size)| align == 1 && size >= BLOCK / 2)), SeqCst);
        PEAK.fetch_max(LIVE.fetch_add(by, SeqCst) + by, SeqCst);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        change(Some((layout.align(), layout.size())), layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        change(None, -(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static A: Counting = Counting;

const T0: i64 = 1_700_000_000_000;

/// The next number of a made-up row (xorshift), below `n`.
fn below(x: &mut u64, n: u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x % n
}

fn text(x: &mut u64, words: u64) -> String {
    (0..words).map(|_| format!("w{} ", below(x, 100_000))).collect()
}

fn open(dir: &std::path::Path, pieces: bool, block: usize) -> Arc<Store> {
    let opts = Options { durability: Durability::None, commit_interval: None, docstore_block_bytes: block, pieces, ..Options::default() };
    Arc::new(Store::open(dir, opts).unwrap())
}

/// The answer of `get_trace`.
async fn get_trace(app: &Router, args: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_trace", "arguments": args}});
    let req = Request::builder().method("POST").uri("/mcp").header("content-type", "application/json").header("accept", "application/json, text/event-stream").header("mcp-protocol-version", "2025-06-18");
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let v: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(v["result"]["isError"], false, "{v}");
    serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// The page as it was made before: `get_span` for each row.
fn by_get_span(st: &Store, trace: &str, limit: usize, cursor: Option<String>, chars: usize) -> (Vec<Value>, Option<String>) {
    let page = st.trace_spans(&TraceSpansQuery { trace_id: trace.into(), limit, cursor }).unwrap();
    let rows = page.spans.iter().map(|light| {
        let mut row = serde_json::to_value(light).unwrap();
        if let Some(full) = st.get_span(trace, &light.span_id).unwrap() {
            row["status"] = serde_json::to_value(&full.status).unwrap();
            (row["input"], row["output"]) = (cut(&full.input, chars).into(), cut(&full.output, chars).into());
            if let Some(e) = &full.error {
                row["error"] = cut(e, chars).into();
            }
        }
        row
    });
    (rows.collect(), page.next_cursor)
}

/// The first `n` characters, and the mark of a cut text.
fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((at, _)) => format!("{}…[cut: {} more characters]", &s[..at], s[at..].chars().count()),
        None => s.into(),
    }
}

#[tokio::test]
async fn a_page_is_the_page_of_get_span_for_each_row() {
    let _one = ONE.lock().await;
    // What the cases had, so that none passes by an empty case: a second page, more than 3 segments, a row whose stored
    // span is another copy's, copies with one start, owners of pieces read.
    let mut had = [0u64; 5];
    for seed in 1..=16u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let dir = tempfile::tempdir().unwrap();
        let st = open(dir.path(), seed % 2 == 0, [16_384, BLOCK][(seed / 2 % 2) as usize]);
        let app = Server::new(st.clone(), 16 << 20).with_mcp().http();
        let shared: Vec<String> = (0..4).map(|_| text(&mut x, 900)).collect();
        let ids = 15 + below(&mut x, 60);
        for batch in 0..2 + below(&mut x, 10) {
            let mut spans = Vec::new();
            for _ in 0..1 + below(&mut x, 40) {
                let id = below(&mut x, ids);
                let mut s = Span::new(["a", "a", "b"][below(&mut x, 3) as usize], format!("s{id}"), "tool_call", T0 + (id * 10 + below(&mut x, 3) * 400) as i64);
                s.name = format!("n{}", below(&mut x, 3));
                s.parent_span_id = (id > 0).then(|| format!("s{}", id / 3));
                s.input = match below(&mut x, 3) {
                    0 => text(&mut x, 3) + &shared[below(&mut x, 4) as usize],
                    1 => shared[below(&mut x, 4) as usize].clone() + &text(&mut x, 5),
                    _ => text(&mut x, 40),
                };
                s.output = if below(&mut x, 4) == 0 { shared[below(&mut x, 4) as usize].clone() } else { text(&mut x, 8) };
                s.error = (below(&mut x, 5) == 0).then(|| text(&mut x, 30));
                spans.push(s);
            }
            if batch == 4 {
                st.delete_trace("b").unwrap();
            }
            st.write(spans).unwrap();
            st.commit().unwrap();
        }
        for trace in ["a", "b"] {
            // 5,000 characters: whole texts, with few rows (an answer has at most 40,000 characters).
            for (limit, chars) in [(7, 60), (2, 5_000), (50, 0)] {
                let mut cursor: Option<String> = None;
                loop {
                    let (rows, next) = by_get_span(&st, trace, limit, cursor.clone(), chars);
                    let v = get_trace(&app, json!({"traceId": trace, "limit": limit, "textChars": chars, "cursor": cursor})).await;
                    assert_eq!(v["spans"].to_string(), Value::from(rows.clone()).to_string(), "seed {seed}, {trace}, {limit} rows, {chars} characters");
                    assert_eq!(v["nextCursor"], json!(next));
                    had[0] += u64::from(cursor.is_some());
                    for r in &rows {
                        let id = r["spanId"].as_str().unwrap();
                        let got = st.get_span(trace, id).unwrap().unwrap();
                        had[2] += u64::from(r["startedAt"] != json!(got.started_at));
                    }
                    cursor = next;
                    if cursor.is_none() {
                        break;
                    }
                }
            }
            let all = st.get_trace(trace).unwrap();
            had[3] += all.iter().filter(|s| all.iter().filter(|o| (&o.span_id, o.started_at) == (&s.span_id, s.started_at)).count() > 1).count() as u64;
        }
        had[1] += u64::from(st.segment_count() > 3);
        had[4] += testing::owner_counts(&st)[3];
    }
    println!("second pages, many segments, another copy, copies with one start, owners read: {had:?}");
    assert!(had.iter().all(|n| *n > 0), "a case that never came: {had:?}");
}

/// (blocks unpacked, the most bytes at one time) of one page of 50 rows: the first page of a store that was just opened,
/// and the same page again (the store keeps up to 32 MiB of the blocks that its reads unpacked, D721). And the owners
/// that the first page read.
async fn work(dir: &std::path::Path) -> ([(usize, isize); 2], u64) {
    let st = Arc::new(Store::open(dir, Options { read_only: true, ..Options::default() }).unwrap());
    let app = Server::new(st.clone(), 16 << 20).with_mcp().http();
    let args = json!({"traceId": "a", "limit": 50, "textChars": 20});
    let (mut got, mut owners) = ([(0, 0); 2], 0);
    for (i, work) in got.iter_mut().enumerate() {
        (BLOCKS.store(0, SeqCst), LIVE.store(0, SeqCst), PEAK.store(0, SeqCst));
        ON.store(true, SeqCst);
        let v = get_trace(&app, args.clone()).await;
        ON.store(false, SeqCst);
        assert_eq!(v["spans"].as_array().unwrap().len(), 50);
        *work = (BLOCKS.load(SeqCst), PEAK.load(SeqCst));
        println!("{} blocks unpacked, {} bytes at the most", work.0, work.1);
        if i == 0 {
            owners = testing::owner_counts(&st)[3];
        }
    }
    (got, owners)
}

#[tokio::test]
async fn a_page_unpacks_each_block_once_and_holds_few() {
    let _one = ONE.lock().await;
    let mut x = 7;
    let mut span = |i: u64, n: u64| {
        let mut s = Span::new("a", format!("s{i:03}"), "tool_call", T0 + i as i64);
        s.parent_span_id = (i > 0).then(|| "s000".into());
        s.input = text(&mut x, n);
        s
    };
    // 60 spans of 14 KB: one block, for the parents (`trace_spans`) and for the texts; before: 1 + 50.
    let dir = tempfile::tempdir().unwrap();
    let st = open(dir.path(), false, BLOCK);
    st.write((0..60).map(|i| span(i, 2_000))).unwrap();
    st.commit().unwrap();
    let ([(blocks, _), again], _) = work(dir.path()).await;
    assert_eq!((blocks, again.0), (1, 0), "blocks unpacked for 50 spans of one block, and for the same page again");

    // Pieces, 7 segments: the owner of a text is in the first, and in each a block for its own spans. Not 8: a merge of
    // the store that is open here unpacks blocks too, and the counts are of the process.
    let dir = tempfile::tempdir().unwrap();
    let st = open(dir.path(), true, BLOCK);
    let again: Vec<String> = (0..8).map(|k| span(k, 6_000).input).collect();
    for c in 0..7u64 {
        let rows = (0..8u64).map(|k| {
            let mut s = span(c * 8 + k, 11_000);
            s.input = again[((c + k) % 8) as usize].clone() + &s.input;
            s
        });
        st.write(rows.collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
    }
    let ([(blocks, peak), again], owners) = work(dir.path()).await;
    assert!(owners > 0, "no owner read: the case asks nothing");
    // 8 spans in each segment: the 50 rows are in 7 of them, and so are their owners.
    assert_eq!((blocks, again.0), (7, 0), "blocks unpacked, and for the same page again");
    assert!(peak < 24 * BLOCK as isize, "{peak} bytes at one time");
}
