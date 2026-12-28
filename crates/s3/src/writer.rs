//! The writer side: start from the bucket, hold the store, upload commits, delete old objects.
//!
//! 1. `prepare(bucket, dir, options)`, before the store opens: decides if this folder may write to this prefix,
//!    downloads the store when the folder is empty, and takes the store with a manifest of its own.
//! 2. `Store::open(dir)`, as always.
//! 3. `Prepared::attach(&store)`: the store's commit hook hands each commit point to the uploader thread.
//! 4. After the store is closed: `Uploader::finish`, the last upload.
//!
//! At any time after 3: `Uploader::wait_uploaded` (or `Status::wait_uploaded`) waits until the store's current
//! commit point, or a later one, is in a manifest in the bucket (docs/S3.md, "Wait until a commit is in the bucket").

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use magpiedb::{CommitPoint, Store};
use object_store::buffered::BufWriter;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::sync::{self, Gone, SyncError, SyncOptions, Synced};
use crate::row::Row;
use crate::sink::RowSink;
use crate::{lifecycle, now_ms, packs, plant, redact, wire, Bucket, FileAt, Manifest, Moment, Res, Wire, LOG_FORMAT, MANIFEST_FORMAT};

/// A check that `prepare` asks right before each claim (`WriterOptions::before_claim`), with the manifest that the
/// claim would follow. `Err(reason)`: no claim; `prepare` returns an error that holds `reason`.
pub type BeforeClaim = Arc<dyn Fn(&Manifest) -> Result<(), String> + Send + Sync>;

/// When a write of the store returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ack {
    /// When it is in the write log on the local disk. Its commit goes to the bucket with the next upload: a disk that is
    /// lost takes the writes since the last one with it.
    #[default]
    Disk,
    /// When it is in the bucket (the log row, `row.rs`): a disk that is lost takes no write that was answered.
    Bucket,
}

#[derive(Clone)]
pub struct WriterOptions {
    /// When a write returns. `Bucket` needs `Prepared::open`.
    pub ack: Ack,
    /// With `Ack::Bucket`: the least time between two objects of the log. The writes that come meanwhile go in one object,
    /// so it is also the most requests per second for them: 4 with 250 ms.
    pub linger: Duration,
    /// With `Ack::Bucket`: the operator says that no lifecycle rule of the bucket deletes or moves an object under
    /// `<prefix>/cluster/`. For keys that may not read the rules; without it such a start is refused. A rule that the
    /// bucket shows and that covers them is refused all the same.
    pub no_lifecycle_rule: bool,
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
    /// Asked in each round of `prepare`, after that round's download (if any) and right before the claim, with the
    /// manifest that the claim would follow. `Err(reason)`: no claim, and `prepare` returns an error that holds
    /// `reason`; no manifest is made, a download of that round stays an unfinished download (the next `prepare` on the
    /// folder fetches only what is new), a folder that was behind and caught up in that round stays at the manifest that
    /// the check was asked about, and every other folder that held the store is left as it was. Not asked on a prefix
    /// with no manifest (nothing to claim). None: no check.
    ///
    /// It runs on the thread of `prepare`, which waits for it: it may block. A panic in it goes through `prepare` and
    /// leaves the folder as a refusal does.
    ///
    /// For the decision of the start, asked again at the last moment: the lock of another system (etcd, a row of a
    /// database), or `refuse_a_newer_epoch`. A download can take minutes, and another writer can take the store
    /// meanwhile, or win the race to the claim; a `prepare` that loses the claim goes round again.
    pub before_claim: Option<BeforeClaim>,
    /// What `prepare` does with an EMPTY folder when the store in the bucket has an older format that this build
    /// upgrades in place. `Never` (the default): it refuses before it changes anything. `Auto`: it downloads the store
    /// and returns `NeedsUpgrade`: the caller upgrades the folder (`magpiedb::upgrade::run`) and calls `prepare`
    /// again. (For a folder that holds an older store `prepare` returns `NeedsUpgrade` with both.)
    pub upgrade: magpiedb::Upgrade,
    /// The bytes that a download of `prepare` leaves free on the volume of the folder: give the same value as to the
    /// store (`magpiedb::Options::min_free_bytes`; None: its default). With less room the start is refused before the
    /// first byte (`SyncError::NoRoom`).
    pub min_free_bytes: Option<u64>,
}

/// The error of `prepare` for a folder whose store has an older format: nothing of the bucket was changed. Upgrade the
/// store in the folder (`magpiedb::upgrade::run`), then call `prepare` again: it takes the store in the bucket, and
/// the uploader puts the new files there. Find it with `downcast_ref` on the error.
#[derive(Debug)]
pub struct NeedsUpgrade {
    /// The manifest that the folder was downloaded from by this call, if it was empty.
    pub restored: Option<u64>,
    /// `magpiedb::Error::NeedsUpgrade`: the two numbers.
    pub error: magpiedb::Error,
}

impl std::fmt::Display for NeedsUpgrade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for NeedsUpgrade {}

impl Default for WriterOptions {
    fn default() -> Self {
        WriterOptions {
            ack: Ack::Disk,
            linger: Duration::from_millis(250),
            no_lifecycle_rule: false,
            upload_interval: Duration::from_secs(10),
            lease: Duration::from_secs(60),
            take_over: false,
            gc_grace: Duration::from_secs(30 * 60),
            gc_interval: Duration::from_secs(10 * 60),
            before_claim: None,
            upgrade: magpiedb::Upgrade::Never,
            min_free_bytes: None,
        }
    }
}

impl std::fmt::Debug for WriterOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        /// A function has no `Debug`: shown as `..`.
        struct Elided;
        impl std::fmt::Debug for Elided {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("..")
            }
        }
        f.debug_struct("WriterOptions")
            .field("ack", &self.ack)
            .field("linger", &self.linger)
            .field("no_lifecycle_rule", &self.no_lifecycle_rule)
            .field("upload_interval", &self.upload_interval)
            .field("lease", &self.lease)
            .field("take_over", &self.take_over)
            .field("gc_grace", &self.gc_grace)
            .field("gc_interval", &self.gc_interval)
            .field("before_claim", &self.before_claim.as_ref().map(|_| Elided))
            .field("upgrade", &self.upgrade)
            .field("min_free_bytes", &self.min_free_bytes)
            .finish()
    }
}

/// A check for `WriterOptions::before_claim`: the decision of the start, asked again right before each claim. It
/// notes the writer epoch of the first manifest it is asked about, and refuses a later manifest with a NEWER epoch:
/// another writer took the store while this start downloaded, or won the race to the claim. The writer that held
/// the store at the start keeps its epoch when it uploads or renews, so a start with `take_over` still takes the
/// store from it. `magpie-server` passes one to every start of a writer.
///
/// A newer epoch by an earlier start of the same folder is not another writer: its claim was on its way when it was
/// killed (ANU-156). `prepare` says so with `OWN_CLAIM`; the check must run on the thread that `prepare` calls it on.
///
/// It keeps the epoch of its first call: make a new one for each `prepare` (a clone of the options shares it).
pub fn refuse_a_newer_epoch() -> BeforeClaim {
    let first: Mutex<Option<u64>> = Mutex::new(None);
    Arc::new(move |m: &Manifest| {
        let seen = *first.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(m.writer_epoch);
        if m.writer_epoch > seen && !OWN_CLAIM.get() {
            return Err(format!("another writer took the store during this start: manifest {} has writer epoch {}, and this start saw epoch {seen} first. Only one writer can have the store. If it must be this one, stop the other one, then start this one again", m.n, m.writer_epoch));
        }
        Ok(())
    })
}

thread_local! {
    /// While `prepare` asks `before_claim`: the manifest is by this folder, and the folder is not behind it.
    static OWN_CLAIM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The small file in the store folder that says which bucket the folder belongs to.
const NOTE: &str = "s3-writer.json";
/// Held by the one process that writes this folder to a bucket, from `prepare` until it ends.
pub(crate) const LOCK: &str = "s3-writer.lock";
/// In the folder while a download from the bucket is not finished.
pub(crate) const RESTORING: &str = magpiedb::internals::UNFINISHED_DOWNLOAD;
/// How often a writer that starts looks again when another writer made the next manifest first.
const CLAIM_ROUNDS: usize = 20;
/// Files uploaded at once. (A download is of twice as many: `SyncOptions::parallel`.)
pub(crate) const PARALLEL: usize = 8;

/// What a store folder knows about its bucket. A build before a field reads the note without it, and drops it when it
/// writes the note.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub url: String,
    /// The writer ids of this folder: the id of its last start, and, when the newest manifest was by this folder at
    /// that start, the id that made it. While a start has not taken the store yet, also the ids of the starts before. The newest manifest in the bucket is by one of them as long as no other
    /// folder wrote. Never the id of another writer, also not of the one that a download followed (ANU-133). Empty: the
    /// folder is a copy (`sync`, `restore`); no writer ever took the store with it since.
    pub ids: Vec<String>,
    /// The last manifest this folder knows of. None: it never saw one.
    pub manifest: Option<u64>,
    /// The folder is a download of a manifest by this writer, of an older format, and it did not take the store yet:
    /// its upgrade runs between the download and the claim. It holds nothing that the bucket does not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_of: Option<String>,
    /// The last write and the store id of `manifest`: every write of the folder up to this one is in the bucket
    /// (`sync::not_in_the_bucket`). None: not known (a note of a build before these fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wal_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
    /// The delete files of `manifest`, name -> object key: two writers can make one name with other bytes (D62), so the
    /// name and the size of such a file in the folder do not say which one it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dels: BTreeMap<String, String>,
    /// The bucket has a log in use (`Manifest::log_in_use`): it can hold answered writes that this folder lacks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log: bool,
}

impl Note {
    /// The note of a folder that holds the store of `m` and that no writer took.
    pub fn at(url: &str, m: &Manifest) -> Note {
        let dels = m.files.iter().filter(|(name, _)| name.ends_with(".del")).map(|(name, at)| (name.clone(), at.key.clone())).collect();
        Note { url: url.into(), ids: Vec::new(), manifest: Some(m.n), download_of: None, wal_seq: Some(m.wal_seq), store_id: m.store_id.clone(), dels, log: m.log_in_use() }
    }
}

pub(crate) fn read_note(dir: &Path) -> Res<Option<Note>> {
    match std::fs::read(dir.join(NOTE)) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b).map_err(|e| format!("{}: cannot be read: {e}", dir.join(NOTE).display()))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `durable`: on stable storage when this returns (before a manifest that depends on it is made).
pub(crate) fn write_note(dir: &Path, note: &Note, durable: bool) -> Res<()> {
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

/// For a program that opens the store folder `dir` with no bucket: the bucket whose log can hold answered writes that the
/// folder lacks (the disk lost the end of its write log in a power cut). None: the folder never was the one of a writer
/// with `Ack::Bucket`, or `Ack::Disk` took every write of the log in since.
pub fn log_of_the_bucket(dir: &Path) -> Option<String> {
    // A note that cannot be read stops the next start with the bucket. Here it says nothing.
    // No id and no `download_of`: a copy, which says itself what it holds (`restore` brings the log, `sync` one manifest).
    read_note(dir).ok()?.filter(|n| n.log && (!n.ids.is_empty() || n.download_of.is_some())).map(|n| n.url)
}

/// A random id: 32 hex digits.
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let r = || std::collections::hash_map::RandomState::new().build_hasher().finish(); // a new random key each call
    format!("{:016x}{:016x}", r() ^ now_ms() as u64, r() ^ u64::from(std::process::id()))
}

/// The write-log number of the last commit of the store in `dir` (from the payload of its `meta.json`).
pub(crate) fn local_seq(dir: &Path) -> Res<u64> {
    // The files of the store: in the store folder, or in its generation after an upgrade in place.
    commit_in(&magpiedb::internals::live_folder_of_any(dir)?.join("meta.json"))
}

/// The write-log number in the payload of this `meta.json`: of the span index, or of the traces index (`traces/`).
pub(crate) fn commit_in(meta: &Path) -> Res<u64> {
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(meta)?)?;
    let Some(payload) = meta["payload"].as_str() else { return Ok(0) };
    Ok(serde_json::from_str::<serde_json::Value>(payload)?["wal_seq"].as_u64().unwrap_or(0))
}

/// Nothing in it but lock files: the one of `prepare`, the one of a reader that fills a copy, and the writer lock of the
/// store folder (an empty file that `magpiedb::internals::writer_lock` makes; `prepare` holds it while it looks).
pub(crate) fn is_empty(dir: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(d) => Ok(d.flatten().all(|e| [LOCK, ".magpie-writer.lock", crate::copy::LOCK].iter().any(|l| e.file_name() == *l))),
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
/// finish) before a byte changes. A manifest of an older number that this build upgrades in place is downloaded as it
/// is: the folder is then a store of that number, which its release opens, and this build after an upgrade.
///
/// The folder knows the bucket and the manifest after it (its note): `sync` takes it to a later manifest, and a writer
/// can start on it. For a folder that holds a store already: `sync`.
///
/// **A bucket with a log in use** (`Ack::Bucket`): the records of the log after the manifest go into the write log of the
/// folder, so the restored store has every write that was answered; its first open for writing applies them. (Until then
/// a read-only open shows the state of the manifest.) `m` must be the newest manifest or a recent one: the cleanup
/// deletes the records that the kept manifests hold. A writer does not start on such a folder: it wants an empty one.
pub fn restore(bucket: &Arc<Bucket>, dir: &Path, m: &Manifest) -> Res<()> {
    let number = m.number(&bucket.url)?;
    let _store = magpiedb::internals::writer_lock(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    magpiedb::internals::door(dir, true)?;
    if !is_empty(dir)? && !dir.join(RESTORING).exists() {
        return Err(format!("{} is not empty: a download needs an empty folder, or one where a download did not finish", dir.display()).into());
    }
    sync::fill(bucket, dir, m, &SyncOptions::default())?;
    if m.log_in_use() && !plant("restore-without-log") {
        let row = Row::new(bucket);
        let to = magpiedb::internals::live_folder_of_any(dir)?.join("wal");
        row.tail(m.wal_seq).and_then(|tail| row.download(&tail, m.wal_seq, &to)).map_err(|e| {
            format!("{}: {e}. The writer's cleanup can delete an object of the log during a download: try again with the newest manifest. {} is not a whole store", bucket.url, dir.display())
        })?;
        crate::testing::step("download log");
    }
    if number == magpiedb::internals::SCHEMA_VERSION {
        write_note(dir, &Note::at(&bucket.url, m), true)?;
        crate::testing::step("write note");
    }
    sync::finish(dir, number)
}

/// A folder that may write to a prefix. Made by `prepare`.
pub struct Prepared {
    pub(crate) bucket: Arc<Bucket>,
    pub(crate) dir: PathBuf,
    pub(crate) opts: WriterOptions,
    pub(crate) id: String,
    pub(crate) epoch: u64,
    /// The newest manifest, which this writer made to take the store. None: the prefix has no manifest yet.
    pub(crate) last: Option<Manifest>,
    /// The folder is a download with its mark still on, and its format number: the records of the bucket's log are not in
    /// it yet (`Prepared::open` puts them there, and takes the mark away).
    pub(crate) unfinished: Option<u32>,
    note: Note,
    /// The manifest the folder was downloaded from, if it was empty.
    pub restored: Option<u64>,
    /// The folder held an older state of the store, and caught up with the bucket: what that took.
    pub caught_up: Option<Synced>,
    /// The bucket holds the store with this older format number, until the first upload: the folder was upgraded in place.
    pub older: Option<u32>,
    /// `Manifest::store_id` of every manifest of this writer.
    store_id: String,
    _lock: File,
}

/// Before the store opens. Decides from the folder, its note and the newest manifest:
///
/// - The prefix is empty: the folder (a store or nothing) becomes the store of the prefix.
/// - The folder is empty: the store is downloaded from the newest manifest. Refused while that manifest is
///   younger than its writer's lease (another writer may be alive), unless `take_over`.
/// - The folder has a store that made the newest manifest: go on;
///   the folder has the same commits or newer ones.
/// - The folder is behind: another writer wrote since, or its disk was put back to an older state. It catches up when
///   every write of the folder is in the bucket (`sync`, `LocalWrites::Refuse`): only what is missing is downloaded, with
///   the same wait for the lease as for an empty folder.
/// - The folder has a store with writes that the bucket does not have, or that may not have them, and the prefix has
///   another state: refused. One of the two would lose writes; a person must choose.
///
/// Then it takes the store: a new manifest with the same content, the next number and the next writer epoch.
/// The writer that held the store before fails at its next upload and stops.
///
/// A store of an older format (docs/DESIGN-UPGRADE.md B9): the error is `NeedsUpgrade`, and nothing of the bucket was
/// changed. The caller upgrades the folder and calls this again. The claim then has the content of the older manifest,
/// so readers of the older release go on, and the first upload of the new files is the one step from the old store to
/// the new one.
pub fn prepare(bucket: &Arc<Bucket>, dir: &Path, opts: WriterOptions) -> Res<Prepared> {
    let id = new_id();
    let url = &bucket.url;
    let show = dir.display();
    let mut restored = None;
    let mut caught_up: Option<Synced> = None;
    // One process per folder, before anything is decided: a second one would take the store from the first.
    std::fs::create_dir_all(dir)?;
    let lock = File::create(dir.join(LOCK))?;
    lock.try_lock().map_err(|_| format!("{show}: another process writes this folder to a bucket"))?;
    // And no store may be open on the folder as a writer while this decides and downloads: a plain writer (no
    // bucket) does not know the lock above. Free again at the end of this function: `Store::open` then takes it.
    let _store = magpiedb::internals::writer_lock(dir).map_err(|e| format!("{show}: {e}"))?;
    // The local door first (docs/DESIGN-UPGRADE.md A3): a store of another compatibility number, or a folder with
    // files that are not a store, is refused before this writes anything (the probe, the note, a download, a
    // claim). A folder with a download that did not finish is taken: this finishes it. A store of an older number
    // that this build upgrades: the caller upgrades it first (B9), after the questions that need no upgrade.
    let mut older = match magpiedb::internals::door(dir, true) {
        Ok(()) => None,
        Err(e @ magpiedb::Error::NeedsUpgrade { .. }) => Some(e),
        Err(e) => return Err(e.into()),
    };
    let this = magpiedb::internals::SCHEMA_VERSION;
    let mut probed = false;
    // Asked once, after every refusal that needs no write in the bucket, and before the first other write (the note,
    // a download, the claim).
    let mut probe = || -> Res<()> {
        if std::mem::replace(&mut probed, true) {
            return Ok(());
        }
        if opts.ack == Ack::Bucket {
            no_rule_for_the_log(bucket, opts.no_lifecycle_rule)?;
        }
        if !bucket.refuses_a_second_create(&id)? {
            return Err(format!("{url}: this S3 service does not refuse a second create of an object (PUT with If-None-Match: *). Two writers could then overwrite each other's manifests: magpie-server does not write to it.").into());
        }
        Ok(())
    };
    for try_no in 1..=CLAIM_ROUNDS {
        if try_no > 1 {
            // At most `CLAIM_ROUNDS` lines. Without them a start that loses this race looks as if it hangs.
            eprintln!("magpie-server: {url}: another writer made a manifest during this start, so it looks again (try {try_no} of {CLAIM_ROUNDS})");
        }
        let note = read_note(dir)?;
        let restoring = dir.join(RESTORING).exists();
        let has_store = !restoring && magpiedb::internals::live_folder_of_any(dir)?.join("meta.json").exists();
        let mine = note.as_ref().filter(|n| n.url == *url);
        let Some((m, modified)) = bucket.newest()? else {
            if let Some(n) = mine.and_then(|n| n.manifest) {
                return Err(format!("{show} was uploaded to {url} before (manifest {n}), but {url} has no manifest now. Is it the right bucket? To upload the folder as a new store, delete {show}/{NOTE}.").into());
            }
            if restoring {
                return Err(format!("{show} holds a download from {url} that did not finish, and {url} has no manifest now. Delete the folder, or use the right bucket.").into());
            }
            if let Some(from) = log_of_the_bucket(dir).filter(|_| !plant("another-bucket-without-the-log")) {
                return Err(format!("the store in {show} was last written with --s3 {from} --s3-ack bucket, and {url} has no store: the first bucket can hold answered writes that this folder lacks (after a power cut), and the new one would never get them. Start it once with --s3 {from} --s3-ack disk: that takes every write from that bucket. After that the folder can go to another one. If {from} is gone for good, delete {show}/{NOTE}: the folder is then uploaded as it is. Nothing was changed.").into());
            }
            if let Some(error) = older.take() {
                return Err(NeedsUpgrade { restored: None, error }.into());
            }
            probe()?;
            let note = Note { url: url.clone(), ids: vec![id.clone()], ..Default::default() };
            write_note(dir, &note, true)?;
            return Ok(Prepared { bucket: bucket.clone(), dir: dir.into(), opts, id, epoch: 1, last: None, unfinished: None, note, restored: None, caught_up: None, older: None, store_id: new_id(), _lock: lock });
        };
        // The door on the manifest of THIS round, before its download and its claim: another writer may have made
        // a manifest of a later build since the round before.
        let number = m.number(url)?;
        // The newest manifest is by this folder: no other writer holds the store, so no lease to wait for.
        let owner = mine.is_some_and(|n| n.ids.contains(&m.writer_id));
        let mut own = has_store && (owner || plant("no-folder-check"));
        // The folder is the download of an older manifest, upgraded since, with no claim yet (`Note::download_of`).
        let download = mine.filter(|_| has_store && !own).and_then(|n| n.download_of.as_ref().map(|w| (w, n.manifest.unwrap_or(0))));
        let local = if own { local_seq(dir)? } else { 0 };
        let behind = has_store && download.is_none() && (!own || (local < m.wal_seq && !plant("no-older-check")));
        // Can the folder go to the state of the bucket with nothing lost? Some: why not.
        let stuck = if !behind {
            None
        } else if older.is_some() || number != this {
            Some("the folder and the bucket do not both have the format of this build".to_string())
        } else {
            sync::not_in_the_bucket(dir, url, note.as_ref(), &m)
        };
        if let Some((writer, n)) = download {
            if *writer != m.writer_id || local_seq(dir)? < m.wal_seq {
                return Err(format!(
                    "another writer (epoch {}) wrote to {url} while the store in {show} was upgraded: the folder is a download of manifest {n}, and the bucket is at {}. Only one writer can have the store. Nothing is lost: the folder holds only what the bucket had. Stop that writer, delete the folder {show}, and start this one again.",
                    m.writer_epoch, m.n
                )
                .into());
            }
        } else if let (Some(why), false) = (&stuck, own) {
            let in_the_log = if m.log_in_use() { " (Every write that was answered with --s3-ack bucket is in the bucket.)" } else { "" };
            return Err(match mine {
                None => format!(
                    "{show} has a store that was not uploaded to {url}, and {url} has a store already (manifest {}). To start from the bucket, give an empty --dir. To upload this folder, give a prefix with no store.",
                    m.n
                ),
                Some(n) => format!(
                    "another writer (epoch {}) wrote to {url} after this folder's last upload (manifest {}; the bucket is at {}), and the folder cannot catch up: {why}.{in_the_log} To go on from the bucket, give an empty --dir: what this folder wrote after its last upload is then not in the store (the folder keeps it; move it away, do not delete it). To keep this folder's store instead, {}upload it to a prefix with no store.",
                    m.writer_epoch,
                    n.manifest.map_or("none".into(), |k| k.to_string()),
                    m.n,
                    if n.log { format!("delete {show}/{NOTE} and ") } else { String::new() } // with the note, another bucket refuses it
                ),
            }
            .into());
        }
        if let Some(why) = &stuck {
            return Err(format!(
                "{show} is older than {url}: its last commit holds write {local}, manifest {} holds write {}. Was the disk put back to an older state, or an upgrade undone? The folder cannot catch up: {why}. To start from the bucket, give an empty --dir.",
                m.n, m.wal_seq
            )
            .into());
        }
        // From here on a folder that is behind is like an empty one: it waits for the lease of the writer before it,
        // also when that was a start of this folder. (An older copy of the folder of a writer that is alive.)
        own &= !behind;
        if !own {
            if download.is_none() && !behind && !restoring && !is_empty(dir)? {
                return Err(format!("{show} is not empty and not a store. To start from {url}, give an empty --dir.").into());
            }
            if download.is_none() && number != this && opts.upgrade == magpiedb::Upgrade::Never {
                return Err(format!(
                    "{url} holds a store that an older release of Magpie wrote (manifest {}, format version {number}); this build works with format version {this}, and {show} holds no store. Nothing was changed. Start the server again with --upgrade auto: it downloads the store, upgrades it and uploads it. Or start the release of Magpie that wrote it.",
                    m.n
                )
                .into());
            }
            let age = now_ms() - modified;
            if (!owner || behind) && age < m.lease_ms as i64 && !opts.take_over && !plant("no-lease-check") {
                return Err(format!(
                    "another writer may hold {url}: its newest manifest ({}, writer epoch {}) is {} s old, and the lease is {} s. If that writer is gone, wait for the lease to end, or start with --s3-take-over. A writer that is still alive then stops accepting writes.",
                    m.n,
                    m.writer_epoch,
                    age.max(0) / 1000,
                    m.lease_ms / 1000
                )
                .into());
            }
        }
        // The store of the folder has an older format: its upgrade comes before every step in the bucket (no lease is
        // held while it runs, and nobody waits for it).
        if let Some(error) = older.take().filter(|_| has_store) {
            return Err(NeedsUpgrade { restored: None, error }.into());
        }
        probe()?;
        if !own && download.is_none() {
            // The manifest before this one is read for the planted bug only: a normal start sends no GET for it.
            let older = if plant("restore-older") { bucket.manifest(m.n.saturating_sub(1)).ok() } else { None };
            let (from, how) = (older.as_ref().unwrap_or(&m), SyncOptions { min_free_bytes: opts.min_free_bytes, ..Default::default() });
            match if behind { sync::once(bucket, dir, from, &how) } else { sync::fill(bucket, dir, from, &how) } {
                Ok(done) if behind => {
                    let before = caught_up.take().unwrap_or_default();
                    caught_up = Some(Synced { fetched_files: before.fetched_files + done.fetched_files, fetched_bytes: before.fetched_bytes + done.fetched_bytes, ..done });
                }
                Ok(_) => {}
                // The cleanup of a writer that is alive deleted a file meanwhile: the next round has a newer manifest.
                Err(e) if e.downcast_ref::<Gone>().is_some() && bucket.newest_number()? > m.n => continue,
                Err(e) => {
                    return Err(match e.downcast_ref::<Gone>() {
                        Some(Gone(file)) => SyncError::Lost { url: url.clone(), manifest: m.n, file: file.clone() }.into(),
                        None => e,
                    })
                }
            }
            if number != this {
                // The folder is a store of the older number from here on. The note first: a start after a stop knows
                // what the folder is.
                write_note(dir, &Note { url: url.clone(), manifest: Some(m.n), download_of: Some(m.writer_id.clone()), log: m.log_in_use(), ..Default::default() }, true)?;
                sync::finish(dir, number)?;
                return Err(match magpiedb::internals::door(dir, false) {
                    Err(error @ magpiedb::Error::NeedsUpgrade { .. }) => NeedsUpgrade { restored: Some(m.n), error }.into(),
                    Err(e) => e.into(),
                    Ok(()) => format!("{show}: the download of manifest {} (format version {number}) is a store of this build", m.n).into(),
                });
            }
            if !behind {
                restored = Some(m.n);
            }
        }
        // The caller's check, after this round's download and before anything of the claim (ANU-130). Refused: no
        // manifest; a download keeps its mark (the next start fetches only what is new), a folder that caught up is at
        // this manifest (and its note says so), an own folder is as it was.
        // Asked in every round, also about a manifest of this folder's own: the caller's lock can be gone since the round
        // before. Only `refuse_a_newer_epoch` lets the late claim of a killed start of this folder pass (ANU-156).
        if let Some(check) = &opts.before_claim {
            OWN_CLAIM.set(owner && !behind);
            let answer = check(&m);
            OWN_CLAIM.set(false);
            if let Err(why) = answer {
                let kept = match (&caught_up, restored) {
                    (Some(_), _) => format!("{show} was behind, and is at this manifest now"),
                    (_, Some(_)) => format!("{show} keeps the download, unfinished: the next start fetches only what is new"),
                    _ => format!("{show} is as it was"),
                };
                return Err(format!("{url}: the check before the claim refused manifest {} (writer epoch {}): {why}. Nothing was claimed; {kept}.", m.n, m.writer_epoch).into());
            }
        }
        // Take the store: the same content, the next number. The note first: if this process stops right after
        // the manifest is made, the folder still knows that the manifest is its own. The writer of the manifest it
        // followed goes in only when that was this folder (also in a start that claimed and stopped before the mark of
        // its download was gone). After a download it is another writer, which can be alive (ANU-133: the next round,
        // or the next start, then took it for this folder and did not look at its lease).
        // The ids of the starts before this one stay until this claim is made: the claim of a start that was killed can
        // still be on its way, and land before this one (ANU-156). It is this folder's then, not another writer's.
        let mut ids = if owner || download.is_some() { mine.map_or(Vec::new(), |n| n.ids.clone()) } else { Vec::new() };
        if !ids.contains(&id) {
            ids.push(id.clone());
        }
        let mut note = Note { ids, download_of: download.map(|(w, _)| w.clone()), ..Note::at(url, &m) };
        write_note(dir, &note, true)?;
        crate::testing::before_claim();
        let store_id = m.store_id.clone().unwrap_or_else(new_id);
        let claim = Manifest { n: m.n + 1, writer_epoch: m.writer_epoch + 1, writer_id: id.clone(), made_at_ms: now_ms(), lease_ms: opts.lease.as_millis() as u64, gc_grace_ms: opts.gc_grace.as_millis() as u64, store_id: Some(store_id.clone()), ..m.clone() };
        // And it must be the newest: while this start downloaded, a writer that is alive made manifests, and its
        // cleanup may have deleted the one after `m`. That number is then free, and a claim of it takes nothing.
        if claimed(bucket, &claim)? && bucket.newest_number()? == claim.n {
            note.download_of = None; // goes with the next note: the newest manifest is by this folder now
            // An earlier claim cannot land any more: its number is taken. So the older ids can go.
            note.ids = if owner { vec![m.writer_id.clone(), id.clone()] } else { vec![id.clone()] };
            let epoch = claim.writer_epoch;
            let last = if opts.ack == Ack::Bucket && !claim.log_in_use() { with_the_log(bucket, dir, claim, &mut note)? } else { claim };
            // A download whose bucket has a log lacks the writes of it: no store opens on it before `Prepared::open`.
            let unfinished = restored.map(|_| number).filter(|_| last.log_in_use());
            if restored.is_some() && unfinished.is_none() {
                sync::finish(dir, number)?;
            }
            return Ok(Prepared { bucket: bucket.clone(), dir: dir.into(), opts, id, epoch, last: Some(last), unfinished, note, restored, caught_up, older: (number != this).then_some(number), store_id, _lock: lock });
        }
        // Another writer made that number first, or later ones. Look again: an own folder is then refused above; an
        // empty one downloads what is new and tries the next number.
    }
    Err(format!("could not take {url} in {CLAIM_ROUNDS} tries: another writer makes manifests faster than this one can follow. Stop that writer first.").into())
}

/// The bucket's log goes into use: the claim again, with the next number and `LOG_FORMAT`. From here on no build that does
/// not know the log starts on this bucket. The claim itself keeps the format that it found: a writer that is alive reads
/// it when its next manifest is refused, and an older build must be able to (it then stops, instead of trying for ever).
///
/// It must be the newest, as the first claim: a start that was paused between the two can make a number that the cleanup
/// of a later writer has deleted, and that claim takes nothing.
fn with_the_log(bucket: &Bucket, dir: &Path, claim: Manifest, note: &mut Note) -> Res<Manifest> {
    let m = Manifest { n: claim.n + 1, format: if plant("log-in-the-old-format") { MANIFEST_FORMAT } else { LOG_FORMAT }.into(), made_at_ms: now_ms(), ..claim };
    if !claimed(bucket, &m)? || (bucket.newest_number()? != m.n && !plant("second-claim-not-the-newest")) {
        return Err(format!("another writer took {} during this start (manifest {}). Only one writer can have the store", bucket.url, m.n).into());
    }
    *note = Note { ids: std::mem::take(&mut note.ids), ..Note::at(&bucket.url, &m) };
    write_note(dir, note, true)?; // before a write is answered that only the bucket is sure to have
    Ok(m)
}

/// `Ack::Bucket` before its first write in the bucket: no lifecycle rule may delete a fence of the log (`lifecycle.rs`).
fn no_rule_for_the_log(bucket: &Bucket, told_so: bool) -> Res<()> {
    let folder = bucket.key("cluster").to_string() + "/";
    let Some(s3) = &bucket.aws else { return Ok(()) }; // a bucket in memory (unit tests)
    let mut why = String::new();
    for wait in [0, 1, 2, 4] {
        std::thread::sleep(Duration::from_secs(wait));
        match bucket.block(lifecycle::ask(s3, &folder)) {
            Ok(lifecycle::Verdict::Fine) => return Ok(()),
            Ok(lifecycle::Verdict::Refused(why)) => return Err(format!("{}: {why}. Nothing was changed.", bucket.url).into()),
            Ok(lifecycle::Verdict::NotTold(_)) if told_so => return Ok(()),
            Ok(lifecycle::Verdict::NotTold(status)) => {
                return Err(format!("{}: --s3-ack bucket needs to know that no lifecycle rule of the bucket deletes objects under {folder}, and the bucket does not show its rules, or not in the form of Amazon S3 (HTTP {status}). Give the keys the right s3:GetLifecycleConfiguration. Or, when no such rule exists, start with --s3-no-lifecycle-rule. Nothing was changed.", bucket.url).into())
            }
            Err(e) => why = e,
        }
    }
    if told_so && !plant("the-flag-needs-an-answer") {
        return Ok(()); // a service that never answers this question
    }
    Err(format!("{}: the bucket does not answer the question for its lifecycle rules: {why}. Start again. Or, when no rule deletes objects under {folder}, start with --s3-no-lifecycle-rule.", bucket.url).into())
}

/// Makes the manifest that takes the store. True: it is in the bucket. False: another writer made that number.
///
/// The answer can be lost after the service made the manifest (S08): a reset, a timeout, or a 500. The same bytes are
/// then sent again to the same number (`Bucket::until_clear`), and that try is told "taken" when the first one was
/// made, or lands between the two. A lost answer must not stop a start, and "taken" must not send a writer into a
/// second round against its own manifest. So without a clear "made", the manifest under the number is read: it is this
/// claim (the writer id of a start is in no other manifest), or it is another writer's.
fn claimed(bucket: &Bucket, claim: &Manifest) -> Res<bool> {
    let lost = match bucket.put_manifest(claim) {
        Ok(true) => return Ok(true),
        Ok(false) => None,
        Err(e) => Some(e),
    };
    if plant("probe-no-read-back") {
        return lost.map_or(Ok(false), Err); // the bug of S08: a lost answer stops the start
    }
    match (bucket.manifest_if_there(claim.n), lost) {
        (Ok(Some(stored)), _) => Ok(stored.same_publication(claim)),
        // Not made, or the read failed too: the error of the claim itself.
        (_, Some(e)) => Err(e),
        // Never "look again": a try of this claim can still land, and the next round would take it for another writer's.
        (Ok(None), None) => Err(format!("manifest {} was refused as taken, and the bucket has no manifest {}. Start again.", claim.n, claim.n).into()),
        (Err(e), None) => Err(e),
    }
}

/// The answer of `Uploader::wait_uploaded`: the newest manifest of this writer in the bucket when the wait ended.
/// It holds the commit point that was current at the call, or a later one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InBucket {
    /// The number of the manifest.
    pub manifest: u64,
    /// The last write-log record that it holds.
    pub wal_seq: u64,
    /// The commit point that it was made from: 1 is the first point the store handed to the uploader (at
    /// `attach`), and each later point (a commit, a merge, a purge) is one more. 0: the manifest that took the
    /// store at the start. Counted in this process only: a number for the order of points, not a name of one.
    pub point: u64,
}

/// Why `Uploader::wait_uploaded` returned with the commit point not in the bucket. The point is on the local disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotInBucket {
    /// Another writer took the store. No later commit of this writer goes into the bucket.
    Fenced(String),
    /// The uploader has ended (`finish`, or the store was closed) before the point got into a manifest. The last
    /// error of an upload, if there was one.
    Stopped(Option<String>),
    /// The time of the wait ran out. The uploader goes on trying. The last error of an upload, if there is one now
    /// (the bucket is slow or away).
    TimedOut(Option<String>),
}

impl std::fmt::Display for NotInBucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let why = |e: &Option<String>| e.as_ref().map_or(String::new(), |e| format!(" The last upload failed: {e}"));
        match self {
            NotInBucket::Fenced(m) => write!(f, "the commit is not in the bucket: {m}"),
            NotInBucket::Stopped(e) => write!(f, "the commit is not in the bucket: the uploader stopped before it was uploaded.{}", why(e)),
            NotInBucket::TimedOut(e) => write!(f, "the commit is not in the bucket yet: the wait timed out.{}", why(e)),
        }
    }
}

impl std::error::Error for NotInBucket {}

/// The commit points of the store and the newest one that is in the bucket: what `wait_uploaded` waits on.
///
/// A record number cannot say this (D458): a merge or a purge makes a new point with the record number of
/// the point before it, and the uploader skips points (only the newest one waits). So each point the store hands
/// over gets the next number here, and a manifest counts for the point it was made from.
#[derive(Debug, Default)]
pub(crate) struct Points {
    state: Mutex<PointState>,
    news: Condvar,
}

#[derive(Debug, Default)]
struct PointState {
    /// The newest point the store handed over (0: none yet).
    handed: u64,
    /// The newest manifest of this writer that is in the bucket, and the point it was made from.
    in_bucket: InBucket,
    /// The uploader thread has ended.
    ended: bool,
}

impl Points {
    /// The store made a new commit point: its number.
    fn handed_over(&self) -> u64 {
        let mut s = self.state.lock().unwrap();
        s.handed += 1;
        s.handed
    }

    fn in_bucket(&self, now: InBucket) {
        let mut s = self.state.lock().unwrap();
        // A manifest whose answer was lost and that is found later is older than the newest one known: it never
        // takes the point back.
        let point = s.in_bucket.point.max(now.point);
        s.in_bucket = InBucket { point, ..now };
        self.news.notify_all();
    }

    /// The uploader thread has ended, or another reason to look again (a fence).
    fn wake(&self, ended: bool) {
        let mut s = self.state.lock().unwrap();
        s.ended |= ended;
        self.news.notify_all();
    }
}

/// Sets "the uploader has ended" when the thread ends, also by a panic: no waiter waits for it in vain.
struct Ended(Arc<Status>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.points.wake(true);
    }
}

/// What the uploader of a writer did so far. The server shows it (`GET /v1/storage`) and refuses writes when
/// `fenced` is set.
///
/// `manifest` and `wal_seq` say what IS in the bucket: they change only when this writer has the service's
/// answer for that manifest, or has read the manifest back from the bucket (S01). They never run ahead of it.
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
    /// The last upload or cleanup that failed, until the next one that works. Only the safe parts of an error
    /// of the service (`redact`): no URL, no answer body.
    pub last_error: Mutex<Option<String>>,
    /// When this writer last knew that its newest manifest is in the bucket (this machine's clock). While it is
    /// older than the lease, another writer may start without `--s3-take-over`.
    pub(crate) confirmed: Moment,
    /// The last write of the newest commit that the store handed to the uploader.
    pub(crate) local_wal_seq: AtomicU64,
    /// The commits that are not in the bucket yet: (last write, when the store handed it over), oldest first.
    /// At most `BEHIND` entries: the oldest one stays (how long the bucket is behind), the newest ones are
    /// taken together.
    pub(crate) behind: Mutex<VecDeque<(u64, i64)>>,
    /// The requests of this writer's `Bucket` (each try counted).
    pub(crate) wire: Option<Arc<Wire>>,
    /// The commit points and the newest one in the bucket (`wait_uploaded`).
    pub(crate) points: Points,
    /// The bucket's log is in use: manifests have `LOG_FORMAT`, and the cleanup looks after the log.
    pub(crate) log_in_use: AtomicBool,
    /// With `Ack::Bucket`: what puts each write into the log.
    pub(crate) sink: std::sync::OnceLock<Arc<RowSink>>,
}

/// The most entries of `Status::behind`.
const BEHIND: usize = 32;

impl Status {
    pub fn fenced(&self) -> Option<String> {
        self.fenced.lock().unwrap().clone().filter(|_| !plant("fenced-accepts-writes"))
    }

    /// The store made a commit point with last write `seq`. Returns the number of the point (`InBucket::point`).
    fn handed_over(&self, seq: u64) -> u64 {
        let point = self.points.handed_over();
        self.local_wal_seq.fetch_max(seq, Relaxed);
        if seq <= self.wal_seq.load(Relaxed) {
            return point; // the same commit with other files (a merge): no write waits
        }
        let mut b = self.behind.lock().unwrap();
        let full = b.len() >= BEHIND;
        match b.back_mut() {
            Some(last) if last.0 >= seq => {}
            Some(last) if full => last.0 = seq,
            _ => b.push_back((seq, now_ms())),
        }
        point
    }

    /// Manifest `n` with last write `seq`, made from commit point `point`, is in the bucket.
    fn in_bucket(&self, n: u64, seq: u64, point: u64) {
        self.manifest.store(n, Relaxed);
        self.wal_seq.store(seq, Relaxed);
        self.confirmed.set_now();
        self.behind.lock().unwrap().retain(|(s, _)| *s > seq);
        self.points.in_bucket(InBucket { manifest: n, wal_seq: seq, point });
    }

    fn fence(&self, why: String) {
        *self.fenced.lock().unwrap() = Some(why);
        self.points.wake(false);
    }

    /// The sink of the store is open: writes are answered from the bucket.
    pub(crate) fn log_is(&self, sink: Arc<RowSink>) {
        let _ = self.sink.set(sink);
    }

    /// The bucket's log holds no record that the newest manifest lacks, and this writer adds none: the next manifest says
    /// so (at once), and an older build may start on the bucket again.
    pub(crate) fn log_is_empty(&self) {
        self.log_in_use.store(false, Relaxed);
    }

    /// The last write of the newest manifest of this writer.
    pub(crate) fn in_bucket_up_to(&self) -> u64 {
        self.wal_seq.load(Relaxed)
    }

    /// Why no later commit goes into the bucket. None: the uploader works.
    pub(crate) fn stopped(&self) -> Option<String> {
        let ended = || self.points.state.lock().unwrap().ended.then(|| NotInBucket::Stopped(self.last_error.lock().unwrap().clone()).to_string());
        self.fenced().or_else(ended)
    }

    /// With `Ack::Bucket`: why this process can answer no write any more. Another writer has the store, or the log in the
    /// bucket is damaged. The process must end: the next start reads the log. None with `Ack::Disk`.
    pub fn failed(&self) -> Option<String> {
        let sink = self.sink.get()?;
        self.fenced().or_else(|| sink.failed()).filter(|_| !plant("failure-is-silent"))
    }

    /// The writes are answered from the bucket (`Ack::Bucket`).
    pub fn answers_from_the_bucket(&self) -> bool {
        self.sink.get().is_some()
    }

    /// With `Ack::Bucket`: how long the writes that are on their way to the bucket have waited for its answer.
    pub fn writes_wait(&self) -> Option<Duration> {
        self.sink.get()?.waits()
    }

    /// Waits until the commit point of the store that is current now, or a later one, is in a manifest in the
    /// bucket: the service answered for that manifest, or it was read back (a lost answer is not an upload, F88).
    /// Returns that manifest (the newest one of this writer when the wait ends).
    ///
    /// "Current now": the newest point that the store has handed to the uploader. A commit hands its point over
    /// before it returns, and so do `purge_deleted`, `delete_traces` and `close`, which commit: call this after
    /// them. Writes that no commit holds yet are not waited for (commit first). A merge or a purge that changes
    /// the files with no new write is a new point, and is waited for.
    ///
    /// Returns early with the reason when the point cannot get into the bucket any more: another writer took the
    /// store (`Fenced`), or the uploader has ended (`Stopped`). An upload that fails is tried again by the
    /// uploader and does not end the wait; at `timeout` the answer is `TimedOut`, with the last error.
    ///
    /// Blocks the thread: from async code, call it in `spawn_blocking`.
    pub fn wait_uploaded(&self, timeout: Duration) -> Result<InBucket, NotInBucket> {
        let deadline = Instant::now().checked_add(timeout); // None: no end
        let mut s = self.points.state.lock().unwrap();
        let point = s.handed;
        loop {
            if s.in_bucket.point >= point || plant("wait-answers-at-once") {
                return Ok(s.in_bucket);
            }
            if let Some(why) = self.fenced() {
                return Err(NotInBucket::Fenced(why));
            }
            if s.ended {
                return Err(NotInBucket::Stopped(self.last_error.lock().unwrap().clone()));
            }
            s = match deadline {
                None => self.points.news.wait(s).unwrap(),
                Some(end) => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(NotInBucket::TimedOut(self.last_error.lock().unwrap().clone()));
                    }
                    self.points.news.wait_timeout(s, left).unwrap().0
                }
            };
        }
    }

    /// How long the oldest commit that is not in the bucket has waited (ms). None: the bucket has every commit.
    pub fn behind_ms(&self) -> Option<i64> {
        self.behind.lock().unwrap().front().map(|(_, at)| (now_ms() - at).max(0))
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": "s3-writer", "url": self.url, "writerId": self.writer_id, "writerEpoch": self.epoch,
            "manifest": self.manifest.load(Relaxed), "walSeq": self.wal_seq.load(Relaxed),
            "localWalSeq": self.local_wal_seq.load(Relaxed).max(self.wal_seq.load(Relaxed)),
            "notUploadedForMs": self.behind_ms(), "lastManifestAgeMs": self.confirmed.age_ms(),
            "uploads": self.uploads.load(Relaxed), "leaseRenewals": self.renewals.load(Relaxed),
            "uploadedFiles": self.files.load(Relaxed), "uploadedBytes": self.bytes.load(Relaxed),
            "gc": {"runs": self.gc_runs.load(Relaxed), "deletedFiles": self.gc_deleted_files.load(Relaxed), "deletedManifests": self.gc_deleted_manifests.load(Relaxed)},
            "fenced": self.fenced(), "lastError": *self.last_error.lock().unwrap(),
            "ack": if self.sink.get().is_some() { "bucket" } else { "disk" }, "log": self.sink.get().map(|s| s.json()),
            "wire": self.wire.as_ref().map(|w| w.json()),
        })
    }
}

/// A commit point, those of its files that are not in the bucket yet, opened in the hook (a merge may delete a
/// file right after, but an open file stays readable on Unix), and the number of the point (`InBucket::point`).
type Opened = (CommitPoint, Vec<(String, File)>, u64);

/// The files in the bucket that the newest manifest names: what the hook need not open again.
type Uploaded = Arc<Mutex<HashMap<String, FileAt>>>;

/// The bytes of a local file, as far as its metadata can say: a file that was changed, or made again under the same
/// name, is another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Same {
    size: u64,
    modified: Option<std::time::SystemTime>,
    /// The device and the number of the file on it.
    #[cfg(unix)]
    file: (u64, u64),
}

impl Same {
    fn of(f: &File) -> std::io::Result<Same> {
        let md = f.metadata()?;
        Ok(Same {
            size: md.len(),
            modified: md.modified().ok(),
            #[cfg(unix)]
            file: (std::os::unix::fs::MetadataExt::dev(&md), std::os::unix::fs::MetadataExt::ino(&md)),
        })
    }
}

/// The files that the service took for a commit point whose upload then failed: object key -> which file, and when its
/// upload began (this machine's clock, as in the cleanup). The next try does not send them again (F192). Only for this
/// writer: a new one has a new id, so other keys, and starts with nothing here.
type Taken = Arc<Mutex<HashMap<String, (Same, i64)>>>;

/// The one commit point that waits for the uploader (S06). A newer point takes the place of the one that waits,
/// and the files of the older one are closed at once: however long the bucket is slow or away, the commits do
/// not pile up, and neither do their open files. (With the uploader's own point in work, at most two points
/// hold files open.) What was merged or committed over meanwhile is never uploaded.
#[derive(Default)]
struct Waiting {
    /// The point that waits, and "the store is closed".
    slot: Mutex<(Option<Opened>, bool)>,
    news: Condvar,
}

impl Waiting {
    fn put(&self, p: Opened) {
        let older = self.slot.lock().unwrap().0.replace(p);
        self.news.notify_all();
        drop(older); // its files close here, outside the lock
    }

    /// The point that waits, at the latest after `wait`. `Err`: the store is closed and no point waits.
    fn take(&self, wait: Duration) -> Result<Option<Opened>, ()> {
        let mut slot = self.slot.lock().unwrap();
        if slot.0.is_none() && !slot.1 {
            slot = self.news.wait_timeout(slot, wait).unwrap().0;
        }
        match slot.0.take() {
            Some(p) => Ok(Some(p)),
            None if slot.1 => Err(()),
            None => Ok(None),
        }
    }
}

/// The store's end of `Waiting`: it lives in the commit hook, and the store drops the hook when it is closed.
struct Feed(Arc<Waiting>);

impl Drop for Feed {
    fn drop(&mut self) {
        self.0.slot.lock().unwrap().1 = true;
        self.0.news.notify_all();
    }
}

/// The names of the files of a commit as a manifest has them: the segment files of both indexes, and its packs. Only what
/// the commit names: a file in work and a pack that no commit names never go to the bucket. Each name once.
pub(crate) fn names(cp: &CommitPoint) -> Res<Vec<String>> {
    let packs = cp.pack_files()?;
    let segments = cp.files()?.into_iter().filter(|f| !packs.contains(f)).collect::<Vec<_>>();
    Ok(segments.into_iter().chain(packs).map(|f| f.to_string_lossy().into_owned()).filter(|n| !(plant("skip-del") && n.ends_with(".del"))).collect())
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

    /// Waits until the commit point of the store that is current now, or a later one, is in a manifest in the
    /// bucket, or returns why not: `Status::wait_uploaded`. A waiter on another thread (also while `finish` runs)
    /// calls it on `status()`.
    pub fn wait_uploaded(&self, timeout: Duration) -> Result<InBucket, NotInBucket> {
        self.status.wait_uploaded(timeout)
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

    /// How long the files that the store stops to need stay in the bucket.
    pub fn gc_grace(&self) -> Duration {
        self.opts.gc_grace
    }

    /// Starts the uploader on the open store of the folder. When the prefix had no manifest, the store's current
    /// commit is uploaded before this returns (manifest 1): two writers that start at once on an empty prefix
    /// cannot both get it.
    ///
    /// Not for `Ack::Bucket`, and not for a bucket whose log is in use: `open`.
    pub fn attach(self, store: &Store) -> Res<Uploader> {
        if self.log_in_use() {
            return Err(format!("{}: the bucket has a log with answered writes, or is to have one: open the store with Prepared::open", self.bucket.url).into());
        }
        self.attach_with(store, None)
    }

    /// The start needs the log in the bucket: this one answers from it, or the one before did.
    pub(crate) fn log_in_use(&self) -> bool {
        self.opts.ack == Ack::Bucket || self.last.as_ref().is_some_and(Manifest::log_in_use)
    }

    /// `row`: the log of the bucket, when it is in use.
    pub(crate) fn attach_with(self, store: &Store, row: Option<Row>) -> Res<Uploader> {
        let uploaded: Uploaded = Arc::new(Mutex::new(self.last.as_ref().map(|m| m.files.clone().into_iter().collect()).unwrap_or_default()));
        let waiting = Arc::new(Waiting::default());
        let status = Arc::new(Status { url: self.bucket.url.clone(), writer_id: self.id.clone(), epoch: self.epoch, wire: Some(self.bucket.wire().clone()), log_in_use: row.is_some().into(), ..Default::default() });
        // The files of a commit are in the live folder of the store: the store folder, or its generation after an
        // upgrade in place (the bucket has one layout: the names of the files, with no generation).
        let (dir, known, feed, told) = (magpiedb::internals::live_folder(&self.dir)?, uploaded.clone(), Feed(waiting.clone()), status.clone());
        store.on_commit(move |cp| {
            // Short: open what is new, hand it over. A file that does not open is missing from the list, and the
            // uploader then skips the point (the next point comes with the next commit). The number of the point
            // first: a point that is not handed over is still the one a waiter after this commit waits for.
            let point = told.handed_over(cp.wal_seq);
            let Ok(all) = names(cp) else { return };
            let new: Vec<String> = {
                let known = known.lock().unwrap();
                all.into_iter().filter(|n| !known.contains_key(n)).collect()
            };
            let opened = new.into_iter().filter_map(|n| Some((File::open(dir.join(&n)).ok()?, n))).map(|(f, n)| (n, f)).collect();
            feed.0.put((cp.clone(), opened, point));
        })?;
        let mut up = Up { bucket: self.bucket, dir: self.dir, opts: self.opts, id: self.id, epoch: self.epoch, renewed: self.last.as_ref().map_or_else(Instant::now, made), last: self.last, last_point: 0, unsure: None, note: self.note, store_id: self.store_id, uploaded, taken: Taken::default(), status: status.clone(), gc_files: HashMap::new(), row };
        match &up.last {
            Some(m) => status.in_bucket(m.n, m.wal_seq, 0),
            None => {
                // The hook has run once already, with the store's current commit.
                let first = waiting.take(Duration::from_secs(60)).ok().flatten().ok_or("the store gave no commit point")?;
                up.upload(&first).map_err(|e| match e {
                    Stop::Fenced(m) => format!("another writer started on {} at the same time: {m}", up.bucket.url),
                    Stop::Failed(e) => format!("the first upload to {} failed: {e}", up.bucket.url),
                })?;
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let ended = Ended(status.clone());
        let thread = std::thread::Builder::new().name("magpie-s3-upload".into()).spawn(move || {
            let _ended = ended;
            up.run(&waiting, stopping)
        })?;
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

/// When this process made `m`, on the clock that only goes forward.
fn made(m: &Manifest) -> Instant {
    let ago = Duration::from_millis((now_ms() - m.made_at_ms).max(0) as u64);
    Instant::now().checked_sub(ago).unwrap_or_else(Instant::now)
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
    /// When `last` was made, on the clock that only goes forward (`renew_in`).
    renewed: Instant,
    /// The commit point that `last` was made from (0: the manifest of the start).
    last_point: u64,
    /// The last manifest sent with no answer (an error: it may be in the bucket all the same), and its point. At
    /// most one manifest of this writer is unknown to it (`put`).
    unsure: Option<(Manifest, u64)>,
    note: Note,
    store_id: String,
    uploaded: Uploaded,
    /// Empty but between a try that failed and the next one that works.
    taken: Taken,
    status: Arc<Status>,
    /// The cleanup's memory: the last write and the object keys of each manifest that it has read. A manifest never changes.
    gc_files: HashMap<u64, (u64, Vec<String>)>,
    /// The bucket's log, for the cleanup. None: it was not in use when this writer started.
    row: Option<Row>,
}

impl Up {
    fn run(mut self, waiting: &Waiting, stop: Arc<AtomicBool>) {
        let mut pending: Option<Opened> = None;
        // The first point that waits goes at once (a folder that is ahead of the bucket).
        let mut not_before = Instant::now();
        let mut next_gc = Instant::now() + self.opts.gc_interval;
        let (mut closing, mut tries_left) = (false, 3);
        let mut trouble = crate::trouble::Trouble::default();
        loop {
            // A manifest that says something else about the log than this writer: the next one soon, and before the end.
            // (Asked again after the wait: a start that turns the log off says so meanwhile.)
            let told = |up: &Up| up.last.as_ref().is_none_or(|m| m.format == up.format());
            let due = if pending.is_some() || !told(&self) { not_before } else { not_before.max(Instant::now() + self.renew_in()) };
            // Not longer than a quarter second: `finish` must be seen soon.
            match waiting.take(due.saturating_duration_since(Instant::now()).min(Duration::from_millis(250))) {
                // The newest point: it takes the place of one that failed before (its files close here).
                Ok(Some(p)) => pending = Some(p),
                Ok(None) => {}
                Err(()) => closing = true, // the store is closed
            }
            closing |= stop.load(Relaxed);
            let now = Instant::now();
            let res = match &pending {
                Some(p) if closing || now >= not_before => self.try_upload(p).map(|()| pending = None),
                None if closing && told(&self) => break,
                None if closing || now >= due => self.renew(),
                _ => continue,
            };
            match res {
                Ok(()) => {
                    if let Some(how_long) = trouble.worked(Instant::now()) {
                        eprintln!("magpie-server: s3 upload works again (it failed {how_long})");
                    }
                    *self.status.last_error.lock().unwrap() = None;
                    not_before = now + self.opts.upload_interval;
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
                    self.status.fence(m);
                    break;
                }
                Err(Stop::Failed(e)) => {
                    // `e` is cut down already where the service's error came in (`redact`).
                    if let Some(line) = trouble.failed(Instant::now(), closing, format!("magpie-server: s3 upload failed (it is tried again): {e}")) {
                        eprintln!("{line}");
                    }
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

    /// The format of the next manifest. Every one of a bucket with a log in use says so.
    fn format(&self) -> &'static str {
        if self.status.log_in_use.load(Relaxed) && !plant("log-in-the-old-format") { LOG_FORMAT } else { MANIFEST_FORMAT }
    }

    /// `upload`. After one that failed the lease is renewed when that is due: a writer whose uploads fail one after the other
    /// is alive.
    fn try_upload(&mut self, p: &Opened) -> Result<(), Stop> {
        let res = self.upload(p);
        if matches!(res, Err(Stop::Failed(_))) && self.renew_in().is_zero() {
            self.renew_beside()?;
        }
        res
    }

    /// Uploads the files of a commit point that are not in the bucket, then its manifest.
    fn upload(&mut self, (cp, opened, point): &Opened) -> Result<(), Stop> {
        let need = names(cp)?;
        let known = self.uploaded.lock().unwrap().clone();
        let mut files = BTreeMap::new();
        let (mut todo, mut skipped) = (Vec::new(), Vec::new());
        for name in &need {
            if let Some(at) = known.get(name) {
                files.insert(name.clone(), at.clone());
            } else if let Some((_, f)) = opened.iter().find(|(n, _)| n == name) {
                let size = f.metadata()?.len();
                let end = if packs::is_name(name) { packs::end_of(f, size) } else { None };
                let at = FileAt { key: format!("seg/{}/{name}", self.id), size, end };
                files.insert(name.clone(), at.clone());
                let list = if self.is_taken(&at.key, f)? { &mut skipped } else { &mut todo };
                list.push((f.try_clone()?, at));
            } else {
                return Err(format!("{name}: named by commit {}, but not in the bucket and not opened: this commit is skipped", cp.wal_seq).into());
            }
        }
        // What the store does not need any more is forgotten: never more here than the files of one commit.
        self.taken.lock().unwrap().retain(|key, _| skipped.iter().any(|(_, at)| at.key == *key));
        let (count, bytes) = ((todo.len() + skipped.len()) as u64, todo.iter().chain(&skipped).map(|(_, at)| at.size).sum::<u64>());
        // The files first: a manifest must never name an object that is not there.
        let mut todo = Some(todo);
        if !plant("manifest-first") {
            self.put_files(todo.take().unwrap_or_default())?;
        }
        if !skipped.is_empty() {
            let gone = self.not_there(skipped)?;
            self.put_files(gone)?;
        }
        // Its number after the files: a long upload renewed the lease meanwhile.
        let m = Manifest {
            format: self.format().into(),
            n: self.last.as_ref().map_or(0, |m| m.n) + 1,
            writer_epoch: self.epoch,
            writer_id: self.id.clone(),
            made_at_ms: now_ms(),
            lease_ms: self.opts.lease.as_millis() as u64,
            wal_seq: cp.wal_seq,
            spans_meta: String::from_utf8(cp.spans_meta.clone())?,
            traces_meta: String::from_utf8(cp.traces_meta.clone())?,
            files,
            gc_grace_ms: self.opts.gc_grace.as_millis() as u64,
            store_id: Some(self.store_id.clone()),
        };
        let (stored, point) = self.put(m, *point)?;
        if let Some(todo) = todo {
            self.put_files(todo)?; // the planted bug
        }
        self.taken.lock().unwrap().clear(); // the manifest names them now
        self.status.uploads.fetch_add(1, Relaxed);
        self.status.files.fetch_add(count, Relaxed);
        self.status.bytes.fetch_add(bytes, Relaxed);
        self.done(stored, point);
        Ok(())
    }

    /// Did the service take this very file for a try before, not long ago? The cleanup deletes an object that no manifest
    /// names after the grace time, so one that is half as old is sent again. A delete file always is: it is small, and
    /// its name is the one that can come again with other bytes (D62).
    fn is_taken(&self, key: &str, f: &File) -> Res<bool> {
        let Some((same, at_ms)) = self.taken.lock().unwrap().get(key).copied() else { return Ok(false) };
        let young = 0..self.opts.gc_grace.as_millis() as i64 / 2;
        Ok(!key.ends_with(".del") && young.contains(&(now_ms() - at_ms)) && same == Same::of(f)?)
    }

    /// Those of `skipped` (files that an earlier try sent) that the bucket does not hold now with their size, whoever
    /// deleted them: a manifest must never name an object that is not there. One list of `seg/`, as the cleanup makes it,
    /// and only after a try that failed.
    fn not_there(&self, skipped: Vec<(File, FileAt)>) -> Res<Vec<(File, FileAt)>> {
        let there: HashMap<String, u64> = match self.bucket.list("seg") {
            Ok(l) => l.into_iter().map(|o| (o.key, o.size)).collect(),
            Err(e) => {
                // A clear no (a policy with no list of `seg/`): the next try sends every file, and needs no list.
                if e.downcast_ref::<crate::S3Failure>().and_then(|f| f.status).is_some_and(|s| (400..500).contains(&s) && s != 408 && s != 429) {
                    self.taken.lock().unwrap().clear();
                }
                return Err(e);
            }
        };
        Ok(skipped.into_iter().filter(|(_, at)| there.get(&at.key) != Some(&at.size)).collect())
    }

    /// Uploads the files of a commit point, and notes each one that the service took (`Taken`). After an error no new
    /// file begins, and the ones on their way go to their end: given up, a large one would begin again at each try, and on
    /// a slow line never end while another file fails (F192). The status says the error at once.
    ///
    /// While they go up, the lease is renewed as an idle writer renews it: after an upgrade in place the whole store goes
    /// up again, which takes longer than a lease, and another writer could take the store in that time.
    fn put_files(&mut self, todo: Vec<(File, FileAt)>) -> Result<(), Stop> {
        let (bucket, taken) = (self.bucket.clone(), self.taken.clone());
        let status = self.status.clone();
        let mut work = Box::pin(async {
            let failed = std::cell::Cell::new(false);
            let mut running = futures::stream::iter(todo.into_iter().map(|(f, at)| {
                let (bucket, taken, failed) = (&bucket, &taken, &failed);
                wire::sized(at.size, async move {
                    if failed.get() {
                        return Ok(());
                    }
                    let (same, began) = (Same::of(&f)?, now_ms());
                    let mut f = tokio::fs::File::from_std(f);
                    f.seek(std::io::SeekFrom::Start(0)).await?; // a second try of the same point
                    let mut w = BufWriter::new(bucket.s3().clone(), bucket.key(&at.key)); // one PUT, or multipart for a big file
                    let n = tokio::io::copy(&mut f, &mut w).await.map_err(|e| redact::io("PUT seg", e))?;
                    w.shutdown().await.map_err(|e| redact::io("PUT seg", e))?;
                    if n != at.size {
                        return Err(format!("{}: {n} bytes uploaded, the file has {}", at.key, at.size).into());
                    }
                    // Only here, after the clear answer of the service (F88).
                    taken.lock().unwrap().insert(at.key, (same, began));
                    Res::Ok(())
                })
            }))
            .buffer_unordered(PARALLEL);
            let mut first = Ok(());
            while let Some(res) = running.next().await {
                if let (Err(e), false) = (res, failed.get()) {
                    failed.set(true);
                    *status.last_error.lock().unwrap() = Some(e.to_string());
                    first = Err(e);
                }
            }
            first
        });
        loop {
            // The files go on where they were: the work only waits while the manifest of the renewal is made. (They get a
            // part of the lease between two renewals, also when a manifest takes long.)
            match bucket.block(async { tokio::time::timeout(self.renew_in().max(self.opts.lease / 20), &mut work).await }) {
                Ok(done) => return Ok(done?),
                Err(_) => self.renew_beside()?,
            }
        }
    }

    /// Publishes `m` and returns the manifest as the bucket holds it. If its number is taken by another writer,
    /// that writer has the store: fenced.
    ///
    /// The number can also be taken by THIS writer (S01): the answer to an earlier manifest was lost after the
    /// service made it (a timeout, a broken connection, a 500), so this writer still holds the number for free.
    /// What the bucket holds under the number is then read and compared (`Manifest::same_publication`):
    ///
    /// - It is `m` itself, sent before: `m` is published. (The same manifest tried a second time.)
    /// - It is another publication of this writer: an OLDER commit, or a renewal of the lease, whose answer was
    ///   lost. Then `m` is NOT in the bucket. The stored manifest becomes this writer's newest (`done`: the
    ///   status and the note say what the bucket holds), and `m` goes out under the next number. But when `m` is
    ///   itself a renewal, of the commit before the stored one, a renewal of the stored one goes out in its place.
    ///
    /// Taking the writer's own id as "this upload is done" told the status, and a stop, that a commit was in the
    /// bucket when an older one was: after the loss of the disk, a write that was reported as uploaded was gone.
    ///
    /// At most one manifest of this writer can be unknown to it: every try is for the number after the newest
    /// known one, and a number is known as soon as its answer or its content was read. So one step to the next
    /// number is enough; a second one means that another writer is at work, and the next read says so.
    ///
    /// `point`: the commit point `m` is made from. A stored manifest counts for the point of the manifest it is
    /// the same publication as: `m`, the last one sent with no answer (`unsure`), or `last` (a renewal). One that is
    /// none of them counts for no new point (`last_point`): a waiter then waits for the next manifest, never less.
    fn put(&mut self, mut m: Manifest, mut point: u64) -> Result<(Manifest, u64), Stop> {
        for _ in 0..3 {
            match self.bucket.put_manifest(&m) {
                Ok(true) => {
                    self.still_the_newest(m.n)?;
                    return Ok((m, point));
                }
                Ok(false) => {}
                Err(e) => {
                    // No answer: the service may have made it all the same (S01). Kept to know it when it is found.
                    self.unsure = Some((m, point));
                    return Err(e.into());
                }
            }
            // The number is taken. No object under it (a "conflict" answer with nothing made): an upload that
            // failed, tried again later.
            let stored = self.bucket.manifest_if_there(m.n)?.ok_or_else(|| format!("manifest {} was refused as taken, and the bucket has no manifest {}", m.n, m.n))?;
            if stored.writer_id != self.id {
                return Err(self.fenced_by(&stored));
            }
            self.still_the_newest(stored.n)?;
            if stored.same_publication(&m) || plant("own-id-is-enough") {
                // Our own request, sent twice: the first answer was lost. (The planted bug: any manifest of
                // this writer counts as this upload.)
                return Ok((if plant("own-id-is-enough") { m } else { stored }, point));
            }
            // An earlier manifest of this writer whose answer was lost. It is what the bucket holds: note it,
            // then this one under the next number. It counts for ITS point, never for `point` (D459).
            let renewal = self.last.as_ref().is_some_and(|last| last.same_publication(&stored));
            (if renewal { &self.status.renewals } else { &self.status.uploads }).fetch_add(1, Relaxed);
            let its_point = match &self.unsure {
                Some((sent, p)) if !renewal && sent.same_publication(&stored) => *p,
                _ => self.last_point,
            };
            // `m` renews the lease of the commit before that one: the bucket is ahead of it. Sent under the next number, it
            // would put the older commit on top of the newer one. So the newer one is renewed.
            if self.last.as_ref().is_some_and(|last| last.same_publication(&m)) {
                (m, point) = (Manifest { made_at_ms: now_ms(), ..stored.clone() }, its_point);
            }
            m.n = stored.n + 1;
            self.done(stored, its_point);
        }
        Err(format!("manifest {}: three numbers in a row were taken by manifests of this writer that it does not know", m.n).into())
    }

    /// Fenced, when the bucket has a manifest after `n`, which this writer made. That its number was free is no proof
    /// that no other writer has the store: the cleanup of that writer deletes its older manifests after its grace
    /// time. Only a writer whose last manifest is old can meet that, so a healthy one sends no request for it.
    fn still_the_newest(&self, n: u64) -> Result<(), Stop> {
        let old = self.opts.lease.min(self.opts.gc_grace).as_millis() as i64;
        if self.last.as_ref().is_some_and(|last| now_ms() - last.made_at_ms <= old) {
            return Ok(());
        }
        match self.bucket.newest_number()? {
            newest if newest > n => Err(self.fenced_by(&self.bucket.manifest(newest)?)),
            _ => Ok(()),
        }
    }

    fn fenced_by(&self, other: &Manifest) -> Stop {
        let writes = match self.status.sink.get() {
            Some(_) => "Every write that it answered is in the bucket.".to_string(),
            None => format!("Its writes after manifest {} are on its local disk only, not in the store.", self.last.as_ref().map_or(0, |m| m.n)),
        };
        Stop::Fenced(format!("fenced: another writer (epoch {}) took {} with manifest {}. This server (epoch {}) accepts no more writes. {writes}", other.writer_epoch, self.bucket.url, other.n, self.epoch))
    }

    /// An idle writer: the same commit again with the next number, so that its lease stays fresh.
    fn renew(&mut self) -> Result<(), Stop> {
        let (Some(last), false) = (&self.last, plant("no-renew")) else {
            self.renewed = Instant::now(); // nothing to renew: asked again after half a lease
            return Ok(());
        };
        let m = Manifest { n: last.n + 1, format: self.format().into(), made_at_ms: now_ms(), ..last.clone() };
        let (stored, point) = self.put(m, self.last_point)?;
        self.status.renewals.fetch_add(1, Relaxed);
        self.done(stored, point);
        Ok(())
    }

    /// A renewal beside an upload. One that fails does not end the upload, whose own manifest renews the lease too
    /// (`a_lost_renewal_is_not_an_upload`): only the status says it, and it is tried again.
    fn renew_beside(&mut self) -> Result<(), Stop> {
        match self.renew() {
            Err(Stop::Failed(e)) => *self.status.last_error.lock().unwrap() = Some(e.to_string()),
            res => return res,
        }
        Ok(())
    }

    /// `m` is in the bucket (the service said so, or it was read back), and it is this writer's newest manifest.
    /// It was made from commit point `point` (`put`). The only place that tells a waiter (`wait_uploaded`).
    fn done(&mut self, m: Manifest, point: u64) {
        *self.uploaded.lock().unwrap() = m.files.clone().into_iter().collect();
        self.status.in_bucket(m.n, m.wal_seq, point);
        (self.last_point, self.unsure) = (point, None);
        let news = self.note.log != m.log_in_use();
        self.note = Note { ids: std::mem::take(&mut self.note.ids), ..Note::at(&self.bucket.url, &m) };
        // For people and for the check at the next start. Not needed for safety: no drive flush. (But for the news that the
        // bucket has a log now, which a start with no bucket asks.)
        if let Err(e) = write_note(&self.dir, &self.note, news) {
            eprintln!("magpie-server: {}: cannot write {NOTE}: {e}", self.dir.display());
        }
        self.renewed = made(&m);
        self.last = Some(m);
    }

    /// How long until the lease must be renewed: half a lease after the newest manifest was MADE, whatever this writer did
    /// since (a wait, a part of an upload, a try that failed). Every wait of the uploader asks this, and none counts half a
    /// lease from its own begin: two such waits, one after the other, were a whole lease.
    fn renew_in(&self) -> Duration {
        (self.renewed + self.opts.lease / 2).saturating_duration_since(Instant::now())
    }

    /// Deletes what no reader can need any more. A manifest is kept while it is current, and for `gc_grace` after
    /// the next one was made: a reader that loaded it has that long to move on. An object under `seg/` is deleted
    /// when no kept manifest names it and it is older than `gc_grace` (so the files of an upload that is not
    /// finished stay). Runs in the uploader thread, right after a manifest: no upload of this writer is half done.
    // ponytail: one thread for uploads and cleanup. A cleanup of very many objects delays the next upload, and the
    // lease if it takes longer than half of it; a thread of its own if that shows.
    fn gc(&mut self) -> Res<()> {
        self.taken.lock().unwrap().clear(); // no try counts on an object that this may delete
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
                let m = self.bucket.manifest(*n)?;
                self.gc_files.insert(*n, (m.wal_seq, m.files.into_values().map(|at| at.key).collect()));
            }
        }
        needed.extend(self.gc_files.values().flat_map(|(_, keys)| keys).map(String::as_str));
        let old_manifests: Vec<String> = manifests.iter().filter(|m| !kept.contains(&m.0) && m.1 < cutoff).map(|m| format!("manifest/{:020}.json", m.0)).collect();
        let mut old_files: Vec<String> = self.bucket.list("seg")?.into_iter().filter(|o| o.modified_ms < cutoff && !needed.contains(o.key.as_str())).map(|o| o.key).collect();
        // The test object of a writer that stopped in its start-up check.
        old_files.extend(self.bucket.list("probe")?.into_iter().filter(|o| o.modified_ms < cutoff).map(|o| o.key));
        // Manifests first: a manifest that is left never names a deleted object, even if this stops halfway.
        self.bucket.delete(&old_manifests)?;
        self.bucket.delete(&old_files)?;
        // The records of the log that every kept manifest holds.
        if let (Some(row), true, Some(covered)) = (&self.row, self.status.log_in_use.load(Relaxed), self.gc_files.values().map(|(seq, _)| *seq).min()) {
            let covered = if plant("cleanup-by-the-newest-commit") { self.status.local_wal_seq.load(Relaxed) } else { covered };
            let covered = if plant("cleanup-by-the-newest-manifest") { self.gc_files.values().map(|(seq, _)| *seq).max().unwrap_or(covered) } else { covered };
            row.cleanup(covered)?;
        }
        self.status.gc_runs.fetch_add(1, Relaxed);
        self.status.gc_deleted_manifests.fetch_add(old_manifests.len() as u64, Relaxed);
        self.status.gc_deleted_files.fetch_add(old_files.len() as u64, Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Faulty;

    /// A writer whose uploader is run by hand, on a bucket in memory.
    struct Rig {
        s3: Arc<Faulty>,
        dir: PathBuf,
        store: Option<Store>,
        up: Up,
        newest: Arc<Mutex<Option<(CommitPoint, Vec<(String, File)>)>>>,
        writes: u64,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.store = None;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Rig {
        fn new(tag: &str, gc_grace: Duration) -> Rig {
            let dir = std::env::temp_dir().join(format!("magpie-taken-{tag}-{}", new_id()));
            let (s3, bucket) = Faulty::bucket();
            let opts = WriterOptions { gc_grace, lease: Duration::from_secs(600), take_over: true, ..Default::default() };
            let p = prepare(&bucket, &dir, opts).unwrap();
            let store = Store::open(&dir, magpiedb::Options { durability: magpiedb::Durability::None, ..Default::default() }).unwrap();
            let (newest, uploaded) = (Arc::new(Mutex::new(None)), Uploaded::default());
            // As the hook of `attach`: the files are opened here, before a merge can delete them.
            let (hook, known, at) = (newest.clone(), uploaded.clone(), dir.clone());
            store
                .on_commit(move |cp| {
                    let known = known.lock().unwrap();
                    let files = names(cp).unwrap().into_iter().filter(|n| !known.contains_key(n)).map(|n| (n.clone(), File::open(at.join(n)).unwrap())).collect();
                    *hook.lock().unwrap() = Some((cp.clone(), files));
                })
                .unwrap();
            let up = Up { bucket: p.bucket, dir: p.dir, opts: p.opts, id: p.id, epoch: p.epoch, renewed: Instant::now(), last: p.last, last_point: 0, unsure: None, note: p.note, store_id: p.store_id, uploaded, taken: Taken::default(), status: Arc::default(), gc_files: HashMap::new(), row: None };
            let mut rig = Rig { s3, dir, store: Some(store), up, newest, writes: 0 };
            let first = rig.commit();
            rig.up.upload(&first).map_err(why).unwrap();
            rig.s3.take_puts();
            rig
        }

        /// One more commit: what the hook hands to the uploader.
        fn commit(&mut self) -> Opened {
            self.writes += 1;
            let mut span = magpiedb::Span::new(format!("t{}", self.writes), "r", "agent_run", self.writes as i64);
            span.input = format!("word{} of a text", self.writes);
            self.store.as_ref().unwrap().write(vec![span]).unwrap();
            self.store.as_ref().unwrap().commit().unwrap();
            let (cp, files) = self.newest.lock().unwrap().take().unwrap();
            (cp, files, self.writes)
        }

        /// Every object that the newest manifest names is in the bucket, with the bytes of the file on the disk.
        fn bucket_is_whole(&self, p: &Opened) {
            let (m, _) = self.up.bucket.newest().unwrap().unwrap();
            assert_eq!((m.wal_seq, m.files.keys().cloned().collect::<Vec<_>>()), (p.0.wal_seq, { let mut n = names(&p.0).unwrap(); n.sort(); n }));
            for (name, at) in &m.files {
                let there = self.s3.bytes(&at.key).unwrap_or_else(|| panic!("the manifest names {name}, and the bucket does not have it"));
                // A file of an old commit can be gone from the disk after a merge: its open copy is compared then.
                if let Ok(here) = std::fs::read(self.dir.join(name)) {
                    assert!(there == here, "{name}: other bytes in the bucket");
                }
            }
        }
    }

    fn why(e: Stop) -> String {
        match e {
            Stop::Fenced(m) => format!("fenced: {m}"),
            Stop::Failed(e) => e.to_string(),
        }
    }

    const HOUR: Duration = Duration::from_secs(3600);

    /// One file is refused again and again: every other file goes up once. Before F192 each try sent all of them.
    #[test]
    fn a_file_that_fails_does_not_send_the_others_again() {
        let mut rig = Rig::new("refused", HOUR);
        let p = rig.commit();
        assert!(p.1.len() > 8, "{} files", p.1.len());
        rig.s3.refuse(|key| key.ends_with(".pos"));
        for _ in 0..12 {
            assert!(rig.up.upload(&p).is_err());
        }
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
        let puts = rig.s3.take_puts();
        let files: HashSet<&String> = puts.iter().filter(|(k, _)| k.starts_with("seg/")).map(|(k, _)| k).collect();
        assert_eq!(files.len(), p.1.len());
        for f in files {
            let took = puts.iter().filter(|(k, took)| k == f && *took).count();
            assert!(took == 1 || f.ends_with(".del"), "{f} was taken by the service {took} times");
        }
        assert!(rig.up.taken.lock().unwrap().is_empty());
        // The status counts the files of the point, however many tries they took.
        assert_eq!(rig.up.status.bytes.load(Relaxed), rig.up.last.as_ref().unwrap().files.values().map(|at| at.size).sum::<u64>());
    }

    /// A file fails at once while a large one is on its way: the large one goes to its end, and up once.
    #[test]
    fn a_file_on_its_way_is_not_given_up_when_another_one_fails() {
        let mut rig = Rig::new("on-its-way", HOUR);
        let p = rig.commit();
        rig.s3.refuse(|key| key.ends_with(".pos"));
        *rig.s3.slow.lock().unwrap() = Some(".store");
        assert!(rig.up.upload(&p).is_err());
        assert!(rig.up.taken.lock().unwrap().keys().any(|k| k.ends_with(".store")), "the slow file was given up");
        // The error is in the status, and no manifest was made.
        assert!(rig.up.status.last_error.lock().unwrap().as_ref().is_some_and(|e| e.contains("PUT seg")));
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
        assert!(rig.s3.take_puts().iter().filter(|(k, _)| k.ends_with(".store")).count() == p.1.iter().filter(|(n, _)| n.ends_with(".store")).count());
    }

    /// Only the manifest fails, for a while: no file goes up again.
    #[test]
    fn a_manifest_that_fails_sends_no_file_again() {
        let mut rig = Rig::new("manifest", HOUR);
        let p = rig.commit();
        rig.s3.refuse(|key| key.starts_with("manifest/"));
        for _ in 0..3 {
            assert!(rig.up.upload(&p).is_err());
        }
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
        let again = |n: &str| n.ends_with(".del");
        assert_eq!(rig.s3.take_puts().iter().filter(|(k, _)| k.starts_with("seg/") && !again(k)).count(), p.1.iter().filter(|(n, _)| !again(n)).count());
    }

    /// A commit comes when the newest manifest is almost half a lease old. The renewal is due half a lease after that
    /// manifest, not after the start of the upload: else the manifest is a whole lease old before it.
    #[test]
    fn an_upload_that_begins_late_renews_the_lease_in_time() {
        let mut rig = Rig::new("late-upload", HOUR);
        rig.up.opts.lease = Duration::from_secs(1);
        rig.up.renew().map_err(why).unwrap();
        let before = rig.up.status.renewals.load(Relaxed);
        std::thread::sleep(Duration::from_millis(450));
        let p = rig.commit();
        *rig.s3.slow.lock().unwrap() = Some(".store"); // this file takes 200 ms
        rig.up.upload(&p).map_err(why).unwrap();
        assert!(rig.up.status.renewals.load(Relaxed) > before, "the upload began 450 ms after the newest manifest and took 200 ms, and no manifest came at 500 ms");
        rig.bucket_is_whole(&p);
    }

    /// The renewal that is due in the middle of an upload fails. The upload goes on, and its manifest is made.
    #[test]
    fn a_renewal_that_fails_does_not_end_the_upload() {
        let mut rig = Rig::new("failing-renewal", HOUR);
        rig.up.opts.lease = Duration::from_millis(100);
        let p = rig.commit();
        *rig.s3.slow.lock().unwrap() = Some(".store"); // this file takes 200 ms
        let refused = AtomicBool::new(false);
        rig.s3.refuse(move |key| key.starts_with("manifest/") && !refused.swap(true, Relaxed)); // the first one only
        rig.up.upload(&p).map_err(why).unwrap();
        assert_eq!(rig.s3.take_puts().iter().filter(|(key, ok)| key.starts_with("manifest/") && !ok).count(), 1, "no renewal failed");
        rig.bucket_is_whole(&p);
    }

    /// The bucket takes a manifest and refuses every file: each try of the upload fails at once. The writer is alive and
    /// can say so, and another writer must not take its store.
    #[test]
    fn an_upload_that_fails_again_and_again_keeps_the_lease() {
        let mut rig = Rig::new("failing-upload", HOUR);
        rig.up.opts.lease = Duration::from_millis(400);
        let before = rig.up.status.renewals.load(Relaxed);
        let p = rig.commit();
        rig.s3.refuse(|key| key.starts_with("seg/"));
        for _ in 0..20 {
            assert!(rig.up.try_upload(&p).is_err());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(rig.up.status.renewals.load(Relaxed) > before, "20 tries in more than two leases, and no manifest");
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
    }

    /// The answer to the manifest of a commit is lost, and then the lease is renewed (in the long upload of the next
    /// commit): the renewal keeps the commit that the bucket has, and never puts the one before it on top.
    #[test]
    fn a_renewal_after_a_lost_answer_keeps_the_newer_commit() {
        let mut rig = Rig::new("lost-answer", HOUR);
        let p = rig.commit();
        rig.s3.refuse(|key| key.starts_with("manifest/"));
        assert!(rig.up.upload(&p).is_err());
        rig.s3.refuse(|_| false);
        // The service made it all the same.
        let sent = rig.up.unsure.clone().unwrap().0;
        assert!(rig.up.bucket.put_manifest(&sent).unwrap());
        std::thread::sleep(Duration::from_millis(5));
        rig.up.renew().map_err(why).unwrap();
        rig.bucket_is_whole(&p);
        // And the lease is fresh: a manifest of now, not the stored one of before, or another writer could take the store.
        let last = rig.up.last.as_ref().unwrap();
        assert!(last.n == sent.n + 1 && last.made_at_ms > sent.made_at_ms, "manifest {} made at {}", last.n, last.made_at_ms);
        assert_eq!(rig.up.bucket.newest().unwrap().unwrap().0.n, last.n);
        assert_eq!((rig.up.status.uploads.load(Relaxed), rig.up.status.renewals.load(Relaxed)), (2, 1));
        // It counts for its commit point: a waiter for it is told.
        assert_eq!((rig.up.last.as_ref().unwrap().wal_seq, rig.up.last_point, rig.up.unsure.is_none()), (p.0.wal_seq, p.2, true));
        // The next renewal is one of this commit, and the next commit goes on after it.
        rig.up.renew().map_err(why).unwrap();
        rig.bucket_is_whole(&p);
        let next = rig.commit();
        rig.up.upload(&next).map_err(why).unwrap();
        rig.bucket_is_whole(&next);
    }

    /// A start is killed while its claim is on its way, and the claim lands right before the claim of the next start:
    /// it is of this folder, not of another writer (ANU-156). So for a folder that uploaded, with a write that the bucket
    /// does not have, and for a download that was upgraded and never took the store.
    #[test]
    fn a_claim_of_a_killed_start_that_lands_late_is_not_another_writer() {
        for download in [false, true] {
            let mut rig = Rig::new("late-claim", HOUR);
            if !download {
                rig.commit();
            }
            rig.store = None;
            let (bucket, dir, m) = (rig.up.bucket.clone(), rig.dir.clone(), rig.up.last.clone().unwrap());
            // What the killed start left: its id in the note, and the manifest that it had sent.
            let mut note = read_note(&dir).unwrap().unwrap();
            if download {
                note = Note { ids: Vec::new(), download_of: Some(m.writer_id.clone()), ..note };
            }
            note.ids.push("killed".into());
            write_note(&dir, &note, true).unwrap();
            let late = Manifest { n: m.n + 1, writer_epoch: m.writer_epoch + 1, writer_id: "killed".into(), made_at_ms: now_ms(), ..m.clone() };
            let b = bucket.clone();
            // With the check that `magpie-server` passes to every start.
            let server = refuse_a_newer_epoch();
            let lands = move |now: &Manifest| {
                server(now)?;
                if now.n < late.n { b.put_manifest(&late).map(|_| ()).map_err(|e| e.to_string()) } else { Ok(()) }
            };
            // The folder that uploaded is the owner: it has no lease to wait for. The download takes the store over.
            let opts = WriterOptions { lease: Duration::from_secs(600), take_over: download, before_claim: Some(Arc::new(lands)), ..Default::default() };
            let p = prepare(&bucket, &dir, opts).unwrap_or_else(|e| panic!("download: {download}: {e}"));
            let claim = p.last.as_ref().unwrap();
            assert_eq!((claim.n, claim.writer_epoch, p.restored, p.caught_up.is_none()), (m.n + 2, m.writer_epoch + 2, None, true));
            // The list of ids does not grow with the starts.
            assert_eq!(p.note.ids, vec!["killed".to_string(), p.id.clone()]);
        }
    }

    /// The caller's check is asked in every round, also about a manifest of this folder's own: here a renewal that a killed
    /// writer had sent lands before the claim, and the caller's lock is gone by then (ANU-156).
    #[test]
    fn a_late_manifest_of_this_folder_does_not_skip_the_check_of_the_caller() {
        let mut rig = Rig::new("late-lock", HOUR);
        rig.store = None;
        let (bucket, m) = (rig.up.bucket.clone(), rig.up.last.clone().unwrap());
        let late = Manifest { n: m.n + 1, ..m.clone() };
        let b = bucket.clone();
        let lock = move |now: &Manifest| {
            if now.n == late.n {
                return Err("the lock is gone".into());
            }
            b.put_manifest(&late).map(|_| ()).map_err(|e| e.to_string())
        };
        let res = prepare(&bucket, &rig.dir, WriterOptions { before_claim: Some(Arc::new(lock)), ..Default::default() });
        assert!(res.err().expect("the start claimed with no lock").to_string().contains("the lock is gone"));
        assert_eq!(bucket.newest_number().unwrap(), m.n + 1);
    }

    /// With no failure: each new file once, one manifest, and no list.
    #[test]
    fn an_upload_that_works_sends_what_it_always_sent() {
        let mut rig = Rig::new("works", HOUR);
        for _ in 0..3 {
            let lists = rig.s3.lists();
            let p = rig.commit();
            rig.up.upload(&p).map_err(why).unwrap();
            assert_eq!((rig.s3.take_puts().len(), rig.s3.lists()), (p.1.len() + 1, lists));
            rig.bucket_is_whole(&p);
        }
    }

    /// The cleanup of somebody else deletes everything that no manifest names, in the middle of a long failure (the
    /// harshest cleanup there is: no grace time). What it deleted goes up again before a manifest names it.
    #[test]
    fn a_cleanup_during_a_failure_leaves_no_manifest_with_a_missing_file() {
        let mut rig = Rig::new("cleanup", HOUR);
        let p = rig.commit();
        rig.s3.refuse(|key| key.ends_with(".pos"));
        assert!(rig.up.upload(&p).is_err());
        let sent = rig.up.taken.lock().unwrap().len();
        assert!(sent > 0);
        let up = &rig.up;
        let mut other = Up { bucket: up.bucket.clone(), dir: up.dir.clone(), opts: WriterOptions { gc_grace: Duration::ZERO, ..up.opts.clone() }, id: up.id.clone(), epoch: up.epoch, renewed: up.renewed, last: up.last.clone(), last_point: 0, unsure: None, note: up.note.clone(), store_id: up.store_id.clone(), uploaded: Uploaded::default(), taken: Taken::default(), status: Arc::default(), gc_files: HashMap::new(), row: None };
        std::thread::sleep(Duration::from_millis(5));
        other.gc().unwrap();
        assert!(other.status.gc_deleted_files.load(Relaxed) >= sent as u64, "the cleanup deleted too little: the test tests nothing");
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
    }

    /// The writer's own cleanup, and the age: after half of the grace time nothing counts as sent.
    #[test]
    fn a_file_that_the_cleanup_may_delete_soon_is_sent_again() {
        for age in [false, true] {
            let mut rig = Rig::new("age", if age { Duration::from_millis(400) } else { HOUR });
            let p = rig.commit();
            rig.s3.refuse(|key| key.starts_with("manifest/"));
            assert!(rig.up.upload(&p).is_err());
            if age {
                std::thread::sleep(Duration::from_millis(250));
            } else {
                rig.up.gc().unwrap();
            }
            rig.s3.refuse(|_| false);
            rig.s3.take_puts();
            rig.up.upload(&p).map_err(why).unwrap();
            rig.bucket_is_whole(&p);
            assert_eq!(rig.s3.take_puts().len(), p.1.len() + 1, "age: {age}");
        }
    }

    /// A name that comes again with other bytes is another file, also with the same size.
    #[test]
    fn a_name_with_other_bytes_is_sent_again() {
        let mut rig = Rig::new("reused", HOUR);
        let mut p = rig.commit();
        rig.s3.refuse(|key| key.starts_with("manifest/"));
        assert!(rig.up.upload(&p).is_err());
        let i = p.1.iter().position(|(n, _)| n.ends_with(".store")).unwrap();
        let path = rig.dir.join(&p.1[i].0);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0] ^= 0xff;
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        p.1[i].1 = File::open(&path).unwrap();
        rig.s3.refuse(|_| false);
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
    }

    /// A delete file is never taken as sent, and what no commit needs any more is forgotten.
    #[test]
    fn delete_files_and_old_files_are_not_kept_in_mind() {
        let mut rig = Rig::new("bounded", HOUR);
        rig.s3.refuse(|key| key.starts_with("manifest/"));
        for _ in 0..30 {
            let p = rig.commit(); // merges too, and each point takes the place of the one before
            assert!(rig.up.upload(&p).is_err());
            let keys: HashSet<String> = names(&p.0).unwrap().iter().map(|n| format!("seg/{}/{n}", rig.up.id)).collect();
            assert!(rig.up.taken.lock().unwrap().keys().all(|k| keys.contains(k)));
        }
        let f = File::open(rig.dir.join("store.json")).unwrap();
        for (key, taken) in [("seg/w/a.41.del", false), ("seg/w/a.store", true)] {
            rig.up.taken.lock().unwrap().insert(key.into(), (Same::of(&f).unwrap(), now_ms()));
            assert_eq!(rig.up.is_taken(key, &f).unwrap(), taken, "{key}");
        }
    }

    /// A service that lets nobody list `seg/`: the upload still ends, as before, with every file sent again.
    #[test]
    fn a_service_with_no_list_still_gets_the_upload() {
        let mut rig = Rig::new("no-list", HOUR);
        let p = rig.commit();
        rig.s3.refuse(|key| key.ends_with(".pos"));
        assert!(rig.up.upload(&p).is_err());
        rig.s3.refuse(|key| key == "list seg");
        assert!(why(rig.up.upload(&p).unwrap_err()).contains("LIST seg"));
        rig.up.upload(&p).map_err(why).unwrap();
        rig.bucket_is_whole(&p);
    }

    /// Any file, manifest or list fails at random, points take the place of points, and cleanups run in between: each
    /// manifest that is made is whole, and says what the commit point says.
    #[test]
    fn random_failures_never_make_a_manifest_that_is_not_whole() {
        let (mut made, mut failed) = (0, 0);
        for seed in 0..6u64 {
            let rng = Arc::new(Mutex::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1));
            let next = move |n: u64| {
                let mut x = rng.lock().unwrap();
                *x ^= *x << 13;
                *x ^= *x >> 7;
                *x ^= *x << 17;
                *x % n
            };
            let mut rig = Rig::new("random", if seed % 2 == 0 { HOUR } else { Duration::from_millis(60) });
            for _ in 0..25 {
                let p = rig.commit();
                for _ in 0..next(6) + 1 {
                    let draw = next.clone();
                    let odds = [8, 30, 1000][next(3) as usize];
                    rig.s3.refuse(move |_| draw(odds) == 0);
                    let res = rig.up.upload(&p);
                    rig.s3.refuse(|_| false);
                    if next(3) == 0 {
                        let l = rig.up.bucket.list("seg").unwrap();
                        let named: HashSet<String> = rig.up.last.as_ref().unwrap().files.values().map(|at| at.key.clone()).collect();
                        // Any object that no manifest names can go at any time.
                        rig.up.bucket.delete(&l.into_iter().map(|o| o.key).filter(|k| !named.contains(k) && next(2) == 0).collect::<Vec<_>>()).unwrap();
                    }
                    if res.is_ok() {
                        made += 1;
                        rig.bucket_is_whole(&p);
                        break;
                    }
                    failed += 1;
                }
            }
        }
        assert!(made > 50 && failed > 20, "{made} uploads, {failed} failures");
    }

    fn handed(st: &Status) -> u64 {
        st.handed_over(st.local_wal_seq.load(Relaxed))
    }

    /// The rules of `wait_uploaded` without a bucket: this point or a later one, a manifest of an older point never
    /// answers, a lost-and-found older manifest never takes the point back, and the reasons why not.
    #[test]
    fn a_wait_is_answered_by_this_point_or_a_later_one_and_says_why_not() {
        let short = Duration::from_millis(20);
        let st = Arc::new(Status::default());
        // Nothing handed over yet: the manifest of the start answers at once.
        st.in_bucket(4, 10, 0);
        assert_eq!(st.wait_uploaded(short), Ok(InBucket { manifest: 4, wal_seq: 10, point: 0 }));
        // Points 1 and 2; a wait now is for point 2.
        handed(&st);
        let p2 = handed(&st);
        assert_eq!(p2, 2);
        assert_eq!(st.wait_uploaded(short), Err(NotInBucket::TimedOut(None)));
        // A waiter on another thread; the manifest of point 1 does not answer it, the one of point 3 does.
        let waiter = { let st = st.clone(); std::thread::spawn(move || st.wait_uploaded(Duration::from_secs(60))) };
        st.in_bucket(5, 11, 1);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiter.is_finished(), "a manifest of point 1 answered a wait for point 2");
        handed(&st);
        st.in_bucket(6, 11, 3);
        assert_eq!(waiter.join().unwrap(), Ok(InBucket { manifest: 6, wal_seq: 11, point: 3 }));
        // An older manifest found later (its answer was lost) is the newest manifest now, but keeps the point.
        st.in_bucket(7, 11, 2);
        assert_eq!(st.wait_uploaded(short), Ok(InBucket { manifest: 7, wal_seq: 11, point: 3 }));
        // The last error goes with a wait that times out.
        handed(&st);
        *st.last_error.lock().unwrap() = Some("S3 request failed (PUT manifest): 503".into());
        assert_eq!(st.wait_uploaded(short), Err(NotInBucket::TimedOut(Some("S3 request failed (PUT manifest): 503".into()))));
        // Fenced: a waiter returns at once with the reason.
        let waiter = { let st = st.clone(); std::thread::spawn(move || st.wait_uploaded(Duration::from_secs(60))) };
        std::thread::sleep(Duration::from_millis(50));
        st.fence("fenced: another writer took it".into());
        assert_eq!(waiter.join().unwrap(), Err(NotInBucket::Fenced("fenced: another writer took it".into())));
    }

    /// `WriterOptions` keeps `Debug` (the server prints its arguments): the check shows as `Some(..)` or `None`.
    #[test]
    fn the_options_show_the_check_as_some_or_none() {
        let none = format!("{:?}", WriterOptions::default());
        assert!(none.contains("before_claim: None") && none.contains("take_over: false"), "{none}");
        let some = format!("{:?}", WriterOptions { before_claim: Some(Arc::new(|_: &Manifest| Ok(()))), ..Default::default() });
        assert!(some.contains("before_claim: Some(..)"), "{some}");
    }

    fn at_epoch(n: u64, writer_epoch: u64) -> Manifest {
        Manifest { format: MANIFEST_FORMAT.into(), n, writer_epoch, writer_id: "w".into(), made_at_ms: 0, lease_ms: 0, wal_seq: 0, spans_meta: String::new(), traces_meta: String::new(), files: BTreeMap::new(), gc_grace_ms: 0, store_id: None }
    }

    /// The check of the binary: the epoch of its first call is the decision of the start. The same epoch (the old
    /// writer renewed or uploaded) passes; a newer one (another writer took the store) is refused with both epochs.
    #[test]
    fn the_epoch_check_refuses_only_a_newer_epoch_than_its_first() {
        let check = refuse_a_newer_epoch();
        assert_eq!(check(&at_epoch(7, 3)), Ok(()));
        assert_eq!(check(&at_epoch(8, 3)), Ok(()), "a renewal of the writer of the start");
        let e = check(&at_epoch(9, 4)).expect_err("a newer epoch");
        assert!(e.contains("manifest 9") && e.contains("writer epoch 4") && e.contains("saw epoch 3 first"), "{e}");
        // A new check knows nothing of the first one.
        assert_eq!(refuse_a_newer_epoch()(&at_epoch(9, 4)), Ok(()));
    }

    #[test]
    fn a_wait_returns_when_the_uploader_ends() {
        let st = Arc::new(Status::default());
        handed(&st);
        let waiter = { let st = st.clone(); std::thread::spawn(move || st.wait_uploaded(Duration::from_secs(60))) };
        std::thread::sleep(Duration::from_millis(50));
        *st.last_error.lock().unwrap() = Some("the last upload failed".into());
        let t = Instant::now();
        drop(Ended(st.clone()));
        assert_eq!(waiter.join().unwrap(), Err(NotInBucket::Stopped(Some("the last upload failed".into()))));
        assert!(t.elapsed() < Duration::from_secs(10));
        // A wait after the end: at once.
        assert_eq!(st.wait_uploaded(Duration::from_secs(60)), Err(NotInBucket::Stopped(Some("the last upload failed".into()))));
        // A wait with no end of time (`Duration::MAX`) does not overflow.
        st.in_bucket(2, 1, 1);
        assert_eq!(st.wait_uploaded(Duration::MAX).map(|ib| ib.point), Ok(1));
    }
}
