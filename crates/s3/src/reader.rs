//! The reader side: a read-only store that reads the bucket by range, through a cache of blocks on local disk.
//!
//! `Reader::open`, then `Reader::store` (`Store::open_on`). `Reader::refresh` moves the store to the newest
//! manifest. Every file is cut into blocks. A read takes its blocks from the cache dir and fetches each run of
//! missing blocks with one ranged GET. The cache has a byte limit; the block used longest ago goes first.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use magpiedb::Store;
use object_store::ObjectStoreExt;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::HasLen;

use crate::copy::{Copy, CopyOptions, CopyStatus};
use crate::{plant, redact, show, wire, Bucket, FileAt, Manifest, Moment, Res};

#[derive(Clone, Debug)]
pub struct ReaderOptions {
    /// The most bytes of blocks in the cache dir.
    pub cache_bytes: u64,
    /// The size of a block. 256 KB holds the end of a file that Tantivy reads at open (docs/S3.md, section 4).
    pub block_bytes: u64,
    /// How often the owner of the reader will call `refresh`. With it, the reader holds the rule between a
    /// reader and the writer's cleanup (`refresh_rule`). None: not told, and not checked.
    pub refresh: Option<Duration>,
}

impl Default for ReaderOptions {
    fn default() -> Self {
        ReaderOptions { cache_bytes: 1 << 30, block_bytes: 256 << 10, refresh: None }
    }
}

/// The rule between a reader and the cleanup of the writer (S07, docs/S3.md): the writer deletes a file its grace
/// time after the store stopped needing it, so a reader must move to a newer manifest at least every HALF of
/// that time. Some: the rule is broken, and why. `gc_grace_ms`: from the manifest (0: a writer of a build that
/// did not write it; nothing can be checked).
fn refresh_rule(refresh: Option<Duration>, gc_grace_ms: u64) -> Option<String> {
    let (refresh, grace) = (refresh?, Duration::from_millis(gc_grace_ms));
    (gc_grace_ms > 0 && refresh > grace / 2).then(|| {
        format!(
            "this reader looks for a newer manifest every {} (--s3-refresh), and the writer deletes a file {} after the store stopped needing it (its --s3-gc-grace): a file that this reader still reads can be deleted under it. Give --s3-refresh {} or less, or give the writer a longer --s3-gc-grace.",
            show(refresh),
            show(grace),
            show(grace / 2)
        )
    })
}

/// The file in a cache dir that says whose blocks it holds.
pub const CACHE_NOTE: &str = "cache.json";

/// The blocks in the cache dir, and which one was used longest ago.
// ponytail: one lock for the list and for the write of a block file (256 KB to local disk). Per-file locks if
// many search threads fill the cache at once and it shows.
struct Cache {
    dir: PathBuf,
    limit: u64,
    bytes: u64,
    clock: u64,
    /// Block file name -> (bytes, last use).
    blocks: HashMap<String, (u64, u64)>,
    /// Last use -> block file name.
    by_use: BTreeMap<u64, String>,
    evicted: u64,
    /// The manifest of the last `keep`, and the files that it names (`block_prefix` of their keys). A block of another
    /// file stays only while that file is open: a query of an older manifest reads it.
    manifest: u64,
    named: HashSet<String>,
    /// How many `S3File`s are open, by `block_prefix`.
    open: HashMap<String, usize>,
    /// A block of a file that `named` does not have was written since the last `keep`.
    stray: bool,
}

/// The names of an object's blocks in the cache dir, without the block number (`<prefix>@<number>`). From the key, not
/// the file name: two writers can each have a delete file with one name.
fn block_prefix(key: &str) -> String {
    key.strip_prefix("seg/").unwrap_or(key).replace('/', "_")
}

impl Cache {
    /// The blocks that an earlier process left in `dir`, or an empty cache.
    fn open(dir: &Path, limit: u64) -> io::Result<Cache> {
        let mut c = Cache { dir: dir.into(), limit, bytes: 0, clock: 0, blocks: HashMap::new(), by_use: BTreeMap::new(), evicted: 0, manifest: 0, named: HashSet::new(), open: HashMap::new(), stray: false };
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name == CACHE_NOTE {
                continue;
            }
            if name.contains(".tmp") {
                let _ = std::fs::remove_file(e.path()); // a block that was being written when the process stopped
                continue;
            }
            c.add(name, e.metadata()?.len());
        }
        c.evict(0);
        Ok(c)
    }

    fn add(&mut self, name: String, size: u64) {
        self.clock += 1;
        self.bytes += size;
        self.by_use.insert(self.clock, name.clone());
        self.blocks.insert(name, (size, self.clock));
    }

    /// True: the block is in the cache (and is now the newest in use).
    fn touch(&mut self, name: &str) -> bool {
        let Some((_, used)) = self.blocks.get_mut(name) else { return false };
        self.clock += 1;
        let old = std::mem::replace(used, self.clock);
        let key = self.by_use.remove(&old).expect("a block is in both lists");
        self.by_use.insert(self.clock, key);
        true
    }

    /// Deletes the blocks used longest ago until `more` bytes fit under the limit.
    fn evict(&mut self, more: u64) {
        while self.bytes + more > self.limit && !plant("cache-no-evict") {
            let Some((_, name)) = self.by_use.first_key_value() else { break };
            let name = name.clone();
            self.remove(&name);
            self.evicted += 1;
        }
    }

    /// Deletes one block, if it is there.
    fn remove(&mut self, name: &str) {
        let Some((size, used)) = self.blocks.remove(name) else { return };
        self.by_use.remove(&used);
        let _ = std::fs::remove_file(self.dir.join(name));
        self.bytes -= size;
    }

    /// Deletes every block of a file that `m` does not name: the text of a purged trace leaves the disk. The blocks of
    /// a file that is open go when it is closed (`close`): the object can be gone from the bucket, and a query that
    /// runs still reads them. `open_too`: also those. Looks at the list in memory, and only when there is news.
    fn keep(&mut self, m: &Manifest, open_too: bool) {
        if self.manifest == m.n && !(open_too && self.stray) {
            return;
        }
        self.named = m.files.values().map(|at| block_prefix(&at.key)).collect();
        let old = |name: &&String| name.rsplit_once('@').is_some_and(|(file, _)| !self.named.contains(file) && (open_too || !self.open.contains_key(file)));
        for name in self.blocks.keys().filter(old).cloned().collect::<Vec<_>>() {
            self.remove(&name);
        }
        (self.manifest, self.stray) = (m.n, false);
    }

    /// One `S3File` with `blocks` blocks is closed.
    fn close(&mut self, file: &str, blocks: u64) {
        let n = self.open.get_mut(file).expect("an open file is counted");
        *n -= 1;
        if *n > 0 {
            return;
        }
        self.open.remove(file);
        if !self.named.contains(file) {
            (0..blocks).for_each(|b| self.remove(&format!("{file}@{b}")));
        }
    }

    /// Makes room, then writes the block. The dir never holds more than the limit (or one block, if the limit is
    /// smaller than a block).
    fn put(&mut self, name: &str, data: &[u8], tmp: u64) -> io::Result<()> {
        if self.touch(name) {
            return Ok(()); // another thread fetched the same block
        }
        self.evict(data.len() as u64);
        // Temporary file, then rename: another thread may read the block right now.
        let tmp = self.dir.join(format!("{name}.tmp{tmp}"));
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, self.dir.join(name))?;
        self.add(name.to_string(), data.len() as u64);
        self.stray |= name.rsplit_once('@').is_some_and(|(file, _)| !self.named.contains(file));
        Ok(())
    }
}

/// A store in a bucket, as its two Tantivy folders see it: the manifest they show, and the block cache.
pub struct Reader {
    bucket: Arc<Bucket>,
    block: u64,
    cache: Mutex<Cache>,
    /// The manifest that the two folders show, and the one before it: a query that started on that one may still open
    /// a file of it. (A file never changes.)
    folders: RwLock<[Arc<Manifest>; 2]>,
    /// The newest manifest that this reader knows. The folders show it too, but while a full copy answers.
    newest: Mutex<Arc<Manifest>>,
    /// One refresh at a time. A copy takes it too, to switch the questions.
    pub(crate) refreshing: Mutex<()>,
    /// The full local copy (`keep_copy`).
    copy: OnceLock<Arc<Copy>>,
    requests: AtomicU64,
    fetched: AtomicU64,
    not_found: AtomicU64,
    refreshes: AtomicU64,
    retries: AtomicU64,
    /// The manifest that the store shows to queries, its last write and its writer epoch: set when the store has loaded
    /// it. (For a moment after a newer manifest is read, the folders show it and the store does not yet.)
    shown: AtomicU64,
    shown_seq: AtomicU64,
    shown_epoch: AtomicU64,
    /// Blocks that a read took from the cache dir, and blocks it had to fetch.
    hits: AtomicU64,
    misses: AtomicU64,
    tmp: AtomicU64,
    /// Why the newest manifest is not shown: it is of another compatibility number (the door). None: no refusal.
    refused: Mutex<Option<String>>,
    /// How often the owner refreshes (`ReaderOptions::refresh`).
    every: Option<Duration>,
    /// The writer changed its grace time after this reader started, and the rule of `refresh_rule` is broken now.
    too_slow: Mutex<Option<String>>,
    /// The last refresh that worked (at the start: the open), and why the last one failed, until one works.
    checked: Moment,
    refresh_error: Mutex<Option<String>>,
}

/// Why the store of the bucket moves to the newest manifest.
enum Why {
    /// The time is over. Not while a full copy answers.
    Timer,
    /// A question needs it now.
    Question,
    /// The full copy gave this error, and the bucket had the answer: the bucket answers from now on.
    Damage(String),
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Reader({})", self.bucket.url)
    }
}

impl Reader {
    /// `cache_dir`: empty, or the cache dir of an earlier reader of the same store with the same block size
    /// (its blocks are used again: a file in the bucket never changes).
    ///
    /// The door first (docs/DESIGN-UPGRADE.md A3): a newest manifest of another compatibility number is refused
    /// before the cache dir is made.
    pub fn open(bucket: &Arc<Bucket>, cache_dir: &Path, opts: ReaderOptions) -> Res<Arc<Reader>> {
        if opts.block_bytes == 0 {
            return Err("the block size must be above 0".into());
        }
        let (m, _) = bucket.newest()?.ok_or_else(|| format!("{}: no manifest. Has a writer uploaded the store yet?", bucket.url))?;
        m.check(&bucket.url)?;
        if let Some(why) = refresh_rule(opts.refresh, m.gc_grace_ms) {
            return Err(format!("{}: {why}", bucket.url).into());
        }
        std::fs::create_dir_all(cache_dir)?;
        let note = serde_json::json!({"url": bucket.url, "blockBytes": opts.block_bytes});
        match std::fs::read(cache_dir.join(CACHE_NOTE)) {
            Ok(b) if serde_json::from_slice::<serde_json::Value>(&b).ok().as_ref() == Some(&note) => {}
            Ok(b) => return Err(format!("{}: is the cache of {}, not of {note}. Give another --cache-dir, or delete it.", cache_dir.display(), String::from_utf8_lossy(&b)).into()),
            Err(_) if std::fs::read_dir(cache_dir)?.next().is_none() => std::fs::write(cache_dir.join(CACHE_NOTE), note.to_string())?,
            Err(_) => return Err(format!("{}: not empty and not a cache dir of magpie. Give an empty --cache-dir.", cache_dir.display()).into()),
        }
        let m = Arc::new(m);
        let mut cache = Cache::open(cache_dir, opts.cache_bytes)?;
        cache.keep(&m, false); // the blocks of an earlier reader, of files that are gone since
        let r = Arc::new(Reader {
            bucket: bucket.clone(),
            block: opts.block_bytes,
            cache: Mutex::new(cache),
            folders: RwLock::new([m.clone(), m.clone()]),
            newest: Mutex::new(m),
            refreshing: Mutex::new(()),
            copy: OnceLock::new(),
            requests: AtomicU64::new(0),
            fetched: AtomicU64::new(0),
            not_found: AtomicU64::new(0),
            refreshes: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            shown: AtomicU64::new(0),
            shown_seq: AtomicU64::new(0),
            shown_epoch: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            tmp: AtomicU64::new(0),
            refused: Mutex::new(None),
            every: opts.refresh,
            too_slow: Mutex::new(None),
            checked: Moment::default(),
            refresh_error: Mutex::new(None),
        });
        r.checked.set_now();
        r.requests.fetch_add(2, Relaxed); // the LIST and the GET of `newest`
        Ok(r)
    }

    /// Keeps a full copy of the store in the folder `dir` (ANU-145): a thread downloads the newest manifest into it
    /// (`sync`), and each newer one that a `refresh` finds. Until the copy is whole for the first time, the bucket
    /// answers as without it; from then on `serving` and `query` use the copy. Call it once, after `open`, and then
    /// `refresh` as before: without it the copy never hears of a newer manifest.
    ///
    /// `dir`: empty, or the copy of an earlier reader of this bucket. Not the cache dir. An error: the folder holds
    /// something else, or another process keeps its copy there. A disk with no room is no error here: the bucket goes
    /// on answering, and `copy` says why.
    pub fn keep_copy(self: &Arc<Self>, dir: &Path, opts: CopyOptions) -> Res<()> {
        let copy = Copy::start(dir, opts, &self.bucket, self.newest.lock().unwrap().clone())?;
        self.copy.set(copy.clone()).map_err(|_| "this reader keeps a copy already")?;
        copy.run(&self.bucket, Arc::downgrade(self))
    }

    /// What the copy of `keep_copy` is at. None: this reader keeps none.
    pub fn copy(&self) -> Option<CopyStatus> {
        self.copy.get().map(|c| c.status())
    }

    /// Ends the thread of `keep_copy` and waits for it: the folder can be deleted or given to another reader after it.
    /// The bucket answers from then on: call `refresh` before the next question, because the store of the bucket stood
    /// still while the copy answered, and can show an older state. Not needed at the end of a process: a copy that is
    /// stopped at any moment goes on at the next start.
    pub fn stop_copy(&self) {
        if let Some(c) = self.copy.get() {
            c.stop();
        }
    }

    /// The store that answers questions now: the full copy while it can, else `store` (from `Reader::store`). Ask it
    /// for each question: the copy can take over, or stop, between two of them.
    pub fn serving(&self, store: &Arc<Store>) -> Arc<Store> {
        self.copy.get().and_then(|c| c.store()).unwrap_or_else(|| store.clone())
    }

    /// Looks for a newer manifest than the newest one known: one LIST from after its name, and one GET if there is one. A manifest of
    /// another compatibility number is never shown: the reader keeps the one it has, `json` says why, and the
    /// error goes to the caller.
    fn look(&self) -> Res<bool> {
        self.requests.fetch_add(1, Relaxed);
        let known = self.newest.lock().unwrap().n;
        let Some(n) = self.bucket.newest_after(known)? else { return Ok(false) };
        self.requests.fetch_add(1, Relaxed);
        let m = self.bucket.manifest(n)?;
        if let Err(e) = m.check(&self.bucket.url) {
            *self.refused.lock().unwrap() = Some(e.to_string());
            return Err(e);
        }
        *self.refused.lock().unwrap() = None;
        // A writer with a shorter grace time took the store, or the writer was started again with one: this
        // reader goes on (a query that meets a deleted file loads the newest manifest and runs again), and says
        // so in its status and once in the log.
        let slow = refresh_rule(self.every, m.gc_grace_ms);
        if slow.is_some() && self.too_slow.lock().unwrap().is_none() {
            eprintln!("magpie-server: {}", slow.as_deref().unwrap_or_default());
        }
        *self.too_slow.lock().unwrap() = slow;
        *self.newest.lock().unwrap() = Arc::new(m);
        Ok(true)
    }

    /// The folders show the newest manifest that the reader knows, and the cache lets go of the files that it does not
    /// name. True: they did not before.
    fn show(&self) -> bool {
        let newest = self.newest.lock().unwrap().clone();
        let mut f = self.folders.write().unwrap();
        if f[0].n == newest.n {
            return false;
        }
        *f = [newest.clone(), f[0].clone()];
        drop(f);
        self.cache.lock().unwrap().keep(&newest, false);
        true
    }

    /// The manifest that the folders show.
    fn current(&self) -> Arc<Manifest> {
        self.folders.read().unwrap()[0].clone()
    }

    /// The store, read-only, at the manifest shown. Before Tantivy opens the segments, the core reads the end of
    /// every file at once: the last block of every file is fetched in parallel.
    pub fn store(self: &Arc<Self>) -> Res<Store> {
        let open = || Store::open_on(S3Dir { r: self.clone(), sub: "" }, S3Dir { r: self.clone(), sub: "traces/" });
        let before = self.not_found();
        let store = match open() {
            // The writer's cleanup deleted a file between the manifest and the open: the newest manifest, once more.
            Err(_) if self.not_found() != before && self.look()? && self.show() => open()?,
            res => res?,
        };
        self.shown_is(&self.current());
        Ok(store)
    }

    /// The questions see `m` from now on.
    pub(crate) fn shown_is(&self, m: &Manifest) {
        self.shown.store(m.n, Relaxed);
        self.shown_seq.store(m.wal_seq, Relaxed);
        self.shown_epoch.store(m.writer_epoch, Relaxed);
    }

    /// The number of the manifest that the questions see.
    pub(crate) fn shown(&self) -> u64 {
        self.shown.load(Relaxed)
    }

    /// Moves `store` (from `Reader::store`) to the newest manifest. True: there was a newer one.
    ///
    /// When it fails, the store keeps the manifest it shows and goes on answering from it: its answers get
    /// older. `json` says since when (`lastRefreshAgeMs`) and why (`lastRefreshError`), S04.
    ///
    /// With a full copy (`keep_copy`): tells the copy about the newest manifest, which takes it when it is downloaded.
    /// While the copy answers, `store` stays where it is.
    pub fn refresh(&self, store: &Store) -> Res<bool> {
        self.move_on(store, Why::Timer)
    }

    fn move_on(&self, store: &Store, why: Why) -> Res<bool> {
        let _one = self.refreshing.lock().unwrap();
        let res = (|| {
            let newer = self.look()?;
            let newest = self.newest.lock().unwrap().clone();
            if self.copy.get().is_some_and(|c| c.saw(&newest)) && matches!(why, Why::Timer) {
                // While the copy answers, the store of the bucket stands still with its files open, and nobody asks it.
                // (A query that began on it before the copy took over fetches a block again.)
                if self.copy.get().is_some_and(|c| c.store().is_some()) {
                    self.cache.lock().unwrap().keep(&newest, true);
                }
                return Ok(newer);
            }
            self.show();
            // Also when nothing is new: a refresh that failed before (the store kept its commit) is tried again.
            store.refresh()?;
            match (self.copy.get(), why) {
                (Some(c), Why::Question) if c.store().is_some() => return Ok(newer),
                (Some(c), Why::Timer) => c.leave(None),
                (Some(c), Why::Damage(e)) => c.leave(Some(e)),
                _ => {}
            }
            self.shown_is(&self.current());
            Res::Ok(newer)
        })();
        match &res {
            Ok(_) => {
                self.refreshes.fetch_add(1, Relaxed);
                self.checked.set_now();
                *self.refresh_error.lock().unwrap() = None;
            }
            // An error of the service is cut down where it came in (`redact`): no URL, no answer body.
            Err(e) => *self.refresh_error.lock().unwrap() = Some(e.to_string()),
        }
        res
    }

    /// Runs a query on `store` (from `Reader::store`). If a GET answered "no such object" while it ran (the writer's
    /// cleanup deleted a file that the query read), the newest manifest is loaded and the query runs once more.
    /// Also when the query gave an answer: an answer made while a file was missing is not trusted.
    ///
    /// With a full copy that answers, the query runs on the copy. When it fails there for a file that cannot be read,
    /// it runs once more on the bucket. If the bucket has the answer, a file of the copy is damaged: the bucket answers
    /// from then on, and the copy reads all of its files against their checksums before it answers again.
    pub fn query<T>(&self, store: &Store, f: impl Fn(&Store) -> magpiedb::Result<T>) -> magpiedb::Result<T> {
        if let Some(copy) = self.copy.get().and_then(|c| c.store()).filter(|_| !plant("copy-not-used")) {
            let e = match f(&copy) {
                Err(e @ (magpiedb::Error::Index(_) | magpiedb::Error::Io(_))) => e,
                res => return res,
            };
            if self.move_on(store, Why::Question).is_err() {
                return Err(e); // the bucket cannot be reached: the copy goes on
            }
            let res = f(store);
            if res.is_ok() {
                let _ = self.move_on(store, Why::Damage(e.to_string()));
            }
            return res;
        }
        let before = self.not_found();
        let res = f(store);
        if self.not_found() == before || plant("no-retry") {
            return res;
        }
        self.retries.fetch_add(1, Relaxed);
        if let Err(e) = self.move_on(store, Why::Question) {
            return Err(magpiedb::Error::Io(io::Error::other(format!("a file of the store was deleted in the bucket, and the newest manifest could not be loaded: {e}"))));
        }
        f(store)
    }

    /// How many GETs answered "no such object" so far: the cleanup of the writer deleted a file that this reader
    /// still read. A query that failed while this went up must refresh and run once more.
    pub fn not_found(&self) -> u64 {
        self.not_found.load(Relaxed)
    }

    /// The number of the manifest that the folders show.
    pub fn manifest(&self) -> u64 {
        self.current().n
    }

    /// Bytes of the files of that manifest, and of its two `meta.json`.
    pub fn manifest_bytes(&self) -> u64 {
        self.current().bytes()
    }

    /// (requests, bytes fetched) so far.
    pub fn counters(&self) -> (u64, u64) {
        (self.requests.load(Relaxed), self.fetched.load(Relaxed))
    }

    pub fn json(&self) -> serde_json::Value {
        let cache = self.cache.lock().unwrap();
        serde_json::json!({
            "mode": "s3-reader", "url": self.bucket.url, "manifest": self.shown.load(Relaxed), "walSeq": self.shown_seq.load(Relaxed), "writerEpoch": self.shown_epoch.load(Relaxed),
            "refreshes": self.refreshes.load(Relaxed), "requests": self.requests.load(Relaxed), "fetchedBytes": self.fetched.load(Relaxed),
            "notFound": self.not_found.load(Relaxed), "retries": self.retries.load(Relaxed), "refused": *self.refused.lock().unwrap(),
            "lastRefreshAgeMs": self.checked.age_ms(), "lastRefreshError": *self.refresh_error.lock().unwrap(), "refreshTooSlow": *self.too_slow.lock().unwrap(),
            "wire": self.bucket.wire().json(), "copy": self.copy().map(|c| c.json()),
            "cache": {"bytes": cache.bytes, "limitBytes": cache.limit, "blocks": cache.blocks.len(), "evicted": cache.evicted, "blockBytes": self.block,
                      "hits": self.hits.load(Relaxed), "misses": self.misses.load(Relaxed)},
        })
    }

    fn at(&self, name: &str) -> Option<FileAt> {
        let f = self.folders.read().unwrap();
        f[0].files.get(name).or_else(|| f[1].files.get(name)).cloned()
    }

    fn get(&self, key: &str, range: Range<u64>) -> io::Result<Vec<u8>> {
        self.requests.fetch_add(1, Relaxed);
        match self.bucket.block(wire::sized(range.end - range.start, self.bucket.s3().get_range(&self.bucket.key(key), range))) {
            Ok(b) => {
                self.fetched.fetch_add(b.len() as u64, Relaxed);
                Ok(b.to_vec())
            }
            Err(object_store::Error::NotFound { .. }) => {
                self.not_found.fetch_add(1, Relaxed);
                Err(io::Error::new(io::ErrorKind::NotFound, format!("{}: {key} is not in the bucket any more (the cleanup of the writer deleted it; this reader did not refresh for longer than the writer's grace time)", self.bucket.url)))
            }
            Err(e) => Err(io::Error::other(redact::s3("GET seg", &e))),
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // Not waited for: the thread can be the one that drops the last handle.
        if let Some(c) = self.copy.get() {
            c.tell_to_stop();
        }
    }
}

/// One index of a store in a bucket, read-only (`sub`: "" for the spans, "traces/" for the traces index).
/// `meta.json` comes from the manifest shown, so both folders always show one commit point.
#[derive(Clone, Debug)]
struct S3Dir {
    r: Arc<Reader>,
    sub: &'static str,
}

#[derive(Debug)]
struct S3File {
    r: Arc<Reader>,
    key: String,
    /// `block_prefix` of the key.
    cached: String,
    len: u64,
}

impl Drop for S3File {
    fn drop(&mut self) {
        // (A lock that a panic left: the next start of the reader deletes the blocks.)
        if let Ok(mut c) = self.r.cache.lock() {
            c.close(&self.cached, self.len.div_ceil(self.r.block));
        }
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
        let name = |b: u64| format!("{}@{b}", self.cached);
        let dir = self.r.cache.lock().unwrap().dir.clone();
        let mut blocks: Vec<Option<Vec<u8>>> = (first..=last)
            .map(|b| {
                // The read is outside the lock. A block that is evicted just now reads as missing, and is fetched.
                let hit = self.r.cache.lock().unwrap().touch(&name(b));
                hit.then(|| std::fs::read(dir.join(name(b))).ok()).flatten()
            })
            .collect();
        let hits = blocks.iter().filter(|b| b.is_some()).count() as u64;
        self.r.hits.fetch_add(hits, Relaxed);
        self.r.misses.fetch_add(blocks.len() as u64 - hits, Relaxed);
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
            let data = self.r.get(&self.key, from..to)?;
            if data.len() as u64 != to - from {
                return Err(io::Error::other(format!("{}: asked for {from}..{to}, got {} bytes", self.key, data.len())));
            }
            for (k, chunk) in data.chunks(bs as usize).enumerate() {
                // A cache that cannot take the block (disk full) does not fail the read.
                let _ = self.r.cache.lock().unwrap().put(&name(first + (i + k) as u64), chunk, self.r.tmp.fetch_add(1, Relaxed));
                blocks[i + k] = Some(chunk.to_vec());
            }
            i = j;
        }
        let mut out = Vec::with_capacity(r.len());
        for (k, b) in blocks.iter().enumerate() {
            let b = b.as_ref().expect("every block is read or fetched");
            let off = (first + k as u64) * bs;
            let s = (r.start as u64).saturating_sub(off) as usize;
            let e = ((r.end as u64 - off) as usize).min(b.len());
            out.extend_from_slice(&b[s..e]);
        }
        Ok(OwnedBytes::new(out))
    }
}

fn read_only_err() -> io::Error {
    io::Error::other("a store in a bucket is read-only here")
}

impl Directory for S3Dir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let name = format!("{}{}", self.sub, path.display());
        let at = self.r.at(&name).ok_or_else(|| OpenReadError::FileDoesNotExist(path.into()))?;
        let cached = block_prefix(&at.key);
        *self.r.cache.lock().unwrap().open.entry(cached.clone()).or_default() += 1;
        Ok(Arc::new(S3File { r: self.r.clone(), key: at.key, cached, len: at.size }))
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        if path != Path::new("meta.json") {
            return Err(OpenReadError::FileDoesNotExist(path.into())); // .managed.json: only a writer keeps one
        }
        let m = self.r.current();
        Ok(if self.sub.is_empty() { &m.spans_meta } else { &m.traces_meta }.as_bytes().to_vec())
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        Ok(path == Path::new("meta.json") || self.r.at(&format!("{}{}", self.sub, path.display())).is_some())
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
    /// Readers take the meta lock while they reload. Nobody writes through this folder, so any lock is free.
    fn acquire_lock(&self, _: &Lock) -> Result<DirectoryLock, LockError> {
        Ok(DirectoryLock::from(Box::new(())))
    }
    fn watch(&self, _: WatchCallback) -> tantivy::Result<WatchHandle> {
        Ok(WatchHandle::empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_must_refresh_within_half_of_the_writers_grace_time() {
        let s = Duration::from_secs;
        // The defaults of the server: a refresh every 5 s, a grace time of 30 min.
        assert_eq!(refresh_rule(Some(s(5)), 1_800_000), None);
        // Exactly half is the limit.
        assert_eq!(refresh_rule(Some(s(900)), 1_800_000), None);
        let why = refresh_rule(Some(s(901)), 1_800_000).expect("above half of the grace time");
        assert!(why.contains("every 901s") && why.contains("30m") && why.contains("--s3-refresh 15m or less"), "{why}");
        // Not told how often it refreshes, or a writer of a build that did not write its grace time: no check.
        assert_eq!(refresh_rule(None, 2000), None);
        assert_eq!(refresh_rule(Some(s(86_400)), 0), None);
    }

    /// The segments of the store of `a_store_in_a_bucket`.
    const SEGMENTS: u64 = 3;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A store in a bucket in memory. Each text has many words of its own, and each trace is a chat whose later spans
    /// repeat the earlier texts, so with `pieces` there are words that only pointers have. `attributes`: each span has
    /// words there too, so a large word list lies between those of the texts and those of the pointers.
    fn a_store_in_a_bucket(pieces: bool, attributes: bool) -> (Arc<crate::testing::Faulty>, Arc<Bucket>, Folder) {
        let (s3, bucket) = crate::testing::Faulty::bucket();
        static STORES: AtomicU64 = AtomicU64::new(0); // two tests make a store at the same time
        let dir = std::env::temp_dir().join(format!("magpie-term-{}-{}", std::process::id(), STORES.fetch_add(1, Relaxed)));
        let p = crate::prepare(&bucket, &dir.join("store"), crate::WriterOptions { take_over: true, upload_interval: Duration::from_millis(10), ..Default::default() }).unwrap();
        let store = Store::open(&dir.join("store"), magpiedb::Options { durability: magpiedb::Durability::None, commit_interval: None, pieces, ..Default::default() }).unwrap();
        let up = p.attach(&store).unwrap();
        let mut x = 7u64;
        let mut text = |words: usize| {
            let mut t = String::new();
            for _ in 0..words {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                t.push_str(&format!("w{:x} ", x >> 24));
            }
            t
        };
        for part in 0..SEGMENTS {
            let mut spans = Vec::new();
            for t in 0..12 {
                let (mut chat, trace) = (format!("needle{part} common words here. "), format!("t{part}-{t}"));
                for i in 0..5i64 {
                    let (ask, answer) = (text(700), text(700));
                    chat.push_str(&ask);
                    let mut s = magpiedb::Span::new(trace.clone(), format!("s{i}"), "agent_run", 1_700_000_000_000 + i);
                    (s.input, s.output) = (chat.clone(), answer.clone());
                    s.attributes = attributes.then(|| serde_json::json!({"a": text(400).split_whitespace().collect::<Vec<_>>()}));
                    spans.push(s);
                    chat.push_str(&answer);
                }
            }
            store.write(spans).unwrap();
            store.commit().unwrap();
        }
        up.wait_uploaded(Duration::from_secs(60)).unwrap();
        drop(store);
        up.finish().unwrap();
        (s3, bucket, Folder(dir))
    }

    /// The first count of a text with an empty cache reads the word lists of each segment with one request, with
    /// `pieces` and without (F220). Before: three requests for a segment without `pieces`, four to six with them.
    #[test]
    fn a_cold_text_count_reads_the_word_lists_of_a_segment_with_one_request() {
        for (pieces, attributes) in [(false, false), (true, false), (false, true), (true, true)] {
            let (s3, bucket, dir) = a_store_in_a_bucket(pieces, attributes);
            let terms: u64 = bucket.newest().unwrap().unwrap().0.files.iter().filter(|(n, _)| n.ends_with(".term") && !n.contains('/')).map(|(_, at)| at.size).sum();
            for (i, (text, found)) in [(r#"{"words":"common"}"#, 180), (r#"{"phrase":"common words"}"#, 180), (r#"{"contains":"eedle1"}"#, 60)].into_iter().enumerate() {
                let f: magpiedb::Filter = serde_json::from_str(&format!(r#"{{"text":{text}}}"#)).unwrap();
                // A small block: the parts of a list are in blocks of their own, as in a large store. A cache smaller
                // than one word list: nothing may be fetched twice because of it.
                for (block_bytes, cache_bytes) in [(256 << 10, 1 << 30), (8 << 10, 1 << 30), (8 << 10, 64 << 10)] {
                    let what = format!("pieces {pieces}, attributes {attributes}, {text}, blocks of {block_bytes}, a cache of {cache_bytes}");
                    let opts = ReaderOptions { block_bytes, cache_bytes, refresh: None };
                    let cache = dir.0.join(format!("cache-{i}-{block_bytes}-{cache_bytes}"));
                    let r = Reader::open(&bucket, &cache, opts.clone()).unwrap();
                    let store = r.store().unwrap();
                    assert_eq!(store.segment_count(), SEGMENTS as usize, "{what}");
                    let before = r.counters();
                    s3.take_gets();
                    assert_eq!(store.count(&f).unwrap(), found, "{what}");
                    let after = r.counters();
                    let gets = s3.take_gets();
                    assert_eq!(gets.len() as u64, after.0 - before.0, "{what}");
                    let lists: Vec<_> = gets.iter().filter(|(k, _)| k.ends_with(".term")).collect();
                    // The large list of the attributes is not read for the lists on its two sides: two requests.
                    let most = if pieces && attributes { 2 * SEGMENTS } else { SEGMENTS };
                    assert!(lists.len() as u64 <= most, "{what}: {} requests for the word lists: {lists:?}", lists.len());
                    // No block twice, and never more than the files.
                    let bytes: u64 = lists.iter().map(|(_, at)| at.end - at.start).sum();
                    assert!(bytes <= terms, "{what}: {bytes} bytes of files of {terms}");
                    // At most what a count with no `pieces` cost before, for every kind of text: 3 for a segment.
                    if block_bytes == 256 << 10 {
                        assert!(after.0 - before.0 <= 3 * SEGMENTS, "{what}: {gets:?}");
                    }
                    // The second count asks the bucket for nothing, and the cache keeps its limit.
                    assert_eq!(store.count(&f).unwrap(), found, "{what}");
                    assert_eq!(r.counters(), after, "{what}: a warm count made a request");
                    let on_disk: u64 = std::fs::read_dir(&cache).unwrap().map(|e| e.unwrap()).filter(|e| e.file_name() != CACHE_NOTE).map(|e| e.metadata().unwrap().len()).sum();
                    assert!(on_disk <= cache_bytes, "{what}: {on_disk} bytes in the cache");
                    // A new process with the folder of this one finds every block in it.
                    if cache_bytes == 1 << 30 {
                        drop((store, r));
                        let r = Reader::open(&bucket, &cache, opts).unwrap();
                        let store = r.store().unwrap();
                        s3.take_gets();
                        assert_eq!(store.count(&f).unwrap(), found, "{what}");
                        assert_eq!(s3.take_gets(), [], "{what}: the blocks were in the folder");
                    }
                }
            }
        }
    }

    /// A count of a text and a trace id reads the word lists of the segment of that trace, not those of every segment: the
    /// text of a count alone is asked of all of them (`Ask::every_text` in the core).
    #[test]
    fn a_cold_text_count_of_one_trace_does_not_read_the_words_of_every_segment() {
        for (pieces, attributes) in [(false, false), (true, false), (true, true)] {
            let (s3, bucket, dir) = a_store_in_a_bucket(pieces, attributes);
            for (i, text) in [r#"{"words":"common"}"#, r#"{"phrase":"common words"}"#, r#"{"contains":"eedle1"}"#].into_iter().enumerate() {
                let [alone, one_trace] = [("", 0), (r#","traceId":"t1-2""#, 1)].map(|(and, k)| {
                    let f: magpiedb::Filter = serde_json::from_str(&format!(r#"{{"text":{text}{and}}}"#)).unwrap();
                    let opts = ReaderOptions { block_bytes: 8 << 10, cache_bytes: 1 << 30, refresh: None };
                    let r = Reader::open(&bucket, &dir.0.join(format!("trace-{i}-{k}")), opts).unwrap();
                    let store = r.store().unwrap();
                    s3.take_gets();
                    let found = store.count(&f).unwrap();
                    assert!(if k == 1 { found == 5 } else { found >= 60 }, "{text}{and}: {found}");
                    s3.take_gets().iter().filter(|(key, _)| key.ends_with(".term")).map(|(_, at)| at.end - at.start).sum::<u64>()
                });
                assert!(one_trace * 2 < alone, "pieces {pieces}, attributes {attributes}, {text}: {one_trace} bytes of word lists with a trace id, {alone} without");
            }
        }
    }

    /// The files of the blocks in a cache dir: `block_prefix` and the bytes on the disk.
    fn on_disk(cache: &Path) -> (HashSet<String>, u64) {
        let (mut files, mut bytes) = (HashSet::new(), 0);
        for e in std::fs::read_dir(cache).unwrap().map(|e| e.unwrap()).filter(|e| e.file_name() != CACHE_NOTE) {
            files.insert(e.file_name().to_str().unwrap().rsplit_once('@').unwrap().0.to_string());
            bytes += e.metadata().unwrap().len();
        }
        (files, bytes)
    }

    fn named(m: &Manifest) -> HashSet<String> {
        m.files.values().map(|at| block_prefix(&at.key)).collect()
    }

    /// The cache holds blocks of files of `m` only, and counts what is on the disk.
    fn holds_only(r: &Reader, cache: &Path, m: &Manifest, what: &str) {
        let (files, bytes) = on_disk(cache);
        assert_eq!(files.difference(&named(m)).collect::<Vec<_>>(), Vec::<&String>::new(), "{what}: blocks of files that manifest {} does not name", m.n);
        let c = r.cache.lock().unwrap();
        assert_eq!((c.bytes, c.blocks.len()), (bytes, c.by_use.len()), "{what}: the count of the cache and the folder");
    }

    /// Puts a manifest in the bucket that names the files of `m` that `f` says, as a writer does after a purge or a merge.
    /// (The two `meta.json` stay: these tests ask the cache, not the store.)
    fn next_manifest(bucket: &Bucket, m: &Manifest, f: impl Fn(&str) -> bool) -> Manifest {
        let mut next = Manifest { n: bucket.newest().unwrap().unwrap().0.n + 1, ..m.clone() };
        next.files.retain(|name, _| f(name));
        assert!(bucket.put_manifest(&next).unwrap());
        next
    }

    const SMALL: ReaderOptions = ReaderOptions { cache_bytes: 1 << 30, block_bytes: 8 << 10, refresh: None };

    /// Reads all of a file through the folder of the reader. The handle: as a query that runs has it.
    fn read(r: &Arc<Reader>, name: &str) -> (Arc<dyn FileHandle>, Vec<u8>) {
        let h = S3Dir { r: r.clone(), sub: "" }.get_file_handle(Path::new(name)).unwrap();
        let bytes = h.read_bytes(0..h.len()).unwrap().to_vec();
        (h, bytes)
    }

    /// The largest `.store` file of the spans: many blocks.
    fn a_large_file(m: &Manifest) -> (String, FileAt) {
        m.files.iter().filter(|(n, _)| n.ends_with(".store") && !n.contains('/')).max_by_key(|(_, at)| at.size).map(|(n, at)| (n.clone(), at.clone())).unwrap()
    }

    /// A query runs on a file while the reader moves to a manifest without it, and the object goes from the bucket:
    /// the query reads its blocks from the cache as before, with no error. When it ends, the blocks go.
    #[test]
    fn a_query_of_the_old_manifest_keeps_its_blocks_until_it_ends() {
        let (s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let cache = dir.0.join("cache");
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        let (name, at) = a_large_file(&r.current());
        let (query, bytes) = read(&r, &name);
        let (second, _) = read(&r, &name);
        assert!(at.size > 5 * r.block && bytes == s3.bytes(&at.key).unwrap());
        let m = next_manifest(&bucket, &r.current(), |n| n != name);
        assert!(r.look().unwrap() && r.show());
        bucket.delete(&[at.key.clone()]).unwrap();
        // (`[..]` and not `assert_eq!`: a failure must not print a file.)
        assert!(query.read_bytes(0..query.len()).unwrap()[..] == bytes[..], "the bytes of the open file changed");
        assert_eq!(r.not_found(), 0);
        drop(second);
        assert!(query.read_bytes(0..query.len()).unwrap()[..] == bytes[..], "another query ended, and this one lost its blocks");
        assert_eq!(r.not_found(), 0);
        drop(query);
        holds_only(&r, &cache, &m, "after the last query");
        // A query that opens the file late, from the manifest before (`Reader::at`): its error is the one for a deleted
        // object, which `Reader::query` answers with the newest manifest.
        let late = S3Dir { r: r.clone(), sub: "" }.get_file_handle(Path::new(&name)).unwrap();
        assert_eq!(late.read_bytes(0..10).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(r.not_found(), 1);
    }

    /// A block that a query of the old manifest fetches after the move goes too, with the query.
    #[test]
    fn a_block_that_is_fetched_after_the_move_goes_with_its_query() {
        let (s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let cache = dir.0.join("cache");
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        let (name, at) = a_large_file(&r.current());
        let query = S3Dir { r: r.clone(), sub: "" }.get_file_handle(Path::new(&name)).unwrap();
        query.read_bytes(0..10).unwrap();
        let m = next_manifest(&bucket, &r.current(), |n| n != name);
        assert!(r.look().unwrap() && r.show());
        assert!(query.read_bytes(0..query.len()).unwrap()[..] == s3.bytes(&at.key).unwrap()[..]);
        assert!(on_disk(&cache).0.contains(&block_prefix(&at.key)), "the test fetched no block after the move");
        drop(query);
        holds_only(&r, &cache, &m, "after the query");
    }

    /// Eight threads read files while manifests that name them and do not name them follow one another: every read
    /// gives the bytes of the object, and at the end the cache holds only what the newest manifest names. A file that a
    /// manifest names again has its blocks fetched again.
    #[test]
    fn reads_while_the_manifests_change_give_the_right_bytes() {
        let (s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let cache = dir.0.join("cache");
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        let whole = r.current();
        let (name, at) = a_large_file(&whole);
        let want = s3.bytes(&at.key).unwrap();
        let (stop, reads) = (AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|scope| {
            for k in 0..8usize {
                let (r, name, want, stop, reads) = (&r, &name, &want, &stop, &reads);
                scope.spawn(move || {
                    while stop.load(Relaxed) == 0 {
                        // (Two manifests in a row do not name it: the file cannot be opened then, as before.)
                        let Ok(h) = (S3Dir { r: r.clone(), sub: "" }).get_file_handle(Path::new(name)) else { continue };
                        for from in (k * 100..want.len()).step_by(20_000) {
                            let to = (from + 9_000).min(want.len());
                            assert!(h.read_bytes(from..to).unwrap()[..] == want[from..to], "wrong bytes at {from}..{to}");
                        }
                        reads.fetch_add(1, Relaxed);
                    }
                });
            }
            for round in 0..60 {
                next_manifest(&bucket, &whole, |n| n != name || round % 3 == 0);
                assert!(r.look().unwrap() && r.show());
                std::thread::sleep(Duration::from_millis(2));
            }
            stop.store(1, Relaxed);
        });
        assert!(reads.load(Relaxed) > 20, "{} reads", reads.load(Relaxed));
        assert_eq!(r.not_found(), 0);
        holds_only(&r, &cache, &r.current(), "after the reads");
        assert!(!r.current().files.contains_key(&name) && !on_disk(&cache).0.contains(&block_prefix(&at.key)));
        next_manifest(&bucket, &whole, |_| true);
        assert!(r.look().unwrap() && r.show());
        assert!(read(&r, &name).1 == want && on_disk(&cache).0.contains(&block_prefix(&at.key)));
        assert!(r.cache.lock().unwrap().open.is_empty(), "a closed file is still counted as open");
    }

    /// A reader that starts on the cache dir of an earlier one, after the bucket moved on. The blocks of the files that
    /// are still named stay and are not fetched again. A file that is no block is not touched.
    #[test]
    fn a_start_lets_go_of_what_the_newest_manifest_does_not_name() {
        let (s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let cache = dir.0.join("cache");
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        let old = r.current();
        let (name, _) = a_large_file(&old);
        let other = old.files.keys().find(|n| n.ends_with(".store") && !n.contains('/') && **n != name).unwrap().clone();
        read(&r, &name);
        let stays = read(&r, &other).1;
        drop(r);
        std::fs::write(cache.join("notes"), "of a person").unwrap();
        let m = next_manifest(&bucket, &old, |n| n != name);
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        assert!(cache.join("notes").exists());
        std::fs::remove_file(cache.join("notes")).unwrap();
        r.cache.lock().unwrap().remove("notes");
        holds_only(&r, &cache, &m, "after the start");
        s3.take_gets();
        assert!(read(&r, &other).1 == stays);
        assert_eq!(s3.take_gets(), [], "blocks of a file that is still named were fetched again");
    }

    /// While a full copy answers, the store of the bucket stands still with its files open: their blocks go too when the
    /// newest manifest does not name them, also those that a query of before fetches again.
    #[test]
    fn the_cache_lets_go_of_open_files_while_a_copy_answers() {
        let (_s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let cache = dir.0.join("cache");
        let r = Reader::open(&bucket, &cache, SMALL).unwrap();
        let store = r.store().unwrap();
        let old = r.current();
        let (name, at) = a_large_file(&old);
        let (query, bytes) = read(&r, &name);
        r.keep_copy(&dir.0.join("copy"), CopyOptions { min_free_bytes: Some(0), ..Default::default() }).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(60);
        while !r.copy().unwrap().answers {
            assert!(std::time::Instant::now() < end, "the copy does not answer: {:?}", r.copy());
            std::thread::sleep(Duration::from_millis(5));
        }
        let m = next_manifest(&bucket, &old, |n| n != name);
        assert!(r.refresh(&store).unwrap());
        assert!(r.copy().unwrap().answers && r.manifest() == old.n, "the copy does not answer, or the store of the bucket moved");
        holds_only(&r, &cache, &m, "while the copy answers");
        assert!(query.read_bytes(0..query.len()).unwrap()[..] == bytes[..]);
        assert!(on_disk(&cache).0.contains(&block_prefix(&at.key)), "the query of before fetched nothing");
        r.refresh(&store).unwrap();
        holds_only(&r, &cache, &m, "after a query of before");
        // With nothing new, a refresh does not go through the blocks here either: it would delete this one.
        r.cache.lock().unwrap().add("no-such-file@0".into(), 1);
        r.refresh(&store).unwrap();
        assert!(r.cache.lock().unwrap().blocks.contains_key("no-such-file@0"), "a refresh with nothing new went through the cache");
        r.stop_copy();
    }

    /// A refresh with nothing new does not go through the blocks.
    #[test]
    fn a_refresh_with_nothing_new_does_not_walk_the_cache() {
        let (_s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let r = Reader::open(&bucket, &dir.0.join("cache"), SMALL).unwrap();
        let store = r.store().unwrap();
        // A block that a walk would delete.
        r.cache.lock().unwrap().add("no-such-file@0".into(), 1);
        for _ in 0..3 {
            assert!(!r.refresh(&store).unwrap());
            assert!(r.cache.lock().unwrap().blocks.contains_key("no-such-file@0"), "a refresh with nothing new went through the cache");
        }
        next_manifest(&bucket, &r.current(), |_| true);
        assert!(r.refresh(&store).unwrap());
        assert!(!r.cache.lock().unwrap().blocks.contains_key("no-such-file@0"));
    }

    /// REVIEW (not a benchmark, one machine): how long `keep` and the last `close` hold the lock of the cache, which
    /// every read of every query takes. `cargo test --release -p magpie-s3 --lib review_ -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn review_how_long_keep_holds_the_lock() {
        let (_s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let m = bucket.newest().unwrap().unwrap().0;
        let named_file = block_prefix(&m.files.values().next().unwrap().key);
        // (64 bytes each: the cost of the list and of the removal of a small file. The last row: 1 GiB of 1 MiB blocks.)
        for (blocks, size) in [(1_000u64, 64usize), (100_000, 64), (1024, 1 << 20)] {
            for gone in [blocks / 2, blocks] {
                let at = dir.0.join(format!("keep-{blocks}-{gone}-{size}"));
                std::fs::create_dir_all(&at).unwrap();
                // Blocks of 100 files; `gone` of them belong to files that the manifest does not name.
                for b in 0..blocks {
                    let name = if b < gone { format!("old{}.store@{}", b % 100, b / 100) } else { format!("{named_file}@{b}") };
                    std::fs::write(at.join(name), vec![7u8; size]).unwrap();
                }
                let t = std::time::Instant::now();
                let mut c = Cache::open(&at, 1 << 40).unwrap();
                let open = t.elapsed();
                // A query thread that only asks the list (`touch`), as each block of each read does: its longest wait.
                let c = {
                    assert_eq!(c.blocks.len() as u64, blocks);
                    let shared = Arc::new(Mutex::new(c));
                    let (stop, longest) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
                    let t2 = { let (shared, stop, longest) = (shared.clone(), stop.clone(), longest.clone()); std::thread::spawn(move || while stop.load(Relaxed) == 0 {
                        let t = std::time::Instant::now();
                        shared.lock().unwrap().touch("no-such@0");
                        longest.fetch_max(t.elapsed().as_micros() as u64, Relaxed);
                        std::thread::sleep(Duration::from_micros(200));
                    }) };
                    std::thread::sleep(Duration::from_millis(20));
                    longest.store(0, Relaxed);
                    let t = std::time::Instant::now();
                    shared.lock().unwrap().keep(&Manifest { n: m.n + 1, ..m.clone() }, false);
                    let keep = t.elapsed();
                    std::thread::sleep(Duration::from_millis(5));
                    stop.store(1, Relaxed);
                    t2.join().unwrap();
                    println!("REVIEW-KEEP blocks {blocks} of {size} bytes, to let go {gone}: Cache::open {:.1} ms, keep {:.1} ms, the longest wait of a read for the lock {:.1} ms", open.as_secs_f64() * 1e3, keep.as_secs_f64() * 1e3, longest.load(Relaxed) as f64 / 1e3);
                    shared
                };
                assert_eq!(c.lock().unwrap().blocks.len() as u64, blocks - gone);
                // A second keep with nothing to let go of, but a new manifest: the walk alone.
                let t = std::time::Instant::now();
                c.lock().unwrap().keep(&Manifest { n: m.n + 2, ..m.clone() }, false);
                println!("REVIEW-KEEP blocks {}, to let go 0 (the walk alone): keep {:.2} ms", blocks - gone, t.elapsed().as_secs_f64() * 1e3);
            }
        }
        // The last close of a file that the manifest does not name: one lookup per block of the FILE, cached or not.
        for (size, block) in [(10u64 << 30, 256u64 << 10), (10 << 30, 8 << 10), (100 << 30, 8 << 10)] {
            let mut c = Cache::open(&dir.0.join("keep-1000-1000-64"), 1 << 40).unwrap();
            c.open.insert("old-file.store".into(), 1);
            let t = std::time::Instant::now();
            c.close("old-file.store", size.div_ceil(block));
            println!("REVIEW-CLOSE a file of {} GiB with blocks of {} KiB, none cached: the last close holds the lock {:.1} ms", size >> 30, block >> 10, t.elapsed().as_secs_f64() * 1e3);
        }
    }

    /// REVIEW: `Reader::store` calls `show` without the lock of the refresh. Two `show` at once: the folders can show
    /// the newer manifest while `named` of the cache is of the older one.
    #[test]
    #[ignore]
    fn review_two_shows_at_once() {
        let (_s3, bucket, dir) = a_store_in_a_bucket(false, false);
        let r = Reader::open(&bucket, &dir.0.join("cache"), SMALL).unwrap();
        let whole = r.current();
        let (name, _) = a_large_file(&whole);
        let mut behind = 0;
        for round in 0..300 {
            let m = next_manifest(&bucket, &whole, |n| n != name || round % 2 == 0);
            *r.newest.lock().unwrap() = Arc::new(m);
            let m2 = next_manifest(&bucket, &whole, |n| n != name || round % 2 == 1);
            std::thread::scope(|s| {
                s.spawn(|| r.show());
                s.spawn(|| {
                    *r.newest.lock().unwrap() = Arc::new(m2.clone());
                    r.show()
                });
            });
            let c = r.cache.lock().unwrap();
            if c.manifest != r.current().n {
                behind += 1;
            }
        }
        println!("REVIEW-SHOWS in {behind} of 300 rounds the cache kept the files of an older manifest than the folders show");
    }
}
