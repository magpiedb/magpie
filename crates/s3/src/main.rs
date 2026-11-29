//! Prototype for S3 storage (Linear ANU-18, ANU-25, docs/S3.md): a Magpie store on S3, read through a local disk
//! cache with the Store API (`Store::open_on`). Every reader checks that its answers are the same as local.
//!
//! ```text
//! magpie-s3 push  <store-dir> <prefix>                          live files of a CLOSED store, then a manifest
//! magpie-s3 live  <prefix> <cache-dir> <new-store> [commits]    a writer uploads each commit point (Store::on_commit);
//!                                                               a reader on S3 refreshes and checks each commit it sees
//! magpie-s3 pull  <prefix> <cache-dir> <local-store>            whole files: download, Store::open read-only, query
//! magpie-s3 lazy  <prefix> <cache-dir> <local-store> [block-kb] ranges: Store::open_on two folders that read S3
//! magpie-s3 cas   <prefix>                                      conditional PUT (If-None-Match, If-Match) works?
//! magpie-s3 proxy <listen> <upstream> <delay-ms>                TCP proxy, adds delay-ms to each request
//! ```
//!
//! Layout under `<prefix>`: `seg/<path>` holds the segment files of both indexes (`seg/traces/...` for the second),
//! written once and never changed. `manifest/<20 digits>.json` is one commit point: the write-log number, both
//! `meta.json` and the size of every file they name. The highest number is current; it is created with
//! `If-None-Match: *`, so a second writer cannot make the same number. No epoch, no GC yet (docs/S3.md).
//!
//! Bucket and keys come from the environment (object_store `AmazonS3Builder::from_env`): AWS_ENDPOINT,
//! AWS_ALLOW_HTTP, AWS_BUCKET, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION.
//! The answers are checked against `<local-store>`, the same store on local disk. Exit 1 if any differs.
//! The text needles are the ones `bench/scale` plants (bench/scale/src/gen.rs); `live` plants them too.

use std::collections::HashMap;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant};

use futures::{StreamExt, TryStreamExt};
use magpie_core::{CommitPoint, Durability, Filter, GroupBy, Metric, Options, Score, Sort, Span, Store, StrField, Text, TraceQuery};
use object_store::aws::AmazonS3Builder;
use object_store::buffered::BufWriter;
use object_store::path::Path as Key;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutResult, UpdateVersion};
use serde_json::{json, Value};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::HasLen;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Runtime;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const RARE: &str = "zqrareword";
const COMMON: &str = "zqcommonword";
const PHRASE: [&str; 3] = ["zqalpha", "zqbeta", "zqgamma"];
const MANIFEST_FORMAT: &str = "magpie-s3-proto-1";

fn bucket() -> Res<Arc<dyn ObjectStore>> {
    Ok(Arc::new(AmazonS3Builder::from_env().build()?))
}

fn key(prefix: &str, name: &str) -> Key {
    Key::from(format!("{prefix}/{name}"))
}

fn manifest_key(prefix: &str, n: u64) -> Key {
    key(prefix, &format!("manifest/{n:020}.json"))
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

fn read_only() -> Options {
    Options { read_only: true, ..Default::default() }
}

/// The number of the newest manifest (one LIST).
async fn newest_manifest(s3: &dyn ObjectStore, prefix: &str) -> Res<Option<u64>> {
    let listed: Vec<_> = s3.list(Some(&key(prefix, "manifest"))).try_collect().await?;
    Ok(listed.iter().filter_map(|o| o.location.filename()?.strip_suffix(".json")?.parse().ok()).max())
}

async fn get_manifest(s3: &dyn ObjectStore, prefix: &str, n: u64) -> Res<Value> {
    let m: Value = serde_json::from_slice(&s3.get(&manifest_key(prefix, n)).await?.bytes().await?)?;
    if m["format"] != MANIFEST_FORMAT {
        return Err(format!("manifest {n}: format {}, this build reads {MANIFEST_FORMAT}", m["format"]).into());
    }
    Ok(m)
}

fn meta_bytes(m: &Value, which: &str) -> Res<Vec<u8>> {
    Ok(m[which].as_str().ok_or_else(|| format!("manifest: no {which}"))?.as_bytes().to_vec())
}

// ---------- the writer side: upload commit points ----------

/// A commit point and its files, opened in the hook: a merge may delete a file right after, but an open file stays
/// readable (on Unix).
type Opened = (CommitPoint, Vec<(String, std::fs::File)>);

/// What the hook does (`Store::on_commit`): open the files of the point and hand them to the uploader thread.
fn hook(store: &Path, tx: mpsc::Sender<Opened>) -> impl Fn(&CommitPoint) + Send + Sync + 'static {
    let (store, tx) = (store.to_path_buf(), std::sync::Mutex::new(tx));
    move |cp| {
        // A file that does not open is missing from the list: the uploader then refuses the point.
        let files = cp.files().unwrap_or_default().into_iter().filter_map(|f| Some((f.to_string_lossy().into_owned(), std::fs::File::open(store.join(&f)).ok()?))).collect();
        let _ = tx.lock().unwrap().send((cp.clone(), files));
    }
}

/// Uploads commit points: the files not uploaded yet (8 at once, multipart for big ones), then the manifest, made
/// with `If-None-Match: *`.
struct Uploader {
    s3: Arc<dyn ObjectStore>,
    prefix: String,
    /// The number of the newest manifest.
    n: u64,
    /// Files on S3, with their sizes.
    uploaded: HashMap<String, u64>,
    points: u64,
    files: u64,
    bytes: u64,
}

impl Uploader {
    fn new(rt: &Runtime, prefix: &str) -> Res<Uploader> {
        let s3 = bucket()?;
        let (n, uploaded) = rt.block_on(async {
            let Some(n) = newest_manifest(&*s3, prefix).await? else { return Res::Ok((0, HashMap::new())) };
            let m = get_manifest(&*s3, prefix, n).await?;
            let files = m["files"].as_object().ok_or("manifest: no files")?.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect();
            Ok((n, files))
        })?;
        Ok(Uploader { s3, prefix: prefix.into(), n, uploaded, points: 0, files: 0, bytes: 0 })
    }

    fn upload(&mut self, rt: &Runtime, (cp, opened): Opened) -> Res<()> {
        let need = cp.files()?;
        let todo: Vec<(String, std::fs::File)> = opened.into_iter().filter(|(p, _)| !self.uploaded.contains_key(p)).collect();
        let done: Vec<(String, u64)> = rt.block_on(
            futures::stream::iter(todo.into_iter().map(|(p, f)| {
                let (s3, k) = (self.s3.clone(), key(&self.prefix, &format!("seg/{p}")));
                async move { Res::Ok((p, upload(s3, tokio::fs::File::from_std(f), k).await?)) }
            }))
            .buffer_unordered(8)
            .try_collect(),
        )?;
        for (p, n) in done {
            self.files += 1;
            self.bytes += n;
            self.uploaded.insert(p, n);
        }
        let mut files = serde_json::Map::new();
        for f in &need {
            let p = f.to_string_lossy().into_owned();
            let size = self.uploaded.get(&p).ok_or_else(|| format!("{p}: named by the commit point, but not uploaded (it did not open)"))?;
            files.insert(p, json!(size));
        }
        let m = json!({
            "format": MANIFEST_FORMAT, "n": self.n + 1, "wal_seq": cp.wal_seq,
            "spans_meta": String::from_utf8(cp.spans_meta.clone())?, "traces_meta": String::from_utf8(cp.traces_meta.clone())?, "files": files,
        });
        let put = PutOptions { mode: PutMode::Create, ..Default::default() };
        match rt.block_on(self.s3.put_opts(&manifest_key(&self.prefix, self.n + 1), serde_json::to_vec(&m)?.into(), put)) {
            Ok(_) => {}
            Err(object_store::Error::AlreadyExists { .. }) => return Err(format!("fenced: another writer made manifest {}", self.n + 1).into()),
            Err(e) => return Err(e.into()),
        }
        self.n += 1;
        self.points += 1;
        Ok(())
    }

    fn report(&self) -> Value {
        json!({"manifests": self.points, "files": self.files, "bytes": self.bytes, "newest": self.n})
    }
}

async fn upload(s3: Arc<dyn ObjectStore>, mut f: tokio::fs::File, to: Key) -> Res<u64> {
    let mut w = BufWriter::new(s3, to); // one PUT for small files, multipart for big ones
    let n = tokio::io::copy(&mut f, &mut w).await?;
    w.shutdown().await?;
    Ok(n)
}

/// The current commit point of a CLOSED store (a writer opens it: `on_commit` gives the point at once), uploaded.
fn push(rt: &Runtime, dir: &Path, prefix: &str) -> Res<Value> {
    let t = Instant::now();
    let st = Store::open(dir, Options { commit_interval: None, ..Default::default() })?;
    let (tx, rx) = mpsc::channel();
    st.on_commit(hook(dir, tx))?;
    let point = rx.recv()?;
    let mut up = Uploader::new(rt, prefix)?;
    up.upload(rt, point)?;
    st.close()?;
    Ok(json!({"cmd": "push", "upload": up.report(), "ms": ms(t), "same": true}))
}

// ---------- the reader side: two Tantivy folders that read S3 by range ----------

/// A store on S3, as two folders see it: the manifest they show, and a cache of blocks on local disk.
struct Remote {
    s3: Arc<dyn ObjectStore>,
    rt: tokio::runtime::Handle,
    prefix: String,
    cache: PathBuf,
    block: u64,
    requests: AtomicU64,
    bytes: AtomicU64,
    tmp: AtomicU64,
    /// Every file that a manifest named, with its size. Files never change, so a size stays true.
    sizes: RwLock<HashMap<String, u64>>,
    /// The manifest the folders show: (number, wal_seq, spans meta.json, traces meta.json).
    current: RwLock<(u64, u64, Vec<u8>, Vec<u8>)>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Remote({})", self.prefix)
    }
}

impl Remote {
    fn open(rt: &Runtime, prefix: &str, cache: &Path, block_kb: u64) -> Res<Arc<Remote>> {
        std::fs::create_dir_all(cache.join("traces"))?;
        let r = Arc::new(Remote {
            s3: bucket()?,
            rt: rt.handle().clone(),
            prefix: prefix.into(),
            cache: cache.into(),
            block: block_kb << 10,
            requests: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            tmp: AtomicU64::new(0),
            sizes: RwLock::default(),
            current: RwLock::new((0, 0, vec![], vec![])),
        });
        if !r.update()? {
            return Err(format!("{prefix}: no manifest").into());
        }
        Ok(r)
    }

    /// Loads the newest manifest if it is newer than the one shown: one LIST, and one GET if so. Then
    /// `Store::refresh` moves the store to it.
    fn update(&self) -> Res<bool> {
        self.requests.fetch_add(1, Relaxed);
        let Some(n) = self.rt.block_on(newest_manifest(&*self.s3, &self.prefix))? else { return Ok(false) };
        if n <= self.current.read().unwrap().0 {
            return Ok(false);
        }
        self.requests.fetch_add(1, Relaxed);
        let m = self.rt.block_on(get_manifest(&*self.s3, &self.prefix, n))?;
        let files = m["files"].as_object().ok_or("manifest: no files")?;
        self.sizes.write().unwrap().extend(files.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))));
        *self.current.write().unwrap() = (n, m["wal_seq"].as_u64().unwrap_or(0), meta_bytes(&m, "spans_meta")?, meta_bytes(&m, "traces_meta")?);
        Ok(true)
    }

    fn dirs(self: &Arc<Self>) -> (S3Dir, S3Dir) {
        (S3Dir { r: self.clone(), sub: "" }, S3Dir { r: self.clone(), sub: "traces/" })
    }

    /// Bytes of the files of the manifest shown, and of its two meta.json.
    fn manifest_bytes(&self) -> u64 {
        let c = self.current.read().unwrap();
        let sizes = self.sizes.read().unwrap();
        // the files of this manifest: the ones its two meta.json name
        let cp = CommitPoint { wal_seq: c.1, spans_meta: c.2.clone(), traces_meta: c.3.clone() };
        let files: u64 = cp.files().unwrap_or_default().iter().filter_map(|f| sizes.get(&*f.to_string_lossy())).sum();
        files + c.2.len() as u64 + c.3.len() as u64
    }

    fn get(&self, name: &str, range: Range<u64>) -> io::Result<Vec<u8>> {
        self.requests.fetch_add(1, Relaxed);
        let k = key(&self.prefix, &format!("seg/{name}"));
        let b = self.rt.block_on(self.s3.get_range(&k, range)).map_err(io::Error::other)?;
        self.bytes.fetch_add(b.len() as u64, Relaxed);
        Ok(b.to_vec())
    }

    fn counters(&self) -> (u64, u64) {
        (self.requests.load(Relaxed), self.bytes.load(Relaxed))
    }
}

/// One index of a store on S3, read-only (`sub`: "" for the spans, "traces/" for the summaries). `meta.json` comes
/// from the manifest shown, so both folders always show one commit point. Every file is cut into blocks of
/// `block` bytes. A read takes its blocks from the cache dir, and fetches each run of missing blocks with one ranged
/// GET. Blocks are files `<name>@<n>` in the cache dir.
// ponytail: one file per block and no eviction; a sparse file per segment file and an LRU byte limit for real use.
#[derive(Clone, Debug)]
struct S3Dir {
    r: Arc<Remote>,
    sub: &'static str,
}

#[derive(Debug)]
struct S3File {
    r: Arc<Remote>,
    name: String,
    len: u64,
}

impl S3File {
    fn block_path(&self, b: u64) -> PathBuf {
        self.r.cache.join(format!("{}@{b}", self.name))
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
        let bs = self.r.block;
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
            let data = self.r.get(&self.name, from..to)?;
            if data.len() as u64 != to - from {
                return Err(io::Error::other(format!("{}: asked for {from}..{to}, got {} bytes", self.name, data.len())));
            }
            for (k, chunk) in data.chunks(bs as usize).enumerate() {
                // temp file + rename: another search thread may read the same block right now
                let p = self.block_path(first + (i + k) as u64);
                let tmp = p.with_extension(format!("tmp{}", self.r.tmp.fetch_add(1, Relaxed)));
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

fn read_only_err() -> io::Error {
    io::Error::other("S3Dir is read-only")
}

impl Directory for S3Dir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let name = format!("{}{}", self.sub, path.display());
        let len = *self.r.sizes.read().unwrap().get(&name).ok_or_else(|| OpenReadError::FileDoesNotExist(path.into()))?;
        Ok(Arc::new(S3File { r: self.r.clone(), name, len }))
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        if path != Path::new("meta.json") {
            return Err(OpenReadError::FileDoesNotExist(path.into())); // .managed.json: only a writer keeps one
        }
        let c = self.r.current.read().unwrap();
        Ok(if self.sub.is_empty() { c.2.clone() } else { c.3.clone() })
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        Ok(path == Path::new("meta.json") || self.r.sizes.read().unwrap().contains_key(&format!("{}{}", self.sub, path.display())))
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError { io_error: Arc::new(read_only_err()), filepath: path.into() })
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::wrap_io_error(read_only_err(), path.into()))
    }
    fn atomic_write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(read_only_err())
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

fn open_remote(r: &Arc<Remote>) -> Res<Store> {
    let (spans, traces) = r.dirs();
    Ok(Store::open_on(spans, traces)?)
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

/// Ranges: the store on S3 through `Store::open_on`. Before Tantivy opens the segments, the core reads the end of
/// every file at once, so this folder fetches the last block of every file in parallel.
fn lazy(rt: &Runtime, prefix: &str, cache: &Path, local: &Path, block_kb: u64) -> Res<Value> {
    fresh_dir(cache)?;
    let (want, _) = store_answers(&Store::open(local, read_only())?)?;
    // Cold: a new cache dir.
    let t0 = Instant::now();
    let r = Remote::open(rt, prefix, cache, block_kb)?;
    let store = open_remote(&r)?; // every segment is open now
    let open_ms = ms(t0);
    let (r_open, b_open) = r.counters();
    let (got, cold) = store_answers(&store)?;
    let (r_cold, b_cold) = r.counters();
    let first_query_ms: f64 = cold.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    // Same process, same queries: now from the cache dir.
    let (again, warm) = store_answers(&store)?;
    let (r_warm, _) = r.counters();
    // A new store on the warm cache dir: what a restart costs.
    let t = Instant::now();
    let (reopened, _) = store_answers(&open_remote(&r)?)?;
    let reopen_ms = ms(t);
    let (r_reopen, _) = r.counters();
    let (disk, manifest) = (store.disk_bytes()?, r.manifest_bytes());
    Ok(json!({
        "cmd": "lazy", "block_kb": block_kb, "segments": store.segment_count(), "manifest": r.current.read().unwrap().0,
        "open": {"ms": open_ms, "requests": r_open, "bytes": b_open},
        "first_run": {"ms": cold, "requests": r_cold - r_open, "bytes": b_cold - b_open},
        "to_first_answers_ms": open_ms + first_query_ms,
        "second_run": {"ms": warm, "requests": r_warm - r_cold},
        "reopen_warm_cache": {"ms": reopen_ms, "requests": r_reopen - r_warm},
        "disk_bytes": disk, "manifest_bytes": manifest, "cache_dir_bytes": dir_bytes(cache)?,
        "same": got == want && again == want && reopened == want && disk == manifest,
        "answers": {"spans": got["spans"], "traces": got["traces"], "count_word": got["count_word"], "count_phrase": got["count_phrase"]},
    }))
}

fn dir_bytes(p: &Path) -> io::Result<u64> {
    let mut n = 0;
    for e in std::fs::read_dir(p)? {
        let e = e?;
        let m = e.metadata()?;
        n += if m.is_dir() { dir_bytes(&e.path())? } else { m.len() };
    }
    Ok(n)
}

// ---------- pull: whole-file cache, then the normal Store ----------

/// Download every file of the newest manifest into an empty cache dir, then both meta.json (`traces/` first, the
/// span index last: a cache dir with a meta.json is complete). Then `Store::open` read-only and query.
fn pull(rt: &Runtime, prefix: &str, cache: &Path, local: &Path) -> Res<Value> {
    fresh_dir(cache)?;
    let s3 = bucket()?;
    let t0 = Instant::now();
    let (m, files) = rt.block_on(async {
        let n = newest_manifest(&*s3, prefix).await?.ok_or("no manifest")?;
        let m = get_manifest(&*s3, prefix, n).await?;
        let files: Vec<(String, u64)> = m["files"].as_object().ok_or("manifest: no files")?.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect();
        Res::Ok((m, files))
    })?;
    std::fs::create_dir_all(cache.join("traces"))?;
    rt.block_on(
        futures::stream::iter(files.iter().map(|(n, _)| download(s3.clone(), key(prefix, &format!("seg/{n}")), cache.join(n))))
            .buffer_unordered(16)
            .try_collect::<Vec<()>>(),
    )?;
    std::fs::write(cache.join("traces/meta.json"), meta_bytes(&m, "traces_meta")?)?;
    std::fs::write(cache.join("meta.json"), meta_bytes(&m, "spans_meta")?)?;
    let download_ms = ms(t0);
    let t = Instant::now();
    let store = Store::open(cache, read_only())?;
    let open_ms = ms(t);
    let (got, times) = store_answers(&store)?;
    let first_query_ms: f64 = times.as_object().unwrap().values().filter_map(Value::as_f64).sum();
    drop(store);
    let (want, _) = store_answers(&Store::open(local, read_only())?)?;
    Ok(json!({
        "cmd": "pull", "files": files.len(), "bytes": files.iter().map(|f| f.1).sum::<u64>(),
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

// ---------- live: a writer uploads each commit point, a reader on S3 follows ----------

/// What a reader at one commit sees: (spans, summed summaries, spans in the saved sums, spans in a scan, tokens in
/// the saved sums, tokens in a scan). The first four are one number, the last two another.
fn one_commit(st: &Store) -> Res<(bool, Vec<u64>)> {
    let traces = st.find_traces(&TraceQuery { limit: st.trace_count() as usize + 1000, ..Default::default() })?;
    let rows = st.aggregate(&Filter::default(), GroupBy::All, &[Metric::TotalTokens])?; // the saved sums
    let scan = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Name), &[Metric::TotalTokens])?; // every span
    let sum = |g: &[magpie_core::GroupRow], i: usize| g.iter().map(|r| if i == 0 { r.count } else { r.sums[0] }).sum::<u64>();
    let c = vec![st.span_count(), traces.traces.iter().map(|t| t.span_count).sum(), sum(&rows, 0), sum(&scan, 0), sum(&rows, 1), sum(&scan, 1)];
    Ok((c[..4].iter().all(|&n| n == c[0]) && c[4] == c[5], c))
}

/// Commit `c`: 20 new traces of 5 spans (the root starts and is replaced when it ends, one commit later), a
/// score per trace, and every 10th commit a deleted trace. The needles of `bench/scale`, in some spans.
fn write_commit(st: &Store, c: u64) -> Res<()> {
    let mut spans = vec![];
    let mut ends = vec![];
    for k in 0..20u64 {
        let t = format!("t{c}-{k}");
        for i in 0..5u64 {
            let n = (c * 20 + k) * 5 + i;
            let kind = ["agent_run", "model_generation", "tool_call", "model_generation", "tool_call"][i as usize];
            let mut s = Span::new(&t, format!("s{i}"), kind, (c * 60_000 + k * 100 + i) as i64);
            s.parent_span_id = (i > 0).then(|| "s0".into());
            s.name = format!("{kind}-{}", n % 7);
            s.model = (kind == "model_generation").then(|| format!("m{}", n % 3));
            (s.input_tokens, s.output_tokens) = (n % 11, n % 5);
            let mut text = format!("word{} word{} step {n}", n % 1000, n % 37);
            for (w, every) in [(RARE, 97), (COMMON, 5)] {
                if n % every == 0 {
                    text.push_str(&format!(" {w}"));
                }
            }
            if n % 53 == 0 {
                text.push_str(&format!(" {}", PHRASE.join(" ")));
            }
            s.input = text;
            if i == 0 && c > 0 {
                let mut end = s.clone();
                end.trace_id = format!("t{}-{k}", c - 1);
                end.started_at -= 60_000;
                end.ended_at = Some(end.started_at + 50_000);
                end.output = "done".into();
                ends.push(end);
            }
            spans.push(s);
        }
    }
    st.write(spans)?;
    st.upsert(ends)?;
    st.write_scores((0..20).map(|k| Score::new(format!("t{c}-{k}"), "quality", (k as f64) / 20.0, (c * 60_000) as i64)))?;
    if c % 10 == 9 {
        st.delete_trace(&format!("t{}-3", c - 5))?;
    }
    st.commit()?;
    Ok(())
}

/// A writer on a new local store commits `commits` times; its hook hands each commit point to an uploader thread
/// (which skips to the newest point when several wait). A reader on S3 loads the newest manifest every 20 ms and
/// refreshes, and checks after every refresh that both indexes are at one commit. At the end its answers must be
/// the local store's.
fn live(rt: &Runtime, prefix: &str, cache: &Path, work: &Path, commits: u64) -> Res<Value> {
    fresh_dir(cache)?;
    if work.exists() {
        return Err(format!("{}: must be a new store", work.display()).into());
    }
    let st = Store::open(work, Options { commit_interval: None, durability: Durability::Os, ..Default::default() })?;
    let (tx, rx) = mpsc::channel::<Opened>();
    st.on_commit(hook(work, tx))?;
    let mut up = Uploader::new(rt, prefix)?;
    if up.n != 0 {
        return Err(format!("{prefix}: has manifests already; use a new prefix").into());
    }
    up.upload(rt, rx.recv()?)?; // the empty store: so the reader can open
    let writer_done = AtomicBool::new(false);
    let t0 = Instant::now();
    let (up, reader) = std::thread::scope(|sc| -> Res<(Uploader, Value)> {
        let uploader = sc.spawn(move || -> Res<Uploader> {
            while let Ok(mut p) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    p = newer; // what was merged or committed over meanwhile is never uploaded
                }
                up.upload(rt, p)?;
            }
            Ok(up) // the store is closed: its hook (and the sender) is gone
        });
        let reader = sc.spawn(|| -> Res<Value> {
            let r = Remote::open(rt, prefix, cache, 256)?;
            let store = open_remote(&r)?;
            let (mut refreshes, mut seqs, mut bad) = (0u64, vec![], vec![]);
            let mut last_round = false;
            loop {
                let ended = writer_done.load(Relaxed); // read first: a manifest after this is seen in the next round
                if r.update()? {
                    store.refresh()?;
                    refreshes += 1;
                    let (ok, c) = one_commit(&store)?;
                    let seq = r.current.read().unwrap().1;
                    if !ok {
                        bad.push(json!({"wal_seq": seq, "counts": c}));
                    }
                    seqs.push(seq);
                } else if last_round {
                    break;
                }
                last_round = ended;
                std::thread::sleep(Duration::from_millis(20));
            }
            let (got, _) = store_answers(&store)?;
            let (ok, c) = one_commit(&store)?;
            seqs.dedup();
            Ok(json!({"refreshes": refreshes, "distinct_commits_seen": seqs.len(), "mixed_states": bad,
                "final": {"answers": got, "one_commit": ok, "counts": c, "disk_bytes": store.disk_bytes()?, "manifest_bytes": r.manifest_bytes(),
                          "requests": r.counters().0, "bytes": r.counters().1}}))
        });
        let res = (|| -> Res<()> {
            for c in 0..commits {
                write_commit(&st, c)?;
            }
            Ok(())
        })();
        let closed = st.close(); // the last commit and merges; then the hook is dropped and the uploader ends
        let up = uploader.join().unwrap();
        writer_done.store(true, Relaxed);
        let reader = reader.join().unwrap();
        res?;
        closed?;
        Ok((up?, reader?))
    })?;
    let (want, _) = store_answers(&Store::open(work, read_only())?)?;
    let f = &reader["final"];
    let same = f["answers"] == want && f["one_commit"] == json!(true) && reader["mixed_states"].as_array().is_some_and(|b| b.is_empty()) && f["disk_bytes"] == f["manifest_bytes"];
    Ok(json!({"cmd": "live", "commits": commits, "ms": ms(t0), "upload": up.report(), "reader": reader, "same": same}))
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
        ("live", 4..=5) => live(&rt, arg(1), Path::new(arg(2)), Path::new(arg(3)), arg(4).parse().unwrap_or(60)),
        ("pull", 4) => pull(&rt, arg(1), Path::new(arg(2)), Path::new(arg(3))),
        ("lazy", 4..=5) => lazy(&rt, arg(1), Path::new(arg(2)), Path::new(arg(3)), arg(4).parse().unwrap_or(256)),
        ("cas", 2) => cas(&rt, arg(1)),
        ("proxy", 4) => rt.block_on(proxy(arg(1).into(), arg(2).into(), Duration::from_millis(arg(3).parse().unwrap_or(20)))).map(|_| json!({})),
        _ => Err("usage: magpie-s3 push <store> <prefix> | live <prefix> <cache> <new-store> [commits] | pull <prefix> <cache> <local> | lazy <prefix> <cache> <local> [block-kb] | cas <prefix> | proxy <listen> <upstream> <delay-ms>".into()),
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
