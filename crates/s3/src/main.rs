//! Prototype for S3 storage (Linear ANU-18, docs/S3.md): a closed Magpie store on S3, read through a local
//! disk cache. It measures cold open and cold query, and checks that the answers are the same as local.
//!
//! ```text
//! magpie-s3 push  <store-dir> <prefix>                         live files of a CLOSED store, then meta.json last
//! magpie-s3 pull  <prefix> <cache-dir> <local-store>           whole files: download, Store::open read-only, query
//! magpie-s3 lazy  <prefix> <cache-dir> <local-store> [block-kb] [tail]   ranges: a Tantivy Directory over S3
//! magpie-s3 cas   <prefix>                                     conditional PUT (If-None-Match, If-Match) works?
//! magpie-s3 proxy <listen> <upstream> <delay-ms>               TCP proxy, adds delay-ms to each request
//! ```
//!
//! Bucket and keys come from the environment (object_store `AmazonS3Builder::from_env`): AWS_ENDPOINT,
//! AWS_ALLOW_HTTP, AWS_BUCKET, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION.
//! The answers are checked against `<local-store>`, the same store on local disk. Exit 1 if any differs.
//! The text needles are the ones `bench/scale` plants (bench/scale/src/gen.rs).

use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{StreamExt, TryStreamExt};
use magpie_core::{Filter, Options, Sort, Store, Text};
use object_store::aws::AmazonS3Builder;
use object_store::buffered::BufWriter;
use object_store::path::Path as Key;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutResult, UpdateVersion};
use serde_json::{json, Value};
use tantivy::collector::{Count, DocSetCollector, TopDocs};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::query::{BooleanQuery, PhraseQuery, Query, TermQuery};
use tantivy::schema::IndexRecordOption;
use tantivy::{Document as _, Executor, HasLen, Index, Order, ReloadPolicy, Searcher, TantivyDocument, Term};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Runtime;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const RARE: &str = "zqrareword";
const COMMON: &str = "zqcommonword";
const PHRASE: [&str; 3] = ["zqalpha", "zqbeta", "zqgamma"];
const DOC_SPAN: u64 = 0; // magpie-core span.rs

fn bucket() -> Res<Arc<dyn ObjectStore>> {
    Ok(Arc::new(AmazonS3Builder::from_env().build()?))
}

fn key(prefix: &str, name: &str) -> Key {
    Key::from(format!("{prefix}/{name}"))
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1e5).round() / 100.0
}

/// A cache dir must start empty: "cold" means nothing is on local disk.
fn fresh_dir(p: &Path) -> Res<()> {
    if p.exists() && std::fs::read_dir(p)?.next().is_some() {
        return Err(format!("{} is not empty", p.display()).into());
    }
    std::fs::create_dir_all(p)?;
    Ok(())
}

// ---------- push: upload a closed store ----------

/// A store is two indexes: the spans in the store folder and the summaries, scores and saved sums in `traces/`.
/// Push `traces/` first and the span index last, so the span index's meta.json is the manifest of the whole store.
fn push(rt: &Runtime, dir: &Path, prefix: &str) -> Res<Value> {
    let t = push_index(rt, &dir.join("traces"), &format!("{prefix}/traces"))?;
    let s = push_index(rt, dir, prefix)?;
    let n = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
    Ok(json!({"cmd": "push", "files": n(&t, "files") + n(&s, "files"), "bytes": n(&t, "bytes") + n(&s, "bytes"), "ms": n(&t, "ms") + n(&s, "ms"), "same": true}))
}

/// The live files of one index, then its meta.json. meta.json is the manifest: a reader that sees it finds every
/// file it names (S3 reads are strongly consistent). The store must be closed: a writer merges and deletes files.
fn push_index(rt: &Runtime, dir: &Path, prefix: &str) -> Res<Value> {
    let s3 = bucket()?;
    let index = Index::open_in_dir(dir)?; // reads meta.json; takes no lock
    use tantivy::index::SegmentComponent as C;
    let mut files: Vec<PathBuf> = index
        .searchable_segment_metas()?
        .iter()
        .flat_map(|m| [C::Postings, C::Positions, C::FastFields, C::FieldNorms, C::Terms, C::Store, C::Delete].map(|c| m.relative_path(c)))
        .filter(|f| dir.join(f).exists()) // no .del when a segment has no deletes
        .collect();
    files.sort();
    let t = Instant::now();
    let bytes: u64 = rt.block_on(
        futures::stream::iter(files.iter().map(|f| upload(s3.clone(), dir.join(f), key(prefix, &f.to_string_lossy()))))
            .buffer_unordered(8)
            .try_fold(0, |a, n| async move { Ok(a + n) }),
    )?;
    let meta = std::fs::read(dir.join("meta.json"))?;
    rt.block_on(s3.put(&key(prefix, "meta.json"), meta.into()))?;
    Ok(json!({"cmd": "push", "files": files.len() + 1, "bytes": bytes, "ms": ms(t), "same": true}))
}

async fn upload(s3: Arc<dyn ObjectStore>, from: PathBuf, to: Key) -> Res<u64> {
    let mut f = tokio::fs::File::open(&from).await?;
    let mut w = BufWriter::new(s3, to); // one PUT for small files, multipart for big ones
    let n = tokio::io::copy(&mut f, &mut w).await?;
    w.shutdown().await?;
    Ok(n)
}

// ---------- pull: whole-file cache, then the normal Store ----------

/// Download meta.json, then every file of the segments it names, into an empty cache dir. meta.json is written
/// last, so a cache dir with a meta.json is complete. Then open it with `Store::open` (read-only) and query.
fn pull(rt: &Runtime, prefix: &str, cache: &Path, local: &Path) -> Res<Value> {
    fresh_dir(cache)?;
    let t0 = Instant::now();
    // Both indexes, each with its meta.json last; `traces/` first, like `push`.
    let mut bytes = pull_index(rt, &format!("{prefix}/traces"), &cache.join("traces"))?;
    bytes += pull_index(rt, prefix, cache)?;
    let download_ms = ms(t0);
    let files = std::fs::read_dir(cache)?.count() + std::fs::read_dir(cache.join("traces"))?.count();
    let t = Instant::now();
    let store = Store::open(cache, Options { read_only: true, ..Default::default() })?;
    let open_ms = ms(t);
    pull_report(store, local, download_ms, open_ms, files, bytes)
}

/// Downloads the live files of one index into `cache` (created), then its meta.json. Returns the bytes.
fn pull_index(rt: &Runtime, prefix: &str, cache: &Path) -> Res<u64> {
    std::fs::create_dir_all(cache)?;
    let s3 = bucket()?;
    let (meta, files) = rt.block_on(async {
        let meta = s3.get(&key(prefix, "meta.json")).await?.bytes().await?.to_vec();
        let m: Value = serde_json::from_slice(&meta)?;
        let live: Vec<String> = m["segments"].as_array().ok_or("meta.json: no segments")?.iter().filter_map(|s| s["segment_id"].as_str()).map(|id| id.replace('-', "")).collect();
        let listed: Vec<_> = s3.list(Some(&Key::from(prefix))).try_collect().await?;
        let files: Vec<(String, u64)> = listed
            .into_iter()
            .filter_map(|o| o.location.filename().map(|n| (n.to_string(), o.size)))
            .filter(|(n, _)| live.iter().any(|id| n.starts_with(id.as_str())))
            .collect();
        Res::Ok((meta, files))
    })?;
    let bytes: u64 = files.iter().map(|f| f.1).sum();
    rt.block_on(
        futures::stream::iter(files.iter().map(|(n, _)| download(s3.clone(), key(prefix, n), cache.join(n))))
            .buffer_unordered(16)
            .try_collect::<Vec<()>>(),
    )?;
    std::fs::write(cache.join("meta.json"), &meta)?;
    Ok(bytes)
}

fn pull_report(store: Store, local: &Path, download_ms: f64, open_ms: f64, files: usize, bytes: u64) -> Res<Value> {
    let (got, times) = store_answers(&store)?;
    let first_query_ms: f64 = times.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    drop(store);
    let (want, _) = store_answers(&Store::open(local, Options { read_only: true, ..Default::default() })?)?;
    Ok(json!({
        "cmd": "pull", "files": files, "bytes": bytes,
        "download_ms": download_ms, "open_ms": open_ms, "query_ms_first_run": times,
        "to_first_answers_ms": download_ms + open_ms + first_query_ms,
        "same": got == want, "answers": got,
    }))
}

async fn download(s3: Arc<dyn ObjectStore>, from: Key, to: PathBuf) -> Res<()> {
    let mut body = s3.get(&from).await?.into_stream();
    let mut f = tokio::fs::File::create(&to).await?;
    while let Some(chunk) = body.next().await {
        f.write_all(&chunk?).await?;
    }
    f.flush().await?;
    Ok(())
}

fn words(w: &str) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

/// Answers through the public Store API, with the time of each call. Called on a fresh store, so this is the
/// first run of each query.
fn store_answers(s: &Store) -> Res<(Value, Value)> {
    let mut t = Instant::now();
    let mut times = serde_json::Map::new();
    let mut lap = |name: &str| {
        times.insert(name.into(), json!(ms(t)));
        t = Instant::now();
    };
    let spans = s.span_count();
    lap("span_count");
    let traces = s.trace_count();
    lap("trace_count");
    let rare = s.count(&words(RARE))?;
    lap("count_word");
    let phrase = s.count(&Filter { text: Some(Text::phrase(PHRASE.join(" "))), ..Default::default() })?;
    lap("count_phrase");
    let newest = s.search(&words(COMMON), Sort::Newest, 50)?;
    lap("newest_50");
    let hits = s.search(&words(RARE), Sort::Newest, 5)?;
    let first = s.get_trace(&hits.first().ok_or("no span has the rare word")?.trace_id)?;
    lap("get_trace");
    let mut fetched = vec![serde_json::to_value(&first)?];
    for h in &hits[1..] {
        fetched.push(serde_json::to_value(s.get_trace(&h.trace_id)?)?);
    }
    let newest: Vec<Value> = newest.iter().map(|r| json!([r.trace_id, r.span_id, r.started_at])).collect();
    let answers = json!({"spans": spans, "traces": traces, "count_word": rare, "count_phrase": phrase, "newest_50": newest, "traces_fetched": fetched});
    Ok((answers, Value::Object(times)))
}

// ---------- lazy: a Tantivy Directory that reads S3 by range, cached on local disk ----------

#[derive(Debug)]
struct Inner {
    s3: Arc<dyn ObjectStore>,
    rt: tokio::runtime::Handle,
    prefix: String,
    sizes: HashMap<PathBuf, u64>,
    cache: PathBuf,
    block: u64,
    requests: AtomicU64,
    bytes: AtomicU64,
    tmp: AtomicU64,
}

impl Inner {
    fn get(&self, name: &str, range: Option<Range<u64>>) -> io::Result<Vec<u8>> {
        self.requests.fetch_add(1, Relaxed);
        let k = key(&self.prefix, name);
        let b = self
            .rt
            .block_on(async {
                match range {
                    Some(r) => self.s3.get_range(&k, r).await,
                    None => self.s3.get(&k).await?.bytes().await,
                }
            })
            .map_err(io::Error::other)?;
        self.bytes.fetch_add(b.len() as u64, Relaxed);
        Ok(b.to_vec())
    }
}

/// Read-only. Every file is cut into blocks of `block` bytes. A read takes its blocks from the cache dir, and
/// fetches each run of missing blocks with one ranged GET. Blocks are files `<name>@<n>` in the cache dir.
// ponytail: one file per block and no eviction; a sparse file per segment file and an LRU byte limit for real use.
#[derive(Clone, Debug)]
struct S3Dir(Arc<Inner>);

#[derive(Debug)]
struct S3File {
    dir: Arc<Inner>,
    name: String,
    len: u64,
}

impl S3File {
    fn block_path(&self, b: u64) -> PathBuf {
        self.dir.cache.join(format!("{}@{b}", self.name))
    }
}

impl HasLen for S3File {
    fn len(&self) -> usize {
        self.len as usize
    }
}

impl FileHandle for S3File {
    fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
        if r.is_empty() {
            return Ok(OwnedBytes::empty());
        }
        let bs = self.dir.block;
        let first = r.start as u64 / bs;
        let last = (r.end as u64 - 1) / bs;
        let mut blocks: Vec<Option<Vec<u8>>> = (first..=last).map(|b| std::fs::read(self.block_path(b)).ok()).collect();
        let mut i = 0;
        while i < blocks.len() {
            if blocks[i].is_some() {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < blocks.len() && blocks[j].is_none() {
                j += 1;
            }
            let from = (first + i as u64) * bs;
            let to = ((first + j as u64) * bs).min(self.len);
            let data = self.dir.get(&self.name, Some(from..to))?;
            if data.len() as u64 != to - from {
                return Err(io::Error::other(format!("{}: asked for {from}..{to}, got {} bytes", self.name, data.len())));
            }
            for (k, chunk) in data.chunks(bs as usize).enumerate() {
                // temp file + rename: another search thread may read the same block right now
                let p = self.block_path(first + (i + k) as u64);
                let tmp = p.with_extension(format!("tmp{}", self.dir.tmp.fetch_add(1, Relaxed)));
                std::fs::write(&tmp, chunk)?;
                std::fs::rename(&tmp, &p)?;
                blocks[i + k] = Some(chunk.to_vec());
            }
            i = j;
        }
        let mut out = Vec::with_capacity(r.len());
        for (k, b) in blocks.iter().enumerate() {
            let b = b.as_ref().unwrap();
            let off = (first + k as u64) * bs;
            let s = (r.start as u64).saturating_sub(off) as usize;
            let e = ((r.end as u64 - off) as usize).min(b.len());
            out.extend_from_slice(&b[s..e]);
        }
        Ok(OwnedBytes::new(out))
    }
}

fn read_only() -> io::Error {
    io::Error::other("S3Dir is read-only")
}

impl Directory for S3Dir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let len = *self.0.sizes.get(path).ok_or_else(|| OpenReadError::FileDoesNotExist(path.into()))?;
        Ok(Arc::new(S3File { dir: self.0.clone(), name: path.to_string_lossy().into(), len }))
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        if !self.0.sizes.contains_key(path) {
            return Err(OpenReadError::FileDoesNotExist(path.into()));
        }
        self.0.get(&path.to_string_lossy(), None).map_err(|e| OpenReadError::wrap_io_error(e, path.into()))
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        Ok(self.0.sizes.contains_key(path))
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError { io_error: Arc::new(read_only()), filepath: path.into() })
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::wrap_io_error(read_only(), path.into()))
    }
    fn atomic_write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(read_only())
    }
    fn sync_directory(&self) -> io::Result<()> {
        Ok(())
    }
    /// Readers take the meta lock while they reload. Nobody writes through this directory, so any lock is free.
    fn acquire_lock(&self, _: &Lock) -> Result<DirectoryLock, LockError> {
        Ok(DirectoryLock::from(Box::new(())))
    }
    fn watch(&self, _: WatchCallback) -> tantivy::Result<WatchHandle> {
        Ok(WatchHandle::empty())
    }
}

fn run<C: tantivy::collector::Collector>(s: &Searcher, ex: &Executor, q: &dyn Query, c: &C) -> tantivy::Result<C::Fruit> {
    s.search_with_executor(q, c, ex, tantivy::query::EnableScoring::disabled_from_searcher(s))
}

/// The same Tantivy queries as `store_answers` (magpie builds them the same way, query.rs), run on any Directory.
fn raw_answers(s: &Searcher, ex: &Executor, trace_ids: &[String]) -> Res<(Value, Value)> {
    let sc = s.schema();
    let (doc_type, input, output, trace_id, started) =
        (sc.get_field("doc_type")?, sc.get_field("input")?, sc.get_field("output")?, sc.get_field("trace_id")?, "started_at");
    let tq = |t: Term| -> Box<dyn Query> { Box::new(TermQuery::new(t, IndexRecordOption::WithFreqsAndPositions)) };
    let span = || tq(Term::from_field_u64(doc_type, DOC_SPAN));
    let either = |f: &dyn Fn(tantivy::schema::Field) -> Box<dyn Query>| -> Box<dyn Query> { Box::new(BooleanQuery::union(vec![f(input), f(output)])) };
    let word = |w: &'static str| BooleanQuery::intersection(vec![span(), either(&|f| tq(Term::from_field_text(f, w)))]);
    let phrase = BooleanQuery::intersection(vec![
        span(),
        either(&|f| Box::new(PhraseQuery::new(PHRASE.iter().map(|w| Term::from_field_text(f, w)).collect()))),
    ]);

    let mut t = Instant::now();
    let mut times = serde_json::Map::new();
    let mut lap = |name: &str| {
        times.insert(name.into(), json!(ms(t)));
        t = Instant::now();
    };
    let spans = run(s, ex, &*span(), &Count)?;
    lap("span_count");
    let rare = run(s, ex, &word(RARE), &Count)?;
    lap("count_word");
    let ph = run(s, ex, &phrase, &Count)?;
    lap("count_phrase");
    let newest = run(s, ex, &word(COMMON), &TopDocs::with_limit(50).order_by_fast_field::<i64>(started, Order::Desc))?;
    lap("newest_50");
    let mut fetched = vec![];
    for (i, id) in trace_ids.iter().enumerate() {
        let q = BooleanQuery::intersection(vec![span(), tq(Term::from_field_text(trace_id, id))]);
        let mut addrs: Vec<_> = run(s, ex, &q, &DocSetCollector)?.into_iter().collect();
        addrs.sort();
        let docs: Vec<String> = addrs.iter().map(|a| s.doc::<TantivyDocument>(*a).map(|d| d.to_json(sc))).collect::<Result<_, _>>()?;
        fetched.push(docs);
        if i == 0 {
            lap("get_trace");
        }
    }
    let newest: Vec<Value> = newest.iter().map(|(t, a)| json!([t, a.segment_ord, a.doc_id])).collect();
    let answers = json!({"spans": spans, "count_word": rare, "count_phrase": ph, "newest_50": newest, "traces_fetched": fetched});
    Ok((answers, Value::Object(times)))
}

/// `tail`: before opening, fetch the last block of every file, all at once. Tantivy reads footers (and the doc
/// store's index) at the end of each file when it opens a segment. A cheap stand-in for Quickwit's hotcache.
fn lazy(rt: &Runtime, prefix: &str, cache: &Path, local: &Path, block_kb: u64, tail: bool) -> Res<Value> {
    fresh_dir(cache)?;
    let ex = Executor::multi_thread(8, "q-")?; // as magpie-core: min(cores, 8)
    // What to expect: the same queries on the local files; the traces to fetch are found through the Store API.
    let hits = Store::open(local, Options { read_only: true, ..Default::default() })?.search(&words(RARE), Sort::Newest, 5)?;
    let ids: Vec<String> = hits.into_iter().map(|h| h.trace_id).collect();
    let local_index = Index::open_in_dir(local)?;
    let (want, _) = raw_answers(&local_index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?.searcher(), &ex, &ids)?;
    let want_counts = Store::open(local, Options { read_only: true, ..Default::default() })?;
    let store_counts = json!([want_counts.span_count(), want_counts.count(&words(RARE))?]);
    drop(want_counts);

    // Cold: a new Directory, an empty cache dir.
    let s3 = bucket()?;
    let t0 = Instant::now();
    let listed: Vec<_> = rt.block_on(s3.list(Some(&Key::from(prefix))).try_collect::<Vec<_>>())?;
    let sizes = listed.into_iter().filter_map(|o| o.location.filename().map(|n| (PathBuf::from(n), o.size))).collect();
    let inner = Arc::new(Inner {
        s3,
        rt: rt.handle().clone(),
        prefix: prefix.into(),
        sizes,
        cache: cache.into(),
        block: block_kb << 10,
        requests: AtomicU64::new(1), // the list
        bytes: AtomicU64::new(0),
        tmp: AtomicU64::new(0),
    });
    let dir = S3Dir(inner.clone());
    let counters = || (inner.requests.load(Relaxed), inner.bytes.load(Relaxed));
    if tail {
        let files: Vec<(PathBuf, u64)> = inner.sizes.iter().filter(|(p, _)| p.extension().is_some_and(|e| e != "json")).map(|(p, n)| (p.clone(), *n)).collect();
        std::thread::scope(|sc| {
            for (p, n) in &files {
                let h = dir.get_file_handle(p).unwrap();
                let from = (n.saturating_sub(1) / inner.block) * inner.block;
                sc.spawn(move || h.read_bytes(from as usize..*n as usize).map(|_| ()));
            }
        });
    }
    let index = Index::open(dir)?;
    let reader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let searcher = reader.searcher(); // every segment is open now
    let open_ms = ms(t0);
    let (r_open, b_open) = counters();
    let (got, cold) = raw_answers(&searcher, &ex, &ids)?;
    let (r_cold, b_cold) = counters();
    let first_query_ms: f64 = cold.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    // Same process, same queries: now from the cache dir.
    let (again, warm) = raw_answers(&searcher, &ex, &ids)?;
    let (r_warm, _) = counters();
    // A new reader on a warm cache dir: what a restart costs.
    let t = Instant::now();
    let r2: tantivy::IndexReader = Index::open(S3Dir(inner.clone()))?.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let (reopened, _) = raw_answers(&r2.searcher(), &ex, &ids)?;
    let reopen_ms = ms(t);
    let (r_reopen, _) = counters();
    Ok(json!({
        "cmd": "lazy", "block_kb": block_kb, "tail_prefetch": tail, "segments": searcher.segment_readers().len(),
        "open": {"ms": open_ms, "requests": r_open, "bytes": b_open},
        "first_run": {"ms": cold, "requests": r_cold - r_open, "bytes": b_cold - b_open},
        "to_first_answers_ms": open_ms + first_query_ms,
        "second_run": {"ms": warm, "requests": r_warm - r_cold},
        "reopen_warm_cache": {"ms": reopen_ms, "requests": r_reopen - r_warm},
        "cache_dir_bytes": dir_bytes(cache)?,
        "same": got == want && again == want && reopened == want && store_counts == json!([got["spans"], got["count_word"]]),
        "answers": {"spans": got["spans"], "count_word": got["count_word"], "count_phrase": got["count_phrase"], "traces_fetched": ids.len()},
    }))
}

fn dir_bytes(p: &Path) -> io::Result<u64> {
    std::fs::read_dir(p)?.map(|e| Ok(e?.metadata()?.len())).sum()
}

// ---------- cas: the two conditional writes the design needs ----------

/// If-None-Match: * (create only if absent: takes the writer lease, writes a manifest version once), and
/// If-Match: <etag> (replace only if unchanged: moves the "current manifest" pointer).
fn cas(rt: &Runtime, prefix: &str) -> Res<Value> {
    let s3 = bucket()?;
    let k = key(prefix, "_cas_check");
    rt.block_on(async {
        let _ = s3.delete(&k).await;
        let create = || PutOptions { mode: PutMode::Create, ..Default::default() };
        let update = |v: &PutResult| PutOptions { mode: PutMode::Update(UpdateVersion { e_tag: v.e_tag.clone(), version: v.version.clone() }), ..Default::default() };
        let v1 = s3.put_opts(&k, "v1".into(), create()).await?;
        let second_create = s3.put_opts(&k, "v2".into(), create()).await;
        let v3 = s3.put_opts(&k, "v3".into(), update(&v1)).await;
        let stale = s3.put_opts(&k, "v4".into(), update(&v1)).await;
        let body = s3.get(&k).await?.bytes().await?;
        s3.delete(&k).await?;
        let refused_create = matches!(second_create, Err(object_store::Error::AlreadyExists { .. }));
        let refused_stale = matches!(stale, Err(object_store::Error::Precondition { .. }));
        Ok(json!({
            "cmd": "cas",
            "create_when_absent": "ok",
            "create_when_present_refused": refused_create,
            "update_with_current_etag": v3.is_ok(),
            "update_with_stale_etag_refused": refused_stale,
            "final_body": String::from_utf8_lossy(&body),
            "same": refused_create && v3.is_ok() && refused_stale && &body[..] == b"v3",
        }))
    })
}

// ---------- proxy: network delay ----------

/// Each chunk from the client reaches the server `delay` later (a delay line: chunks do not wait for each other).
/// The answer comes back at once. So every request takes `delay` more, like a farther server.
// ponytail: delay only, no bandwidth limit and no jitter.
async fn proxy(listen: String, upstream: String, delay: Duration) -> Res<()> {
    let l = tokio::net::TcpListener::bind(&listen).await?;
    eprintln!("proxy {listen} -> {upstream}, +{delay:?} per request");
    loop {
        let (client, _) = l.accept().await?;
        let upstream = upstream.clone();
        tokio::spawn(async move {
            let Ok(server) = tokio::net::TcpStream::connect(&upstream).await else { return };
            let (mut cr, mut cw) = client.into_split();
            let (mut sr, mut sw) = server.into_split();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
            let up = tokio::spawn(async move {
                while let Some((at, buf)) = rx.recv().await {
                    tokio::time::sleep_until(at).await;
                    if sw.write_all(&buf).await.is_err() {
                        break;
                    }
                }
                let _ = sw.shutdown().await;
            });
            let read = async move {
                let mut buf = vec![0u8; 64 << 10];
                while let Ok(n @ 1..) = cr.read(&mut buf).await {
                    if tx.send((tokio::time::Instant::now() + delay, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            };
            let down = tokio::io::copy(&mut sr, &mut cw);
            let _ = tokio::join!(read, down);
            let _ = up.await;
        });
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("tokio runtime");
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or_default();
    let res = match (arg(0), a.len()) {
        ("push", 3) => push(&rt, Path::new(arg(1)), arg(2)),
        ("pull", 4) => pull(&rt, arg(1), Path::new(arg(2)), Path::new(arg(3))),
        ("lazy", 4..=6) => lazy(&rt, arg(1), Path::new(arg(2)), Path::new(arg(3)), arg(4).parse().unwrap_or(256), arg(5) == "tail"),
        ("cas", 2) => cas(&rt, arg(1)),
        ("proxy", 4) => rt.block_on(proxy(arg(1).into(), arg(2).into(), Duration::from_millis(arg(3).parse().unwrap_or(20)))).map(|_| json!({})),
        _ => Err("usage: magpie-s3 push <store> <prefix> | pull <prefix> <cache> <local> | lazy <prefix> <cache> <local> [block-kb] [tail] | cas <prefix> | proxy <listen> <upstream> <delay-ms>".into()),
    };
    match res {
        Ok(v) => {
            println!("{}", serde_json::to_string(&v).unwrap());
            if v["same"] == json!(false) {
                eprintln!("ANSWERS DIFFER from the local store");
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    }
}
