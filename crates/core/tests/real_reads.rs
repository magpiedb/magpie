//! Not a test: what reads of a store with pointers cost, on a real store (ANU-72 change 3b-2; D157). Counts and
//! bytes, never a time, never a text.
//!
//! `READS_STORE=<store with pieces> READS_OUT=<file> cargo test --release -p magpiedb --test real_reads -- --ignored --nocapture`
//!
//! The store is opened read-only. For it:
//! - `get_span` of up to 1,000 spans with a pointer and 1,000 with none (spread over the store): the stored documents
//!   read for each (`testing::DOC_READS`), the blocks of the doc store they are in and their bytes before
//!   compression (by the block rule of a fresh write with blocks of 1 MiB), and the owner documents asked for and
//!   read (`testing::owner_counts`);
//! - pages of 50 rows of `search_query` with previews of 200 and of 1,000 characters (the first 20 pages): the
//!   stored documents read for each page;
//! - the scan search (D157): text conditions on words of the words fields (W: words that only pointer pieces of a
//!   span have, so the spans with them are candidates of the scan), at three ranks by document count, as `words`,
//!   `prefix` and `contains`, and a phrase of two words of a span with a pointer. For each: the peak of the bytes
//!   in use while one `count` runs, above the bytes in use before it (an allocator of its own counts them: this
//!   file has one test), the spans and the text bytes the scan read, its batches. The query is a word of the data
//!   set: only its kind and its length go into the file (no hash: a hash of one word can be found again by trying
//!   words).
//!
//! A count, not the memory of the process: no stack, no mapped file, no slack of the allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::*;
use serde_json::{json, Value};
use tantivy::schema::Value as _;
use tantivy::{DocSet, TantivyDocument, TERMINATED};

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

/// [n, mean, p50, p99, max] of a list of counts.
fn stats(mut v: Vec<u64>) -> Value {
    if v.is_empty() {
        return json!({"n": 0});
    }
    v.sort_unstable();
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    json!({"n": v.len(), "mean": v.iter().sum::<u64>() as f64 / v.len() as f64, "p50": at(0.5), "p99": at(0.99), "max": v[v.len() - 1]})
}

/// The stored documents that `f` reads on this thread: (segment, document) of each read.
fn doc_reads<T>(f: impl FnOnce() -> T) -> (T, Vec<(u32, u32)>) {
    testing::DOC_READS.with_borrow_mut(|r| *r = Some(Vec::new()));
    let out = f();
    let reads = testing::DOC_READS.with_borrow_mut(|r| r.take().unwrap_or_default());
    (out, reads)
}

/// The blocks of the documents of one segment by Tantivy's rule for a fresh write (`disk.rs` `blocks_of`): for each
/// document its block, and the bytes of each block before compression. A merge that stacks the blocks of its source
/// segments keeps their places: the blocks on disk can differ (as in F67).
fn blocks_of(doc_bytes: &[usize], block_bytes: usize) -> (Vec<usize>, Vec<u64>) {
    let (mut of, mut sizes) = (Vec::with_capacity(doc_bytes.len()), Vec::new());
    let (mut bytes, mut docs) = (0usize, 0usize);
    for b in doc_bytes {
        of.push(sizes.len());
        (bytes, docs) = (bytes + b, docs + 1);
        if bytes + docs * 8 > block_bytes {
            sizes.push((bytes + docs * 4 + 4) as u64);
            (bytes, docs) = (0, 0);
        }
    }
    if docs > 0 {
        sizes.push((bytes + docs * 4 + 4) as u64);
    }
    (of, sizes)
}

#[test]
#[ignore]
fn reads() -> Result<()> {
    let dir = std::env::var("READS_STORE").expect("READS_STORE=<store folder>");
    let out = std::env::var("READS_OUT").expect("READS_OUT=<file>");
    let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
    let index = magpiedb::internals::open_index(&dir).unwrap();
    let schema = index.schema();
    let field = |n: &str| schema.get_field(n).unwrap();
    let (r_piece, trace_id, span_id) = (field("r_piece"), field("trace_id"), field("span_id"));
    let searcher = index.reader().unwrap().searcher();
    // The blocks of each segment (the store was loaded with blocks of 1 MiB, zstd9-b1048576), and what a list of
    // reads unpacks: [the blocks it touches, each once; their bytes before compression].
    let blocks: Vec<(Vec<usize>, Vec<u64>)> = searcher
        .segment_readers()
        .iter()
        .map(|seg| {
            let store = seg.get_store_reader(2).unwrap();
            let sizes: Vec<usize> = (0..seg.max_doc()).map(|d| store.get_document_bytes(d).unwrap().len()).collect();
            blocks_of(&sizes, 1 << 20)
        })
        .collect();
    let unpacked = |reads: &[(u32, u32)]| -> [u64; 2] {
        let mut seen: std::collections::BTreeSet<(u32, usize)> = std::collections::BTreeSet::new();
        for &(seg, doc) in reads {
            seen.insert((seg, blocks[seg as usize].0[doc as usize]));
        }
        [seen.len() as u64, seen.iter().map(|&(seg, b)| blocks[seg as usize].1[b]).sum()]
    };

    // The live documents with a pointer (a term in `r_piece`) and those with none, by (segment, doc).
    let (mut pointed, mut plain) = (Vec::new(), Vec::new());
    let mut live = 0u64;
    for (ord, seg) in searcher.segment_readers().iter().enumerate() {
        let alive = seg.alive_bitset();
        let mut has = vec![false; seg.max_doc() as usize];
        let inv = seg.inverted_index(r_piece).unwrap();
        let mut terms = inv.terms().stream().unwrap();
        while terms.advance() {
            let mut list = inv.read_postings_from_terminfo(terms.value(), tantivy::schema::IndexRecordOption::Basic).unwrap();
            while list.doc() != TERMINATED {
                has[list.doc() as usize] = true;
                list.advance();
            }
        }
        for doc in 0..seg.max_doc() {
            if alive.is_none_or(|a| a.is_alive(doc)) {
                live += 1;
                if has[doc as usize] { pointed.push((ord, doc)) } else { plain.push((ord, doc)) }
            }
        }
    }
    let ids = |list: &[(usize, u32)], n: usize| -> Vec<(String, String)> {
        let step = (list.len() / n.max(1)).max(1);
        list.iter()
            .step_by(step)
            .take(n)
            .map(|&(ord, doc)| {
                let d: TantivyDocument = searcher.doc(tantivy::DocAddress::new(ord as u32, doc)).unwrap();
                let get = |f| d.get_first(f).and_then(|v| v.as_str()).unwrap_or_default().to_string();
                (get(trace_id), get(span_id))
            })
            .collect()
    };

    // get_span.
    let mut get_span = serde_json::Map::new();
    for (name, list) in [("with_a_pointer", &pointed), ("with_no_pointer", &plain)] {
        let (mut docs, mut asked, mut read, mut bytes, mut blk, mut mb) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (t, s) in ids(list, 1000) {
            let before = testing::owner_counts(&st);
            let (span, n) = doc_reads(|| st.get_span(&t, &s));
            let span = span?.expect("a live span");
            let after = testing::owner_counts(&st);
            let [b, by] = unpacked(&n);
            (blk.push(b), mb.push(by));
            docs.push(n.len() as u64);
            asked.push(after[2] - before[2]);
            read.push(after[3] - before[3]);
            bytes.push((span.input.len() + span.output.len()) as u64);
        }
        get_span.insert(name.into(), json!({"stored_documents_read": stats(docs), "owner_documents_asked": stats(asked), "owner_documents_read": stats(read), "text_bytes": stats(bytes), "blocks_unpacked": stats(blk), "bytes_unpacked": stats(mb)}));
    }

    // Pages of 50 rows with previews.
    let mut pages = serde_json::Map::new();
    for chars in [200usize, 1000] {
        let (mut docs, mut owners, mut blk, mut mb) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut cursor = None;
        for _ in 0..20 {
            let before = testing::owner_counts(&st);
            let (page, n) = doc_reads(|| st.search_query(&SearchQuery { limit: 50, preview_chars: Some(chars), cursor: cursor.clone(), ..Default::default() }));
            let page = page?;
            let [b, by] = unpacked(&n);
            (blk.push(b), mb.push(by));
            docs.push(n.len() as u64);
            owners.push(testing::owner_counts(&st)[3] - before[3]);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        pages.insert(format!("previews_of_{chars}_chars"), json!({"stored_documents_read_per_page": stats(docs), "owner_documents_read_per_page": stats(owners), "blocks_unpacked_per_page": stats(blk), "bytes_unpacked_per_page": stats(mb)}));
    }

    // The scan search: words of W at three ranks by document count, and a phrase of a span with a pointer.
    let mut words: Vec<(u32, String)> = Vec::new();
    for seg in searcher.segment_readers() {
        for name in ["w_in", "w_out"] {
            let inv = seg.inverted_index(field(name)).unwrap();
            let mut terms = inv.terms().stream().unwrap();
            while terms.advance() {
                let w = String::from_utf8_lossy(terms.key()).to_string();
                if w.chars().count() >= 4 && w.chars().all(char::is_alphanumeric) {
                    words.push((terms.value().doc_freq, w));
                }
            }
        }
    }
    words.sort_unstable_by(|a, b| b.cmp(a));
    words.dedup_by(|a, b| a.1 == b.1);
    let mut queries: Vec<(String, Text)> = Vec::new();
    for (rank, q) in [("most", 0.0), ("median", 0.5), ("rare", 0.99)] {
        if let Some((_, w)) = words.get(((words.len().max(1) - 1) as f64 * q) as usize) {
            let chars: Vec<char> = w.chars().collect();
            queries.push((format!("words, W word of {rank} spans"), Text::words(w)));
            queries.push((format!("prefix, W word of {rank} spans less its last char"), Text::prefix(chars[..chars.len() - 1].iter().collect::<String>())));
            queries.push((format!("contains, W word of {rank} spans less its first and last char"), Text::contains(chars[1..chars.len() - 1].iter().collect::<String>())));
        }
    }
    if let Some((t, s)) = ids(&pointed, 1).first() {
        let span = st.get_span(t, s)?.expect("live");
        let ws: Vec<&str> = span.input.split_whitespace().filter(|w| w.len() >= 3 && w.chars().all(char::is_alphanumeric)).collect();
        if let Some(pair) = ws.windows(2).nth(ws.len() / 2) {
            queries.push(("phrase, two words of a span with a pointer".into(), Text::phrase(format!("{} {}", pair[0], pair[1]))));
        }
    }
    let _ = testing::scan_batches(&st); // starts the list of batches
    let mut scans = Vec::new();
    for (what, q) in queries {
        let shown = match &q {
            Text::Words(s) | Text::Phrase(s) | Text::Contains(s) | Text::Prefix(s) => s.clone(),
        };
        let before = testing::scan_read(&st);
        let base = LIVE.load(Relaxed);
        PEAK.store(base, Relaxed);
        let n = st.count(&Filter { text: Some(q), ..Default::default() })?;
        let peak = PEAK.load(Relaxed) - base;
        let after = testing::scan_read(&st);
        let batches = testing::scan_batches(&st);
        scans.push(json!({
            "query": what, "chars": shown.chars().count(), "spans_found": n,
            "peak_bytes_above_before": peak, "peak_mb": peak as f64 / 1_048_576.0,
            "scan_spans_read": after[0] - before[0], "scan_text_bytes_read": after[1] - before[1],
            "batches": batches.len(), "largest_batch_text_bytes": batches.iter().map(|b| b[0]).max().unwrap_or(0),
            "largest_batch_texts": batches.iter().map(|b| b[1]).max().unwrap_or(0),
        }));
    }
    let v = json!({
        "store_live_spans": live, "spans_with_a_pointer": pointed.len(), "spans_with_no_pointer": plain.len(),
        "w_words": words.len(), "get_span": get_span, "pages_of_50": pages, "scan": scans,
        "note": "counts and bytes; no text of the data set (a query by its kind and length only); one count at a time on a read-only store",
    });
    std::fs::write(&out, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&v).unwrap());
    st.close()?;
    Ok(())
}
