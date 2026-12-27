//! What the reads of stored text cost, as COUNTS (F198): instructions of the process, blocks of the document store
//! unpacked, bytes asked from the allocator. No times. macOS only (the instruction counter).
//!
//!   cargo build --release -p magpie-bench --example reads
//!   reads <data dir> <store>              one JSON line for each read; `answer` is a hash of what the read gave
//!   reads <data dir> <store> cold         what each read asks from a bucket when nothing of it is in the cache: the
//!                                         ranged requests and their bytes, by the rule of the reader of crates/s3
//!                                         (`READS_BLOCK_KB`: another block than its 256 KB)
//!
//! Compare two stores of one data set (pieces off and on), or two builds on one store: the answers must be equal.
//! The lines hold counts and hashes only, no text of the data set.
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};

use magpiedb::*;
use serde_json::{json, Value};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::HasLen;

struct Counting;
static ASKED: AtomicU64 = AtomicU64::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.fetch_add(l.size() as u64, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.fetch_add(n as u64, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

#[cfg(target_os = "macos")]
fn instructions() -> u64 {
    // SAFETY: a zeroed v4 is valid, and the flavor names a v4.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    assert_eq!(ok, 0);
    info.ri_instructions
}
#[cfg(not(target_os = "macos"))]
fn instructions() -> u64 {
    0
}

fn now() -> [u64; 5] {
    let unpacked = |i: usize| tantivy::store::UNPACKED[i].load(Relaxed);
    [instructions(), unpacked(0), unpacked(1), unpacked(2), ASKED.load(Relaxed)]
}

fn hash(s: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// `f` once cold, then warm: the counts of one warm call (the mean of `n`, n so that they are over 200 M
/// instructions, at most 400).
fn row(name: &str, calls: usize, mut f: impl FnMut() -> Result<u64>) -> Result<()> {
    // For a profiler: `READS_LOOP=<a part of the name>` runs this read again and again.
    while std::env::var("READS_LOOP").is_ok_and(|part| name.contains(&part)) {
        f()?;
    }
    let a = now();
    let answer = f()?;
    let b = now();
    let cold: Vec<u64> = (0..5).map(|i| b[i] - a[i]).collect();
    f()?;
    let n = (200_000_000 / cold[0].max(1)).clamp(3, 400);
    let a = now();
    for _ in 0..n {
        assert_eq!(std::hint::black_box(f()?), answer, "{name}: another answer");
    }
    let b = now();
    let per = |i: usize| (b[i] - a[i]) as f64 / n as f64;
    println!("{}", json!({"read": name, "calls": calls, "answer": format!("{answer:016x}"), "instructions": per(0).round(), "blocks": per(1), "block_bytes": per(2).round(), "packed_bytes": per(3).round(), "asked_bytes": per(4).round(),
        "cold": {"instructions": cold[0], "blocks": cold[1], "block_bytes": cold[2], "packed_bytes": cold[3], "asked_bytes": cold[4]}}));
    Ok(())
}

/// Cheap to make, so that it does not hide the read: the lengths, and the ends of each text.
fn of_text(h: &mut DefaultHasher, t: &str) {
    let b = t.as_bytes();
    b.len().hash(h);
    b[..b.len().min(64)].hash(h);
    b[b.len().saturating_sub(64)..].hash(h);
    b[(b.len() / 2)..(b.len() / 2 + 64).min(b.len())].hash(h);
}

fn of_span(h: &mut DefaultHasher, s: &Span) {
    (&s.span_id, s.started_at, s.input_tokens, &s.error).hash(h);
    of_text(h, &s.input);
    of_text(h, &s.output);
}

/// A folder that is read as `magpie_s3::Reader` reads one (blocks of 256 KB, one request for each run of blocks that are
/// not in the cache), and only counts.
#[derive(Clone, Debug)]
struct Bucket {
    inner: tantivy::directory::MmapDirectory,
    sub: &'static str,
    seen: Arc<Mutex<Seen>>,
}

/// The blocks in the cache; the requests and their bytes, by the kind of the file.
#[derive(Debug, Default)]
struct Seen(HashSet<(String, usize)>, BTreeMap<String, [u64; 2]>);

#[derive(Debug)]
struct BucketFile(Arc<dyn FileHandle>, String, Bucket);

impl HasLen for BucketFile {
    fn len(&self) -> usize {
        self.0.len()
    }
}

impl FileHandle for BucketFile {
    fn read_bytes(&self, r: Range<usize>) -> std::io::Result<OwnedBytes> {
        static BLOCK: LazyLock<usize> = LazyLock::new(|| std::env::var("READS_BLOCK_KB").map_or(256, |kb| kb.parse().unwrap()) << 10);
        let block = *BLOCK;
        if !r.is_empty() {
            let (mut seen, mut open) = (self.2.seen.lock().unwrap(), false);
            for b in r.start / block..=(r.end - 1) / block {
                let missing = seen.0.insert((self.1.clone(), b));
                if missing {
                    let kind = self.1.rsplit_once('.').map_or("", |(_, kind)| kind);
                    let kind = seen.1.entry(format!("{}{kind}", self.2.sub)).or_default();
                    kind[0] += u64::from(!open);
                    kind[1] += ((b + 1) * block).min(self.0.len()) as u64 - (b * block) as u64;
                }
                open = missing;
            }
        }
        self.0.read_bytes(r)
    }
}

impl Directory for Bucket {
    fn get_file_handle(&self, path: &Path) -> std::result::Result<Arc<dyn FileHandle>, OpenReadError> {
        Ok(Arc::new(BucketFile(self.inner.get_file_handle(path)?, format!("{}{}", self.sub, path.display()), self.clone())))
    }
    fn atomic_read(&self, path: &Path) -> std::result::Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(path)
    }
    fn exists(&self, path: &Path) -> std::result::Result<bool, OpenReadError> {
        self.inner.exists(path)
    }
    fn delete(&self, _: &Path) -> std::result::Result<(), DeleteError> {
        unreachable!("read only")
    }
    fn open_write(&self, _: &Path) -> std::result::Result<WritePtr, OpenWriteError> {
        unreachable!("read only")
    }
    fn atomic_write(&self, _: &Path, _: &[u8]) -> std::io::Result<()> {
        unreachable!("read only")
    }
    fn sync_directory(&self) -> std::io::Result<()> {
        Ok(())
    }
    fn acquire_lock(&self, _: &Lock) -> std::result::Result<DirectoryLock, LockError> {
        Ok(DirectoryLock::from(Box::new(())))
    }
    fn watch(&self, _: WatchCallback) -> tantivy::Result<WatchHandle> {
        Ok(WatchHandle::empty())
    }
}

/// `f` on a store that was only opened: the requests and the bytes it asks from the bucket, the mean of `calls`.
fn cold(dir: &Path, name: &str, calls: usize, f: impl Fn(&Store, usize) -> Result<()>) -> Result<()> {
    let mut sum: BTreeMap<String, [u64; 2]> = BTreeMap::new();
    for i in 0..calls {
        let open = |p: &Path| tantivy::directory::MmapDirectory::open(p).map_err(std::io::Error::other);
        let spans = Bucket { inner: open(dir)?, sub: "", seen: Arc::default() };
        let traces = Bucket { inner: open(&dir.join("traces"))?, sub: "traces/", seen: spans.seen.clone() };
        let seen = spans.seen.clone();
        let st = Store::open_on(spans, traces)?;
        seen.lock().unwrap().1.clear();
        f(&st, i)?;
        for (kind, n) in std::mem::take(&mut seen.lock().unwrap().1) {
            let of = sum.entry(kind).or_default();
            (of[0], of[1]) = (of[0] + n[0], of[1] + n[1]);
        }
    }
    let mean = |n: u64| n as f64 / calls as f64;
    let kinds: BTreeMap<&String, Value> = sum.iter().map(|(kind, n)| (kind, json!([mean(n[0]), mean(n[1]).round()]))).collect();
    let all = sum.values().fold([0, 0], |a, n| [a[0] + n[0], a[1] + n[1]]);
    println!("{}", json!({"cold": name, "calls": calls, "requests": mean(all[0]), "bytes": mean(all[1]).round(), "kinds": kinds}));
    Ok(())
}

fn cold_reads(dir: &Path, traces: &[String], spans: &[(String, String)], filter: &Filter) -> Result<()> {
    cold(dir, "get_trace", traces.len(), |st, i| st.get_trace(&traces[i]).map(drop))?;
    let last: Vec<&(String, String)> = spans.iter().step_by(5).collect();
    cold(dir, "get_span of the last span of a trace", last.len(), |st, i| st.get_span(&last[i].0, &last[i].1).map(drop))?;
    for n in [None, Some(100), Some(2_000)] {
        let q = SearchQuery { filter: filter.clone(), sort: Sort::Newest, limit: 50, preview_chars: n, ..Default::default() };
        cold(dir, &format!("a page of 50 spans, previews of {n:?} characters"), 1, |st, _| st.search_query(&q).map(drop))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (data, dir) = (Path::new(&a[1]), Path::new(&a[2]));
    let truth: Value = serde_json::from_slice(&std::fs::read(data.join("truth.json"))?).map_err(std::io::Error::other)?;
    let st = Store::open(dir, Options { read_only: true, ..Default::default() })?;
    let traces: Vec<String> = truth["q4_traces"].as_array().unwrap().iter().map(|t| t["traceId"].as_str().unwrap().to_string()).collect();
    println!("{}", json!({"store": "open", "segments": st.segments()?.iter().map(|s| json!([s.index, s.docs, s.deleted_docs])).collect::<Vec<_>>()}));

    // The whole answers once, value by value.
    let mut h = DefaultHasher::new();
    for t in &traces {
        for s in st.get_trace(t)? {
            hash(serde_json::to_string(&s).unwrap().as_bytes()).hash(&mut h);
        }
    }
    println!("{}", json!({"read": "get_trace, every value of the 20 traces", "answer": format!("{:016x}", h.finish())}));

    row("get_trace of the 20 traces of Q4", traces.len(), || {
        let mut h = DefaultHasher::new();
        for t in &traces {
            st.get_trace(t)?.iter().for_each(|s| of_span(&mut h, s));
        }
        Ok(h.finish())
    })?;
    // One span at a time: the last 5 spans of each trace (the ones with the most before them).
    let spans: Vec<(String, String)> = traces.iter().map(|t| Ok(st.get_trace(t)?.iter().rev().take(5).map(|s| (t.clone(), s.span_id.clone())).collect::<Vec<_>>())).collect::<Result<Vec<_>>>()?.concat();
    // The word of Q22 (made data only), else a common one that is planted in the data set.
    let extra: Value = std::fs::read(data.join("truth-extra.json")).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    let word = extra["params"]["WORD"].as_str().or(truth["needles"]["COMMON"].as_str()).unwrap().to_string();
    let filter = Filter { text: Some(Text::words(&word)), ..Default::default() };
    if a.get(3).is_some_and(|x| x == "cold") {
        return cold_reads(dir, &traces, &spans, &filter);
    }
    row("get_span of the last 5 spans of each trace", spans.len(), || {
        let mut h = DefaultHasher::new();
        for (t, s) in &spans {
            of_span(&mut h, &st.get_span(t, s)?.unwrap());
        }
        Ok(h.finish())
    })?;
    row("the light list of a trace (viewer)", traces.len(), || {
        let mut h = DefaultHasher::new();
        for t in &traces {
            let page = st.trace_spans(&TraceSpansQuery { trace_id: t.clone(), limit: 200, cursor: None })?;
            page.spans.iter().for_each(|s| (&s.span_id, &s.parent_span_id).hash(&mut h));
        }
        Ok(h.finish())
    })?;
    row("the page of a trace for an agent (MCP get_trace, 20 spans, 1,000 characters)", traces.len(), || {
        let mut h = DefaultHasher::new();
        for t in &traces {
            let page = st.trace_spans(&TraceSpansQuery { trace_id: t.clone(), limit: 20, cursor: None })?;
            let ids: Vec<&str> = page.spans.iter().map(|s| s.span_id.as_str()).collect();
            for x in magpiedb::internals::map_spans(&st, t, &ids, |s| (s.input.chars().take(1_000).collect::<String>(), s.output.chars().take(1_000).collect::<String>()))? {
                x.hash(&mut h);
            }
        }
        Ok(h.finish())
    })?;
    row("the diff of two runs, 10 pairs", 10, || {
        let mut h = DefaultHasher::new();
        for p in traces.chunks_exact(2) {
            let d = st.diff_traces(&DiffQuery { a: p[0].clone(), b: p[1].clone(), max_steps: Some(200), ..Default::default() })?;
            format!("{:?}", d.counts).hash(&mut h);
        }
        Ok(h.finish())
    })?;
    for n in [None, Some(100), Some(200), Some(2_000), Some(1_000_000)] {
        let q = SearchQuery { filter: filter.clone(), sort: Sort::Newest, limit: 50, preview_chars: n, ..Default::default() };
        row(&format!("a page of 50 spans, previews of {n:?} characters"), 1, || {
            let mut h = DefaultHasher::new();
            for s in st.search_query(&q)?.spans {
                s.span_id.hash(&mut h);
                of_text(&mut h, s.input_preview.as_deref().unwrap_or_default());
                of_text(&mut h, s.output_preview.as_deref().unwrap_or_default());
            }
            Ok(h.finish())
        })?;
    }
    // The export of the 20 traces: the spans of whole traces, from many places of the store.
    let q = ExportQuery { filter: Filter { or: Some(traces.iter().map(|t| Filter { trace_id: Some(t.clone()), ..Default::default() }).collect()), ..Default::default() } };
    row("the export of the 20 traces", 1, || {
        let mut sum = 0u64;
        for chunk in st.export(&q)? {
            chunk?.lines().for_each(|l| sum = sum.wrapping_add(hash(l.as_bytes())));
        }
        Ok(sum)
    })?;
    println!("{}", json!({"owners": magpiedb::testing::OWNER_NAMES.iter().zip(magpiedb::testing::owner_counts(&st)).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<_, _>>()}));
    Ok(())
}
