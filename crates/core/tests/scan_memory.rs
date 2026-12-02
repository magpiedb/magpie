//! What one batch of the scan search holds in memory (ANU-72 change 3b-1; docs/DESIGN-PIECES.md 6.7 point 5: "Gate
//! 3b-1 measures the bytes of batches of the same text size and of different kinds ... and writes them down; a
//! result that is too large makes the batch size smaller, it does not change the rule"). No number of the rule
//! comes from here: the rule is one batch at a time for a store.
//!
//! An allocator of its own counts the bytes in use (so the file has one test, and runs alone): the peak during one
//! count of a text condition that the scan answers in one batch, minus the bytes in use before it. That holds the
//! small index of the batch and its texts, the resolver of owners, the stored blocks read, today's query: all
//! that one count of one segment allocates. A count, not the memory of the process (no stack, no mapped file, no
//! slack of the allocator).
//!
//! `SCAN_MEMORY_OUT=<file> cargo test --release -p magpiedb --test scan_memory -- --ignored --nocapture`

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::testing::{HandPiece, HandText};
use magpiedb::*;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if new > l.size() {
            PEAK.fetch_max(LIVE.fetch_add(new - l.size(), Relaxed) + new - l.size(), Relaxed);
        } else {
            LIVE.fetch_sub(l.size() - new, Relaxed);
        }
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// One kind: its spans with the layouts of their inputs, and a query that the scan answers.
struct Kind {
    name: &'static str,
    spans: Vec<(Span, HandText)>,
    query: Text,
}

fn span(id: String, at: i64, first: u64, pieces: &[(Option<u64>, String)]) -> (Span, HandText) {
    let mut s = Span::new("t", id, "model_generation", at);
    let mut layout = HandText { first, pieces: Vec::new() };
    for (to, text) in pieces {
        s.input.push_str(text);
        layout.pieces.push(match to {
            None => HandPiece::Own(text.len()),
            Some(n) => HandPiece::Pointer(*n, text.len()),
        });
    }
    (s, layout)
}

/// `n` texts of about `bytes` bytes each: a pointer to the piece of one owner, then a piece of its own made by `own`.
fn kind(name: &'static str, n: usize, bytes: usize, owner: String, own: impl Fn(usize, usize) -> String, query: Text) -> Kind {
    let mut spans = vec![span("owner".into(), 0, 1, &[(None, owner.clone())])];
    for i in 0..n {
        spans.push(span(format!("s{i}"), 1 + i as i64, 10 + i as u64, &[(Some(1), owner.clone()), (None, own(i, bytes - owner.len()))]));
    }
    Kind { name, spans, query }
}

/// Repeats `unit(k)` for k = 0, 1, .. until the text has about `bytes` bytes (cut at a char boundary, ends with a space).
fn fill(bytes: usize, unit: impl Fn(usize) -> String) -> String {
    let mut t = String::new();
    let mut k = 0;
    while t.len() < bytes {
        t.push_str(&unit(k));
        k += 1;
    }
    let mut cut = bytes.min(t.len()) - 1;
    while !t.is_char_boundary(cut) {
        cut -= 1;
    }
    t.truncate(cut);
    t + " "
}

#[test]
#[ignore]
fn the_bytes_of_one_scan_batch_by_kind_of_text() {
    let han = "人人生而自由在尊嚴和權利上一律平等他們賦有理性和良心並應以兄弟關係的精神相對待";
    let kinds = vec![
        kind("few words, many times", 40, 100_000, fill(1_000, |_| "alpha beta gamma delta ".into()), |_, b| fill(b, |_| "alpha beta gamma delta ".into()), Text::phrase("delta alpha beta")),
        kind("many different words", 40, 100_000, fill(1_000, |k| format!("own{k}x ")), |i, b| fill(b, |k| format!("w{i}x{k}y ")), Text::phrase("w7x100y w7x101y")),
        kind("Han", 40, 100_000, fill(1_000, |k| han.chars().nth(k % 38).unwrap().to_string()), |i, b| fill(b, |k| han.chars().nth((k * 7 + i) % 38).unwrap().to_string()), Text::phrase("生而自由")),
        kind("escape variants", 40, 100_000, fill(1_000, |k| format!(r#""k{k}":"x\nRefund{k} y\tTab{k}" "#)), |i, b| fill(b, |k| format!(r#""k{i}_{k}":"x\nRefund{k} y\tTab{i}" "#)), Text::phrase(r"x\nRefund7 y")),
        kind("one text over the batch size (6 MB)", 1, 6_000_000, fill(1_000, |k| format!("own{k}x ")), |_, b| fill(b, |k| format!("big{k}z ")), Text::phrase("big100z big101z")),
    ];
    let mut large = Kind { name: "a large map: 5,000 owners in the trace and hour, 20 texts of 200 pointers", spans: Vec::new(), query: Text::phrase("piece4949 of the") };
    for i in 0..5_000u64 {
        large.spans.push(span(format!("owner{i}"), i as i64, 1 + i, &[(None, format!("piece{i} of the trace with many owners and a few more words "))]));
    }
    for k in 0..20u64 {
        let pieces: Vec<(Option<u64>, String)> = (0..200u64).map(|j| (k * 250 + j) % 5_000).map(|o| (Some(1 + o), format!("piece{o} of the trace with many owners and a few more words "))).collect();
        large.spans.push(span(format!("p{k}"), 10_000 + k as i64, 100_000 + k, &pieces));
    }
    let mut out = Vec::new();
    for k in kinds.into_iter().chain([large]) {
        let d = std::env::temp_dir().join(format!("magpie-scan-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        testing::CUT_TEXTS.set(false);
        let st = Store::open(&d, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        testing::BY_HAND.with_borrow_mut(|m| {
            for (s, l) in &k.spans {
                m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(l.clone()), None]);
            }
        });
        let text_bytes: usize = k.spans.iter().filter(|(_, l)| l.pieces.iter().any(|p| matches!(p, HandPiece::Pointer(..)))).map(|(s, _)| s.input.len()).sum();
        st.write(k.spans.into_iter().map(|(s, _)| s)).unwrap();
        st.commit().unwrap();
        assert_eq!(st.segments().unwrap().iter().filter(|s| s.index == "spans").count(), 1, "{}: one segment", k.name);
        let f = Filter { text: Some(k.query.clone()), ..Default::default() };
        st.count(&f).unwrap(); // the first one opens what Tantivy keeps for the segment
        testing::scan_batches(&st);
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let found = st.count(&f).unwrap();
        let peak = PEAK.load(Relaxed) - before;
        let batches = testing::scan_batches(&st);
        assert!(found > 0, "{}: the query finds the texts", k.name);
        println!("{}: {} text bytes with a pointer, batches [bytes, texts] {batches:?}, peak {peak} bytes over the bytes in use before", k.name, text_bytes);
        out.push(serde_json::json!({"kind": k.name, "text_bytes_with_a_pointer": text_bytes, "batches_bytes_texts": batches, "found": found,
            "peak_bytes_in_use_during_the_count_over_before": peak, "peak_over_the_text_bytes_of_the_largest_batch": peak as f64 / batches.iter().map(|b| b[0]).max().unwrap_or(1) as f64}));
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
    let result = serde_json::json!({
        "what": "The bytes that one count of a text condition allocates while the scan search answers it in one batch (or, for a text over the batch size, a batch of that text alone), by kind of text (ANU-72 change 3b-1, design 6.7 point 5). Counted by an allocator of the test (crates/core/tests/scan_memory.rs): the peak of the bytes in use during the count, minus the bytes in use before it. Written down, not a bound. No times.",
        "limits": "One machine, one run. The count includes all that the count of one segment allocates: today's query, the stored blocks read, the resolver of owners, the small index and the texts of the batch. Not the memory of the process: no stack, no mapped file, no slack of the allocator. The batch size is 4 MiB (scan::BATCH_BYTES). Texts laid out by hand (testing::BY_HAND): each text a pointer to a piece of one owner, then a piece of its own, made-up words.",
        "kinds": out,
    });
    if let Ok(path) = std::env::var("SCAN_MEMORY_OUT") {
        std::fs::write(path, serde_json::to_string_pretty(&result).unwrap() + "\n").unwrap();
    }
}
