//! The writer side: start from the bucket, hold the store, upload commits, delete old objects.
//!
//! 1. `prepare(bucket, dir, options)`, before the store opens: decides if this folder may write to this prefix,
//!    downloads the store when the folder is empty, and takes the store with a manifest of its own.
//! 2. `Store::open(dir)`, as always.
//! 3. `Prepared::attach(&store)`: the store's commit hook hands each commit point to the uploader thread.
//! 4. After the store is closed: `Uploader::finish`, the last upload.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use futures::{StreamExt, TryStreamExt};
use magpiedb::{CommitPoint, Store};
use object_store::buffered::BufWriter;
use object_store::ObjectStoreExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::{now_ms, plant, Bucket, FileAt, Manifest, Res, MANIFEST_FORMAT};

#[derive(Clone, Debug)]
pub struct WriterOptions {
    /// At most one upload per this time. A longer time: fewer requests, and more lost when the disk is lost.
    pub upload_interval: Duration,
    /// A new writer does not start while the newest manifest is younger than this, unless it takes over. An idle
    /// writer makes a manifest every half of it.
    pub lease: Duration,
    /// Start although another writer may hold the store. That writer stops at its next upload.
    pub take_over: bool,
    /// An object that no manifest needs is deleted only this long after it stopped being needed.
    pub gc_grace: Duration,
    /// How often the cleanup runs.
    pub gc_interval: Duration,
}

impl Default for WriterOptions {
    fn default() -> Self {
        WriterOptions {
            upload_interval: Duration::from_secs(10),
            lease: Duration::from_secs(60),
            take_over: false,
            gc_grace: Duration::from_secs(30 * 60),
            gc_interval: Duration::from_secs(10 * 60),
        }
    }
}

/// The small file in the store folder that says which bucket the folder belongs to.
const NOTE: &str = "s3-writer.json";
/// Held by the one process that writes this folder to a bucket, from `prepare` until it ends.
const LOCK: &str = "s3-writer.lock";
/// In the folder while a download from the bucket is not finished.
const RESTORING: &str = magpiedb::internals::UNFINISHED_DOWNLOAD;
/// How often a writer that starts looks again when another writer made the next manifest first.
const CLAIM_ROUNDS: usize = 20;
/// Files uploaded or downloaded at once.
const PARALLEL: usize = 8;

/// What a store folder knows about its bucket.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Note {
    url: String,
    /// The writer ids of this folder: the writer that made the newest manifest when this folder last started, and
    /// the id of that start. The newest manifest in the bucket is by one of them as long as no other folder wrote.
    ids: Vec<String>,
    /// The last manifest this folder knows of. None: it never saw one.
    manifest: Option<u64>,
}

fn read_note(dir: &Path) -> Res<Option<Note>> {
    match std::fs::read(dir.join(NOTE)) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b).map_err(|e| format!("{}: cannot be read: {e}", dir.join(NOTE).display()))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `durable`: on stable storage when this returns (before a manifest that depends on it is made).
fn write_note(dir: &Path, note: &Note, durable: bool) -> Res<()> {
    let tmp = dir.join(format!("{NOTE}.tmp"));
    let f = File::create(&tmp)?;
    serde_json::to_writer(&f, note)?;
    if durable {
        f.sync_all()?;
    }
    drop(f);
    std::fs::rename(&tmp, dir.join(NOTE))?;
    Ok(())
}

/// A random id: 32 hex digits.
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let r = || std::collections::hash_map::RandomState::new().build_hasher().finish(); // a new random key each call
    format!("{:016x}{:016x}", r() ^ now_ms() as u64, r() ^ u64::from(std::process::id()))
}

/// The write-log number of the last commit of the store in `dir` (from the payload of its `meta.json`).
fn local_seq(dir: &Path) -> Res<u64> {
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("meta.json"))?)?;
    let Some(payload) = meta["payload"].as_str() else { return Ok(0) };
    Ok(serde_json::from_str::<serde_json::Value>(payload)?["wal_seq"].as_u64().unwrap_or(0))
}

/// Nothing in it but the lock file of `prepare` and the writer lock of the store folder (an empty file that
/// `magpiedb::internals::writer_lock` makes; `prepare` holds it while it looks).
fn is_empty(dir: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(d) => Ok(d.flatten().all(|e| e.file_name() == LOCK || e.file_name() == ".magpie-writer.lock")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

/// Downloads the store of manifest `m` into `dir`, which must be empty or hold a download that did not finish.
/// After it the folder is a store. The whole of it runs under the writer lock of the folder: a store that is open
/// there as a writer refuses it, no writer can open the folder in the middle, and the look at "is it empty" and the
/// download are one step (a store that another process made in between is never written over).
///
/// The door first (docs/DESIGN-UPGRADE.md A3): a manifest of another compatibility number is refused before the
/// folder is even made, and a folder that holds a store of another number (a download of a later build that did not
/// finish) before a byte changes.
pub fn restore(bucket: &Bucket, dir: &Path, m: &Manifest) -> Res<()> {
    m.check(&bucket.url)?;
    let _store = magpiedb::internals::writer_lock(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    magpiedb::internals::door(dir, true)?;
    if !is_empty(dir)? && !dir.join(RESTORING).exists() {
        return Err(format!("{} is not empty: a download needs an empty folder, or one where a download did not finish", dir.display()).into());
    }
    restore_locked(bucket, dir, m)?;
    restore_done_locked(dir)
}

/// Flushes a folder: the names in it are on the drive (on macOS a full flush, `F_FULLFSYNC`).
fn flush_folder(dir: &Path) -> Res<()> {
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// The download itself: every file, then both `meta.json` (the span index's last: a folder with it is whole).
/// Safe to run again on a folder where it did not finish: a file that is there with the right size is kept. `dir`
/// holds the file `s3-restoring` until `restore_done_locked`. The caller holds the writer lock of the folder.
///
/// The flush order (docs/DESIGN-UPGRADE.md B9, built in gate D): the mark and the folder are flushed BEFORE the first
/// byte of the download, so that after a power cut a folder with files of the download has the mark; each file is
/// flushed; both `meta.json`; then `traces/` and the store folder, so that the whole download is on the drive
/// before `restore_done_locked` writes the record and takes the mark away.
fn restore_locked(bucket: &Bucket, dir: &Path, m: &Manifest) -> Res<()> {
    std::fs::create_dir_all(dir)?;
    File::create(dir.join(RESTORING))?.sync_all()?;
    crate::testing::step("make mark");
    crate::testing::step("flush mark");
    flush_folder(dir)?;
    crate::testing::step("flush folder");
    std::fs::create_dir_all(dir.join("traces"))?;
    // A delete file of another writer can have the same name and other bytes: never keep one.
    let have = |name: &str, size: u64| !name.ends_with(".del") && std::fs::metadata(dir.join(name)).is_ok_and(|md| md.len() == size);
    let todo: Vec<(&String, &FileAt)> = m.files.iter().filter(|(name, at)| !have(name, at.size)).collect();
    bucket.block(
        futures::stream::iter(todo.into_iter().map(|(name, at)| async move {
            let to = dir.join(name);
            let tmp = dir.join(format!("{name}.restoring"));
            let mut body = bucket.s3().get(&bucket.key(&at.key)).await.map_err(|e| format!("{}: {}: {e}", bucket.url, at.key))?.into_stream();
            let mut f = tokio::fs::File::create(&tmp).await?;
            let mut n = 0u64;
            while let Some(chunk) = body.next().await {
                let chunk = chunk?;
                n += chunk.len() as u64;
                f.write_all(&chunk).await?;
            }
            if n != at.size {
                return Err(format!("{}: {}: {n} bytes, the manifest says {}", bucket.url, at.key, at.size).into());
            }
            f.sync_data().await?;
            drop(f);
            tokio::fs::rename(&tmp, &to).await?;
            Res::Ok(())
        }))
        .buffer_unordered(PARALLEL * 2)
        .try_collect::<Vec<()>>(),
    )?;
    crate::testing::step("download files");
    // Tantivy deletes only files that its list names (`.managed.json`): without it, the files of a segment that
    // is merged away later would stay on the disk until the next open.
    for (sub, meta) in [("traces/", &m.traces_meta), ("", &m.spans_meta)] {
        let mut managed: Vec<&str> = m.files.keys().filter_map(|n| if sub.is_empty() { (!n.contains('/')).then_some(n.as_str()) } else { n.strip_prefix(sub) }).collect();
        managed.push("meta.json");
        let mut list = serde_json::to_vec(&managed)?;
        list.push(b'\n');
        let f = File::create(dir.join(sub).join(".managed.json"))?;
        std::io::Write::write_all(&mut &f, &list)?;
        f.sync_all()?;
        let f = File::create(dir.join(sub).join("meta.json.restoring"))?;
        std::io::Write::write_all(&mut &f, meta.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(dir.join(sub).join("meta.json.restoring"), dir.join(sub).join("meta.json"))?;
        crate::testing::step(if sub.is_empty() { "write meta.json" } else { "write traces/meta.json" });
    }
    flush_folder(&dir.join("traces"))?;
    crate::testing::step("flush traces/");
    flush_folder(dir)?;
    crate::testing::step("flush folder");
    Ok(())
}

/// The download into `dir` is whole: the folder is a store from now on. Its record first (with its own flushes),
/// then the mark goes, and the folder is flushed. The caller holds the writer lock of the folder (as for the
/// download: the mark of another download must not be taken away).
fn restore_done_locked(dir: &Path) -> Res<()> {
    magpiedb::internals::write_record(dir)?;
    crate::testing::step("write record");
    std::fs::remove_file(dir.join(RESTORING))?;
    crate::testing::step("remove mark");
    flush_folder(dir)?;
    crate::testing::step("flush folder");
    Ok(())
}

/// A folder that may write to a prefix. Made by `prepare`.
pub struct Prepared {
    bucket: Arc<Bucket>,
    dir: PathBuf,
    opts: WriterOptions,
    id: String,
    epoch: u64,
    /// The newest manifest, which this writer made to take the store. None: the prefix has no manifest yet.
    last: Option<Manifest>,
    note: Note,
    /// The manifest the folder was downloaded from, if it was.
    pub restored: Option<u64>,
    _lock: File,
}

/// Before the store opens. Decides from the folder, its note and the newest manifest:
///
/// - The prefix is empty: the folder (a store or nothing) becomes the store of the prefix.
/// - The folder is empty: the store is downloaded from the newest manifest. Refused while that manifest is
///   younger than its writer's lease (another writer may be alive), unless `take_over`.
/// - The folder has a store that made the newest manifest (or took the store from the writer that made it): go on;
///   the folder has the same commits or newer ones. Refused when the folder's last commit is older than the
///   manifest (the disk was put back to an older state).
/// - The folder has a store, and the prefix has a store that is not from this folder, or that another writer
///   wrote to since: refused. One of the two would lose writes; a person must choose.
///
/// Then it takes the store: a new manifest with the same content, the next number and the next writer epoch.
/// The writer that held the store before fails at its next upload and stops.
pub fn prepare(bucket: &Arc<Bucket>, dir: &Path, opts: WriterOptions) -> Res<Prepared> {
    let id = new_id();
    let url = &bucket.url;
    let show = dir.display();
    let mut restored = None;
    // One process per folder, before anything is decided: a second one would take the store from the first.
    std::fs::create_dir_all(dir)?;
    let lock = File::create(dir.join(LOCK))?;
    lock.try_lock().map_err(|_| format!("{show}: another process writes this folder to a bucket"))?;
    // And no store may be open on the folder as a writer while this decides and downloads: a plain writer (no
    // bucket) does not know the lock above. Free again at the end of this function: `Store::open` then takes it.
    let _store = magpiedb::internals::writer_lock(dir).map_err(|e| format!("{show}: {e}"))?;
    // The local door first (docs/DESIGN-UPGRADE.md A3): a store of another compatibility number, or a folder with
    // files that are not a store, is refused before this writes anything (the probe, the note, a download, a
    // claim). A folder with a download that did not finish is taken: this finishes it.
    magpiedb::internals::door(dir, true)?;
    let mut probed = false;
    for _ in 0..CLAIM_ROUNDS {
        let note = read_note(dir)?;
        let restoring = dir.join(RESTORING).exists();
        let has_store = dir.join("meta.json").exists() && !restoring;
        let mine = note.as_ref().filter(|n| n.url == *url);
        let newest = bucket.newest()?;
        // The door on the manifest of THIS round, before its download and its claim: another writer may have made
        // a manifest of a later build since the round before.
        if let Some((m, _)) = &newest {
            m.check(url)?;
        }
        // The probe after the first manifest passed the door (on a prefix with no manifest: after the local door).
        if !probed {
            if !bucket.refuses_a_second_create(&id)? {
                return Err(format!("{url}: this S3 service does not refuse a second create of an object (PUT with If-None-Match: *). Two writers could then overwrite each other's manifests: magpie-server does not write to it.").into());
            }
            probed = true;
        }
        let Some((m, modified)) = newest else {
            if let Some(n) = mine.and_then(|n| n.manifest) {
                return Err(format!("{show} was uploaded to {url} before (manifest {n}), but {url} has no manifest now. Is it the right bucket? To upload the folder as a new store, delete {show}/{NOTE}.").into());
            }
            if restoring {
                return Err(format!("{show} holds a download from {url} that did not finish, and {url} has no manifest now. Delete the folder, or use the right bucket.").into());
            }
            let note = Note { url: url.clone(), ids: vec![id.clone()], manifest: None };
            write_note(dir, &note, true)?;
            return Ok(Prepared { bucket: bucket.clone(), dir: dir.into(), opts, id, epoch: 1, last: None, note, restored: None, _lock: lock });
        };
        // The newest manifest is by this folder: no other writer holds the store, so no lease to wait for.
        let owner = mine.is_some_and(|n| n.ids.contains(&m.writer_id));
        let own = has_store && (owner || plant("no-folder-check"));
        if has_store && !own {
            return Err(match mine {
                None => format!(
                    "{show} has a store that was not uploaded to {url}, and {url} has a store already (manifest {}). To start from the bucket, give an empty --dir. To upload this folder, give a prefix with no store.",
                    m.n
                ),
                Some(n) => format!(
                    "another writer (epoch {}) wrote to {url} after this folder's last upload (manifest {}; the bucket is at {}). The folder and the bucket now hold different writes. To go on from the bucket, give an empty --dir: what this folder wrote after its last upload is then not in the store (the folder keeps it; move it away, do not delete it). To keep this folder's store instead, upload it to a prefix with no store.",
                    m.writer_epoch,
                    n.manifest.map_or("none".into(), |k| k.to_string()),
                    m.n
                ),
            }
            .into());
        }
        if own {
            let local = local_seq(dir)?;
            if local < m.wal_seq && !plant("no-older-check") {
                return Err(format!(
                    "{show} is older than {url}: its last commit holds write {local}, manifest {} holds write {}. Was the disk put back to an older state? To start from the bucket, give an empty --dir.",
                    m.n, m.wal_seq
                )
                .into());
            }
        } else {
            if !restoring && !is_empty(dir)? {
                return Err(format!("{show} is not empty and not a store. To start from {url}, give an empty --dir.").into());
            }
            let age = now_ms() - modified;
            if !owner && age < m.lease_ms as i64 && !opts.take_over && !plant("no-lease-check") {
                return Err(format!(
                    "another writer may hold {url}: its newest manifest ({}, writer epoch {}) is {} s old, and the lease is {} s. If that writer is gone, wait for the lease to end, or start with --s3-take-over. A writer that is still alive then stops accepting writes.",
                    m.n,
                    m.writer_epoch,
                    age.max(0) / 1000,
                    m.lease_ms / 1000
                )
                .into());
            }
            match bucket.manifest(m.n.saturating_sub(1)) {
                Ok(older) if plant("restore-older") => restore_locked(bucket, dir, &older)?,
                _ => restore_locked(bucket, dir, &m)?,
            }
            restored = Some(m.n);
        }
        // Take the store: the same content, the next number. The note first: if this process stops right after
        // the manifest is made, the folder still knows that the manifest is its own.
        let note = Note { url: url.clone(), ids: vec![m.writer_id.clone(), id.clone()], manifest: Some(m.n) };
        write_note(dir, &note, true)?;
        crate::testing::before_claim();
        let claim = Manifest { n: m.n + 1, writer_epoch: m.writer_epoch + 1, writer_id: id.clone(), made_at_ms: now_ms(), lease_ms: opts.lease.as_millis() as u64, ..m.clone() };
        if bucket.put_manifest(&claim)? {
            if !own {
                restore_done_locked(dir)?;
            }
            let epoch = claim.writer_epoch;
            return Ok(Prepared { bucket: bucket.clone(), dir: dir.into(), opts, id, epoch, last: Some(claim), note, restored, _lock: lock });
        }
        // Another writer made that number first. Look again: an own folder is then refused above; an empty one
        // downloads what is new and tries the next number.
    }
    Err(format!("could not take {url} in {CLAIM_ROUNDS} tries: another writer makes manifests faster than this one can follow. Stop that writer first.").into())
}

/// What the uploader of a writer did so far. The server shows it (`GET /v1/storage`) and refuses writes when
/// `fenced` is set.
#[derive(Debug, Default)]
pub struct Status {
    pub url: String,
    pub writer_id: String,
    pub epoch: u64,
    /// The newest manifest of this writer, and the last write-log record in it.
    pub manifest: AtomicU64,
    pub wal_seq: AtomicU64,
    /// Manifests made with a new commit, and manifests made only to keep the lease.
    pub uploads: AtomicU64,
    pub renewals: AtomicU64,
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub gc_runs: AtomicU64,
    pub gc_deleted_files: AtomicU64,
    pub gc_deleted_manifests: AtomicU64,
    /// Set when another writer took the store: this writer must not accept writes any more.
    pub fenced: Mutex<Option<String>>,
    /// The last upload or cleanup that failed, until the next one that works.
    pub last_error: Mutex<Option<String>>,
}

impl Status {
    pub fn fenced(&self) -> Option<String> {
        self.fenced.lock().unwrap().clone().filter(|_| !plant("fenced-accepts-writes"))
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": "s3-writer", "url": self.url, "writerId": self.writer_id, "writerEpoch": self.epoch,
            "manifest": self.manifest.load(Relaxed), "walSeq": self.wal_seq.load(Relaxed),
            "uploads": self.uploads.load(Relaxed), "leaseRenewals": self.renewals.load(Relaxed),
            "uploadedFiles": self.files.load(Relaxed), "uploadedBytes": self.bytes.load(Relaxed),
            "gc": {"runs": self.gc_runs.load(Relaxed), "deletedFiles": self.gc_deleted_files.load(Relaxed), "deletedManifests": self.gc_deleted_manifests.load(Relaxed)},
            "fenced": self.fenced(), "lastError": *self.last_error.lock().unwrap(),
        })
    }
}

/// A commit point and those of its files that are not in the bucket yet, opened in the hook: a merge may delete a
/// file right after, but an open file stays readable (on Unix).
type Opened = (CommitPoint, Vec<(String, File)>);

/// The files in the bucket that the newest manifest names: what the hook need not open again.
type Uploaded = Arc<Mutex<HashMap<String, FileAt>>>;

fn names(cp: &CommitPoint) -> Res<Vec<String>> {
    Ok(cp.files()?.into_iter().map(|f| f.to_string_lossy().into_owned()).filter(|n| !(plant("skip-del") && n.ends_with(".del"))).collect())
}

/// The running uploader of a writer.
pub struct Uploader {
    status: Arc<Status>,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
    _lock: File,
}

impl Uploader {
    pub fn status(&self) -> Arc<Status> {
        self.status.clone()
    }

    /// Call after the store is closed: uploads its last commit and ends the thread. An error: the last commit is
    /// not in the bucket (it is on the local disk).
    pub fn finish(self) -> Res<()> {
        self.stop.store(true, Relaxed);
        self.thread.join().map_err(|_| "the uploader thread panicked")?;
        if let Some(f) = self.status.fenced() {
            return Err(f.into());
        }
        match self.status.last_error.lock().unwrap().clone() {
            Some(e) => Err(format!("the last upload failed: {e}").into()),
            None => Ok(()),
        }
    }
}

impl Prepared {
    pub fn writer_epoch(&self) -> u64 {
        self.epoch
    }

    /// Starts the uploader on the open store of the folder. When the prefix had no manifest, the store's current
    /// commit is uploaded before this returns (manifest 1): two writers that start at once on an empty prefix
    /// cannot both get it.
    pub fn attach(self, store: &Store) -> Res<Uploader> {
        let uploaded: Uploaded = Arc::new(Mutex::new(self.last.as_ref().map(|m| m.files.clone().into_iter().collect()).unwrap_or_default()));
        let (tx, rx) = mpsc::channel::<Opened>();
        let (dir, known, tx) = (self.dir.clone(), uploaded.clone(), Mutex::new(tx));
        store.on_commit(move |cp| {
            // Short: open what is new, hand it over. A file that does not open is missing from the list, and the
            // uploader then skips the point (the next point comes with the next commit).
            let Ok(all) = names(cp) else { return };
            let new: Vec<String> = {
                let known = known.lock().unwrap();
                all.into_iter().filter(|n| !known.contains_key(n)).collect()
            };
            let opened = new.into_iter().filter_map(|n| Some((File::open(dir.join(&n)).ok()?, n))).map(|(f, n)| (n, f)).collect();
            let _ = tx.lock().unwrap().send((cp.clone(), opened));
        })?;
        let status = Arc::new(Status { url: self.bucket.url.clone(), writer_id: self.id.clone(), epoch: self.epoch, ..Default::default() });
        let mut up = Up { bucket: self.bucket, dir: self.dir, opts: self.opts, id: self.id, epoch: self.epoch, last: self.last, note: self.note, uploaded, status: status.clone(), gc_files: HashMap::new() };
        match &up.last {
            Some(m) => {
                status.manifest.store(m.n, Relaxed);
                status.wal_seq.store(m.wal_seq, Relaxed);
            }
            None => {
                let first = rx.recv().map_err(|_| "the store gave no commit point")?;
                up.upload(&first).map_err(|e| match e {
                    Stop::Fenced(m) => format!("another writer started on {} at the same time: {m}", up.bucket.url),
                    Stop::Failed(e) => format!("the first upload to {} failed: {e}", up.bucket.url),
                })?;
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new().name("magpie-s3-upload".into()).spawn(move || up.run(rx, stopping))?;
        Ok(Uploader { status, stop, thread, _lock: self._lock })
    }
}

enum Stop {
    /// Another writer took the store.
    Fenced(String),
    Failed(Box<dyn std::error::Error + Send + Sync>),
}

impl<E: Into<Box<dyn std::error::Error + Send + Sync>>> From<E> for Stop {
    fn from(e: E) -> Stop {
        Stop::Failed(e.into())
    }
}

/// The uploader thread's state.
struct Up {
    bucket: Arc<Bucket>,
    dir: PathBuf,
    opts: WriterOptions,
    id: String,
    epoch: u64,
    /// The newest manifest, made by this writer.
    last: Option<Manifest>,
    note: Note,
    uploaded: Uploaded,
    status: Arc<Status>,
    /// The cleanup's memory: the object keys that each manifest it has read names. A manifest never changes.
    gc_files: HashMap<u64, Vec<String>>,
}

impl Up {
    fn run(mut self, rx: mpsc::Receiver<Opened>, stop: Arc<AtomicBool>) {
        let mut pending: Option<Opened> = None;
        // The first point that waits goes at once (a folder that is ahead of the bucket).
        let mut not_before = Instant::now();
        let mut last_put = Instant::now();
        let mut next_gc = Instant::now() + self.opts.gc_interval;
        let (mut closing, mut tries_left) = (false, 3);
        loop {
            let due = if pending.is_some() { not_before } else { not_before.max(last_put + self.opts.lease / 2) };
            // Not longer than a quarter second: `finish` must be seen soon.
            match rx.recv_timeout(due.saturating_duration_since(Instant::now()).min(Duration::from_millis(250))) {
                Ok(p) => pending = Some(p),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => closing = true, // the store is closed
            }
            closing |= stop.load(Relaxed);
            while let Ok(newer) = rx.try_recv() {
                pending = Some(newer); // what was merged or committed over meanwhile is never uploaded
            }
            let now = Instant::now();
            let res = match &pending {
                Some(p) if closing || now >= not_before => self.upload(p).map(|()| pending = None),
                None if closing => break,
                None if now >= due => self.renew(),
                _ => continue,
            };
            match res {
                Ok(()) => {
                    *self.status.last_error.lock().unwrap() = None;
                    (last_put, not_before) = (now, now + self.opts.upload_interval);
                    if now >= next_gc && !closing {
                        next_gc = now + self.opts.gc_interval;
                        if let Err(e) = self.gc() {
                            eprintln!("magpie-server: s3 cleanup failed (it runs again later): {e}");
                            *self.status.last_error.lock().unwrap() = Some(format!("cleanup: {e}"));
                        }
                    }
                }
                Err(Stop::Fenced(m)) => {
                    eprintln!("magpie-server: {m}");
                    *self.status.fenced.lock().unwrap() = Some(m);
                    break;
                }
                Err(Stop::Failed(e)) => {
                    eprintln!("magpie-server: s3 upload failed (it is tried again): {e}");
                    *self.status.last_error.lock().unwrap() = Some(e.to_string());
                    not_before = now + self.opts.upload_interval.min(Duration::from_secs(1)); // then again
                    if closing {
                        tries_left -= 1;
                        if tries_left == 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            }
        }
    }

    /// Uploads the files of a commit point that are not in the bucket, then its manifest.
    fn upload(&mut self, (cp, opened): &Opened) -> Result<(), Stop> {
        let need = names(cp)?;
        let known = self.uploaded.lock().unwrap().clone();
        let mut files = BTreeMap::new();
        let mut todo = Vec::new();
        for name in &need {
            if let Some(at) = known.get(name) {
                files.insert(name.clone(), at.clone());
            } else if let Some((_, f)) = opened.iter().find(|(n, _)| n == name) {
                let at = FileAt { key: format!("seg/{}/{name}", self.id), size: f.metadata()?.len() };
                files.insert(name.clone(), at.clone());
                todo.push((f.try_clone()?, at));
            } else {
                return Err(format!("{name}: named by commit {}, but not in the bucket and not opened: this commit is skipped", cp.wal_seq).into());
            }
        }
        let last = self.last.as_ref();
        let m = Manifest {
            format: MANIFEST_FORMAT.into(),
            n: last.map_or(0, |m| m.n) + 1,
            writer_epoch: self.epoch,
            writer_id: self.id.clone(),
            made_at_ms: now_ms(),
            lease_ms: self.opts.lease.as_millis() as u64,
            wal_seq: cp.wal_seq,
            spans_meta: String::from_utf8(cp.spans_meta.clone())?,
            traces_meta: String::from_utf8(cp.traces_meta.clone())?,
            files,
        };
        let (count, bytes) = (todo.len() as u64, todo.iter().map(|(_, at)| at.size).sum::<u64>());
        // The files first: a manifest must never name an object that is not there.
        if !plant("manifest-first") {
            self.put_files(todo)?;
            self.put(&m)?;
        } else {
            self.put(&m)?;
            self.put_files(todo)?;
        }
        *self.uploaded.lock().unwrap() = m.files.clone().into_iter().collect();
        self.status.uploads.fetch_add(1, Relaxed);
        self.status.files.fetch_add(count, Relaxed);
        self.status.bytes.fetch_add(bytes, Relaxed);
        self.done(m);
        Ok(())
    }

    fn put_files(&self, todo: Vec<(File, FileAt)>) -> Res<()> {
        let bucket = &self.bucket;
        bucket.block(
            futures::stream::iter(todo.into_iter().map(|(f, at)| async move {
                let mut f = tokio::fs::File::from_std(f);
                f.seek(std::io::SeekFrom::Start(0)).await?; // a second try of the same point
                let mut w = BufWriter::new(bucket.s3().clone(), bucket.key(&at.key)); // one PUT, or multipart for a big file
                let n = tokio::io::copy(&mut f, &mut w).await?;
                w.shutdown().await?;
                if n != at.size {
                    return Err(format!("{}: {n} bytes uploaded, the file has {}", at.key, at.size).into());
                }
                Res::Ok(())
            }))
            .buffer_unordered(PARALLEL)
            .try_collect::<Vec<()>>(),
        )?;
        Ok(())
    }

    /// Makes the next manifest. If its number is taken, another writer has the store: fenced.
    fn put(&self, m: &Manifest) -> Result<(), Stop> {
        if self.bucket.put_manifest(m)? {
            return Ok(());
        }
        let theirs = self.bucket.manifest(m.n)?;
        if theirs.writer_id == self.id {
            return Ok(()); // our own request, sent twice: the first answer was lost
        }
        Err(Stop::Fenced(format!(
            "fenced: another writer (epoch {}) took {} with manifest {}. This server (epoch {}) accepts no more writes. Its writes after manifest {} are on its local disk only, not in the store.",
            theirs.writer_epoch,
            self.bucket.url,
            m.n,
            self.epoch,
            m.n - 1
        )))
    }

    /// An idle writer: the same commit again with the next number, so that its lease stays fresh.
    fn renew(&mut self) -> Result<(), Stop> {
        let Some(last) = &self.last else { return Ok(()) };
        if plant("no-renew") {
            return Ok(());
        }
        let m = Manifest { n: last.n + 1, made_at_ms: now_ms(), ..last.clone() };
        self.put(&m)?;
        self.status.renewals.fetch_add(1, Relaxed);
        self.done(m);
        Ok(())
    }

    fn done(&mut self, m: Manifest) {
        self.status.manifest.store(m.n, Relaxed);
        self.status.wal_seq.store(m.wal_seq, Relaxed);
        self.note.manifest = Some(m.n);
        // For people and for the check at the next start. Not needed for safety: no drive flush.
        if let Err(e) = write_note(&self.dir, &self.note, false) {
            eprintln!("magpie-server: {}: cannot write {NOTE}: {e}", self.dir.display());
        }
        self.last = Some(m);
    }

    /// Deletes what no reader can need any more. A manifest is kept while it is current, and for `gc_grace` after
    /// the next one was made: a reader that loaded it has that long to move on. An object under `seg/` is deleted
    /// when no kept manifest names it and it is older than `gc_grace` (so the files of an upload that is not
    /// finished stay). Runs in the uploader thread, right after a manifest: no upload of this writer is half done.
    // ponytail: one thread for uploads and cleanup. A cleanup of very many objects delays the next upload, and the
    // lease if it takes longer than half of it; a thread of its own if that shows.
    fn gc(&mut self) -> Res<()> {
        let grace = if plant("gc-no-grace") { 0 } else { self.opts.gc_grace.as_millis() as i64 };
        let cutoff = now_ms() - grace;
        let manifests = self.bucket.manifests()?;
        let Some(&(newest, _)) = manifests.last() else { return Ok(()) };
        if Some(newest) != self.last.as_ref().map(|m| m.n) {
            return Ok(()); // another writer wrote: the next upload finds out. Delete nothing.
        }
        let kept: Vec<u64> = manifests.iter().enumerate().filter(|(i, _)| manifests.get(i + 1).is_none_or(|next| next.1 >= cutoff)).map(|(_, m)| m.0).collect();
        self.gc_files.retain(|n, _| kept.contains(n));
        let mut needed: HashSet<&str> = HashSet::new();
        for n in &kept {
            if !self.gc_files.contains_key(n) {
                let keys = self.bucket.manifest(*n)?.files.into_values().map(|at| at.key).collect();
                self.gc_files.insert(*n, keys);
            }
        }
        needed.extend(self.gc_files.values().flatten().map(String::as_str));
        let old_manifests: Vec<String> = manifests.iter().filter(|m| !kept.contains(&m.0) && m.1 < cutoff).map(|m| format!("manifest/{:020}.json", m.0)).collect();
        let mut old_files: Vec<String> = self.bucket.list("seg")?.into_iter().filter(|o| o.modified_ms < cutoff && !needed.contains(o.key.as_str())).map(|o| o.key).collect();
        // The test object of a writer that stopped in its start-up check.
        old_files.extend(self.bucket.list("probe")?.into_iter().filter(|o| o.modified_ms < cutoff).map(|o| o.key));
        // Manifests first: a manifest that is left never names a deleted object, even if this stops halfway.
        self.bucket.delete(&old_manifests)?;
        self.bucket.delete(&old_files)?;
        self.status.gc_runs.fetch_add(1, Relaxed);
        self.status.gc_deleted_manifests.fetch_add(old_manifests.len() as u64, Relaxed);
        self.status.gc_deleted_files.fetch_add(old_files.len() as u64, Relaxed);
        Ok(())
    }
}
