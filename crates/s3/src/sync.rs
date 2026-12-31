//! A folder that holds a store of the bucket follows it: `sync` makes the folder equal to one manifest and downloads
//! only what is missing (ANU-145, docs/S3.md "A folder that is behind catches up"). The start of a writer uses it
//! (`prepare`), and so does the local copy of a reader (`Reader::keep_copy`).
//!
//! **What a folder knows.** The note `s3-writer.json` (`Note`): the bucket, the store id, the last manifest that the
//! folder equals or made, its last write, and the object key of each delete file. From it, and from the commits and the
//! write log on the disk, `sync` decides if every write of the folder is in the bucket. Only then may the folder be
//! replaced with no word of the caller (`LocalWrites::Refuse`).
//!
//! **The order** (one function for each part below):
//!
//! 1. The door on the manifest and on the folder, under the locks of the folder. Nothing is changed before it.
//! 2. The plan: which files of the manifest the folder has already (`Folder::has`), and the room on the disk.
//! 3. The files that are missing, next to the old ones. The old state stays whole: a store that is open on the folder
//!    goes on, and a writer could open it again. A file whose name the old state uses with other bytes waits under
//!    another name.
//! 4. The switch, a few milliseconds: the mark of a download that did not finish, the write log goes, the files that
//!    waited, both `meta.json` (traces first), the note, the mark goes. `magpiedb::internals::begin_switch` says how a
//!    reader that is open on the folder sees one state or the other, never both.
//! 5. The files that the manifest does not name go.
//!
//! A folder with no whole store (an empty one, or one with the mark) has no old state: the mark comes first, as for
//! `restore`, and the files go to their places at once.
//!
//! A process that stops at any moment leaves the old state, the new state with some files too many, or a folder with
//! the mark. The next call goes on from there: a file that is whole is not fetched again.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use futures::{StreamExt, TryStreamExt};
use magpiedb::{internals, CommitPoint};
use object_store::ObjectStoreExt;
use tokio::io::AsyncWriteExt;

use crate::testing::step;
use crate::writer::{names, read_note, write_note, Note, LOCK, PARALLEL, RESTORING};
use crate::{packs, plant, redact, wire, Bucket, FileAt, Manifest, Res};

/// What `sync` does with writes of the folder that the bucket does not have: commits that were not uploaded, records of
/// the write log, a store that never was in this bucket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalWrites {
    /// It refuses (`SyncError::LocalWrites`) and changes nothing. Also when it cannot know: the folder has no note, or
    /// its note is of a build before this one.
    #[default]
    Refuse,
    /// They are lost: the folder is a copy of the bucket after the call, whatever it held.
    Drop,
}

#[derive(Clone, Debug)]
pub struct SyncOptions {
    pub local_writes: LocalWrites,
    /// The bytes that stay free on the volume of the folder (`magpiedb::Options::min_free_bytes`, the same default). A
    /// download that would go under it is refused before it starts (`SyncError::NoRoom`).
    pub min_free_bytes: Option<u64>,
    /// Reads every byte of each file that the folder has already, against the checksum in the file, and fetches the
    /// ones that are wrong. Without it a file is taken when its name and its size are right and its end is whole.
    pub check_bytes: bool,
    /// Files fetched at once.
    pub parallel: usize,
    /// For another thread: how far the call is, and a way to stop it.
    pub progress: Option<Arc<Progress>>,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions { local_writes: LocalWrites::Refuse, min_free_bytes: None, check_bytes: false, parallel: PARALLEL * 2, progress: None }
    }
}

/// How far a `sync` is (`SyncOptions::progress`).
#[derive(Debug, Default)]
pub struct Progress {
    /// The manifest that the call works on (it can go up during the call), and the bytes of its files.
    pub manifest: AtomicU64,
    pub target_bytes: AtomicU64,
    /// The bytes of these files that are in the folder now.
    pub bytes: AtomicU64,
    stop: AtomicBool,
}

impl Progress {
    /// The call that has this progress ends soon with `SyncError::Stopped`. What it fetched stays for the next one.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

/// What a `sync` did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Synced {
    /// The manifest that the folder equals now, and its last write. A later one than the caller gave, when the cleanup
    /// of the bucket deleted a file of that one during the call.
    pub manifest: u64,
    pub wal_seq: u64,
    /// The files that were downloaded, and the ones that the folder had already.
    pub fetched_files: u64,
    pub fetched_bytes: u64,
    pub kept_files: u64,
    pub kept_bytes: u64,
    /// Files of older states that were deleted.
    pub deleted_files: u64,
    /// How often the call started again from a newer manifest.
    pub restarts: u64,
}

/// Why a `sync` did not run to its end, for a caller that does something about it: `downcast_ref` on the error. Every
/// other error (the service, the disk) is a text only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    /// The folder holds writes that the bucket does not have, or nobody can say (`why`). Nothing was changed.
    LocalWrites { folder: String, url: String, why: String },
    /// The volume has `free` bytes; the missing files need `need`, and `reserve` must stay free. The folder is as it was.
    NoRoom { folder: String, need: u64, reserve: u64, free: u64 },
    /// The bucket does not have a file that its newest manifest names: the store in the bucket is damaged.
    Lost { url: String, manifest: u64, file: String },
    /// `Progress::stop`.
    Stopped,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::LocalWrites { folder, url, why } => write!(f, "{folder} does not follow {url}: {why}. Nothing was changed"),
            SyncError::NoRoom { folder, need, reserve, free } => write!(
                f,
                "no room for the download into {folder}: it needs {need} bytes, {reserve} bytes must stay free on the volume, and {free} are free. Nothing of the old state was changed. Free {} bytes, or give a folder on a larger volume",
                need.saturating_add(*reserve).saturating_sub(*free)
            ),
            SyncError::Lost { url, manifest, file } => write!(f, "{url}: the newest manifest ({manifest}) names {file}, and the bucket does not have it: the store in the bucket is damaged"),
            SyncError::Stopped => write!(f, "the download was stopped; the next one goes on from here"),
        }
    }
}

impl std::error::Error for SyncError {}

/// How often one `sync` starts again from the newest manifest, when the cleanup of the bucket deletes files under it.
const RESTARTS: u64 = 5;

/// A file that waits for the switch: its name is in use by the old state, with other bytes.
const WAITS: &str = ".s3-new";
/// A file that is being written.
const PART: &str = ".restoring";

/// Makes the store folder `dir` equal to manifest `m`: the same files, with the same bytes, as a `restore` of `m` into
/// an empty folder. It downloads only the files that the folder does not have. `dir` can be empty, hold an older or a
/// newer state, or a download that did not finish. A read-only store that is open on the folder goes on answering, from
/// the old state or from the new one; it takes the new one by itself in about half a second, or at once with
/// `Store::refresh`. A new read-only open in the few milliseconds of the switch waits for its end.
///
/// The caller runs no writer on the folder: the call takes the writer lock of the folder (and the one of an uploader),
/// and fails when another process has it.
///
/// **Local writes** are dropped only with `LocalWrites::Drop`. A manifest that is older than the one that the folder
/// knows is refused without it too: the newer writes may be nowhere else.
///
/// **Which files are kept**: a file with the name and the size of the manifest whose end is whole (its footer, and the
/// checked table of a packed file). That finds a lost file, one that was cut, and one whose end was never written. Wrong
/// bytes in the middle of a file of the right size are found only with `check_bytes`. A delete file (`.del`) is kept only
/// when the note says that it came from the same object: two writers can make the same name with other bytes.
///
/// **A file that is gone in the bucket** (its cleanup deleted it during the call): the call starts again from the newest
/// manifest, up to five times. `Synced::manifest` says which one the folder equals at the end.
///
/// **The room** is checked before the first byte: the missing files and the reserve of the volume
/// (`SyncError::NoRoom`). The old files go only at the end, so the folder needs room for both states at that time. A disk
/// that fills up during the call is the same error: what the call had fetched is deleted, and the old state stays.
///
/// A manifest of another format version is refused, and nothing is changed: an older store is upgraded by its writer
/// first. Blocks the thread: never call it from async code.
pub fn sync(bucket: &Bucket, dir: &Path, m: &Manifest, opts: &SyncOptions) -> Res<Synced> {
    Ok(sync_to(bucket, dir, m, opts)?.0)
}

/// `sync`, and the manifest that the folder equals when it is a later one than `m`.
pub(crate) fn sync_to(bucket: &Bucket, dir: &Path, m: &Manifest, opts: &SyncOptions) -> Res<(Synced, Option<Manifest>)> {
    m.check(&bucket.url)?;
    std::fs::create_dir_all(dir)?;
    let _locks = locks(dir)?;
    let mut newer: Option<Manifest> = None;
    let mut restarts = 0;
    loop {
        let m = newer.as_ref().unwrap_or(m);
        m.check(&bucket.url)?;
        internals::door(dir, true)?;
        match once(bucket, dir, m, opts) {
            Ok(done) => return Ok((Synced { restarts, ..done }, newer)),
            Err(e) => {
                let Some(gone) = e.downcast_ref::<Gone>() else { return Err(e) };
                let (now, _) = bucket.newest()?.ok_or_else(|| format!("{}: the bucket has no manifest any more", bucket.url))?;
                if now.n <= m.n {
                    return Err(SyncError::Lost { url: bucket.url.clone(), manifest: m.n, file: gone.0.clone() }.into());
                }
                if restarts == RESTARTS {
                    return Err(format!("{}: {} manifests in a row lost a file during the download: the cleanup of the writer (--s3-gc-grace) is faster than this download", bucket.url, RESTARTS + 1).into());
                }
                restarts += 1;
                newer = Some(now);
            }
        }
    }
}

/// The locks of a folder that this program changes: the one of an uploader, and the writer lock of the store.
fn locks(dir: &Path) -> Res<(Option<File>, impl Sized)> {
    let uploader = uploader_lock(dir)?;
    Ok((uploader, internals::writer_lock(dir).map_err(|e| format!("{}: {e}", dir.display()))?))
}

/// The lock of an uploader on this folder, when the folder ever had one. (An uploader that uploads the last commit of a
/// closed store holds no writer lock.) The file is not made: a copy has no uploader.
fn uploader_lock(dir: &Path) -> Res<Option<File>> {
    match File::options().write(true).open(dir.join(LOCK)) {
        Ok(f) => match f.try_lock() {
            Ok(()) => Ok(Some(f)),
            Err(_) => Err(format!("{}: another process writes this folder to a bucket", dir.display()).into()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// One try: the folder is equal to `m` after it, with its note, its record and no mark. A file that is not in the bucket
/// is the error `Gone`. The caller holds the locks of the folder, and has asked the door.
pub(crate) fn once(bucket: &Bucket, dir: &Path, m: &Manifest, opts: &SyncOptions) -> Res<Synced> {
    let note = read_note(dir)?;
    let whole = whole_store(dir)?;
    if opts.local_writes == LocalWrites::Refuse {
        let why = if whole {
            not_in_the_bucket(dir, &bucket.url, note.as_ref(), m)
        } else {
            (!dir.join(RESTORING).exists() && dir.join(RECORD).exists()).then(|| LOST.into())
        };
        if let Some(why) = why {
            return Err(SyncError::LocalWrites { folder: dir.display().to_string(), url: bucket.url.clone(), why }.into());
        }
    }
    if whole {
        // The old files that an upgrade in place kept: a way back that only a person may close, and they can hold text
        // that the new state has purged.
        if let Some(bytes) = internals::old_copy_bytes(dir)? {
            return Err(format!("{}: an upgrade in place left the old files of the store here ({bytes} bytes), to go back to. End the upgrade first (`magpie-server upgrade --finalize --dir {}`), or undo it. Nothing was changed", dir.display(), dir.display()).into());
        }
        return switch(bucket, dir, m, note.unwrap_or_default(), opts);
    }
    let done = fill(bucket, dir, m, opts)?;
    write_note(dir, &Note::at(&bucket.url, m), true)?;
    step("write note");
    finish(dir, internals::SCHEMA_VERSION)?;
    Ok(done)
}

/// Does the folder hold a store at a whole commit: both `meta.json`, and no mark of a download?
pub(crate) fn whole_store(dir: &Path) -> Res<bool> {
    let live = internals::live_folder_of_any(dir)?;
    Ok(!dir.join(RESTORING).exists() && live.join("meta.json").exists())
}

/// None: every write of the store in `dir` is in the bucket `url`, and manifest `m` is not behind it. Some: why that is
/// not so, or not known. It reads the note, both commits and the write log, and sends no request.
pub(crate) fn not_in_the_bucket(dir: &Path, url: &str, note: Option<&Note>, m: &Manifest) -> Option<String> {
    let unreadable = |e: magpiedb::Error| Some(format!("what it holds cannot be read ({e})"));
    let after = |seq: u64| match internals::writes_after(dir, seq) {
        Ok(false) => None,
        Ok(true) => Some(format!("it holds writes after write {seq}, the last one of it that is in the bucket")),
        Err(e) => unreadable(e),
    };
    // The two commits are the ones of the manifest, byte for byte: only the write log can hold more.
    let live = match internals::live_folder(dir) {
        Ok(live) => live,
        Err(e) => return unreadable(e),
    };
    let same = |name: &str, meta: &str| std::fs::read(live.join(name)).is_ok_and(|b| b == meta.as_bytes());
    if same("meta.json", &m.spans_meta) && same("traces/meta.json", &m.traces_meta) {
        return after(m.wal_seq);
    }
    let Some(note) = note else { return Some("its store never was in this bucket".into()) };
    if note.url != url {
        return Some(format!("its store belongs to {}", note.url));
    }
    let (Some(n), Some(seq)) = (note.manifest, note.wal_seq) else {
        return Some("its note is of an older release of Magpie, which does not say what the bucket has".into());
    };
    match (&note.store_id, &m.store_id) {
        (Some(a), Some(b)) if a == b => {}
        (Some(_), Some(_)) => return Some("the bucket holds another store than the one that this folder knows".into()),
        // A folder that never had a writer of its own has only what the bucket gave it.
        _ if note.ids.is_empty() => {}
        _ => return Some("the bucket or the folder was last written by an older release of Magpie, which does not say which store it is".into()),
    }
    if m.n < n || m.wal_seq < seq {
        return Some(format!("it is at manifest {n} (write {seq}), and manifest {} (write {}) is older", m.n, m.wal_seq));
    }
    after(seq).filter(|_| !plant("sync-drops-local-writes"))
}

/// Is the store in `dir` nothing but a copy of the bucket `url`: no writer ever took that store with this folder, and
/// nobody wrote into it since? Such a folder can be replaced whatever it holds. Works for a store of every format, and
/// says no when it is not sure.
pub(crate) fn only_a_copy(dir: &Path, url: &str) -> bool {
    let Ok(Some(note)) = read_note(dir) else { return false };
    let (true, true, None, Some(seq)) = (note.url == url, note.ids.is_empty(), &note.download_of, note.wal_seq) else { return false };
    let Ok(folders) = live_folders(dir) else { return false };
    // A writer that opened the folder left a write log, or a commit with a later write.
    folders.iter().all(|live| {
        std::fs::read_dir(live.join("wal")).map_or(true, |mut files| files.next().is_none())
            && ["meta.json", "traces/meta.json"].iter().all(|meta| match std::fs::read(live.join(meta)) {
                Ok(b) => last_write(&b).is_some_and(|n| n <= seq),
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            })
    })
}

/// The store folder and every generation in it (docs/DESIGN-UPGRADE.md B3): where the files of a store can be, whatever
/// its record says.
fn live_folders(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = vec![dir.to_path_buf()];
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type()?.is_dir() && name.strip_prefix("gen-").is_some_and(|n| n.len() == 10 && n.bytes().all(|b| b.is_ascii_digit())) {
            out.push(e.path());
        }
    }
    Ok(out)
}

/// The write-log number in the payload of a `meta.json`, of any format version.
fn last_write(meta: &[u8]) -> Option<u64> {
    let meta: serde_json::Value = serde_json::from_slice(meta).ok()?;
    serde_json::from_str::<serde_json::Value>(meta["payload"].as_str()?).ok()?["wal_seq"].as_u64()
}

/// A copy that a build of another format version made: this build cannot read it, and the bucket has all of it. It is
/// deleted, and the folder is then one where a download did not finish. Every other folder stays as it is.
pub(crate) fn leave_other_format(dir: &Path, url: &str) -> Res<()> {
    if internals::door(dir, true).is_ok() || !only_a_copy(dir, url) {
        return Ok(()); // the next step asks the door again, and says what it refuses
    }
    let _locks = locks(dir)?;
    File::create(dir.join(RESTORING))?.sync_all()?;
    flush_folder(dir)?;
    // The record last: until it is gone, the door refuses the folder and this runs again. The files in the store folder
    // itself are deleted by the download (`fill`).
    for generation in live_folders(dir)?.iter().skip(1) {
        std::fs::remove_dir_all(generation)?;
    }
    match std::fs::remove_file(dir.join(RECORD)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    flush_folder(dir)
}

/// The question at the start of a reader that keeps a copy in `dir` (nothing is changed): the folder is empty, or holds
/// a copy of this bucket, or a store that can become one with nothing lost. An error says why not.
pub(crate) fn may_hold_a_copy(dir: &Path, url: &str, m: &Manifest) -> Res<()> {
    let no = |why: String| format!("{}: no folder for a copy of {url}: {why}. Nothing was changed. Give an empty --copy-dir", dir.display()).into();
    if only_a_copy(dir, url) {
        return Ok(());
    }
    internals::door(dir, true).map_err(|e| no(e.to_string()))?;
    if dir.join(RESTORING).exists() || !dir.join(RECORD).exists() {
        return Ok(());
    }
    match whole_store(dir)? {
        true => not_in_the_bucket(dir, url, read_note(dir)?.as_ref(), m).map_or(Ok(()), |why| Err(no(why))),
        false => Err(no(LOST.into())),
    }
}

/// The record of a store (`door.rs`).
const RECORD: &str = "store.json";
/// A record with no commit and no mark. Its write log can be all that is left of it.
const LOST: &str = "it has the record of a store and no `meta.json`: the store lost files";

/// The files of a store folder: the live folder, and what is in it.
struct Folder<'a> {
    live: PathBuf,
    m: &'a Manifest,
    /// The delete files whose object is known: name -> key.
    dels: BTreeMap<String, String>,
    read_all: bool,
}

/// A file that was being written when a process stopped: by this crate, or by a store that wrote one of the two lists of
/// an index (the core, `IndexDir::atomic_write`). Nobody writes now: the caller holds the writer lock.
fn half_written(name: &str) -> bool {
    let of_a_list = name.ends_with(".tmp") && (name.starts_with(".meta.json.") || name.starts_with("..managed.json."));
    of_a_list || name.ends_with(PART) || name.ends_with(WAITS)
}

/// Every file of the two index folders that this crate or Tantivy made: segment files (32 hex digits and a dot), and
/// files that were being written. In `packs/` also the packs, and what a pack job left there (a file or a folder). Names as in a manifest. Never a file that nobody here knows.
fn ours(live: &Path) -> Res<Vec<String>> {
    let mut out = Vec::new();
    // `packs/` is a folder of the store as the two index folders are: its packs, and what a pack job left, are swept
    // with them (the format step of the packs, gate 10; until then only the test format knew the folder).
    let subs: &[&str] = &["", "traces/", packs::DIR];
    for &sub in subs {
        let list = match std::fs::read_dir(live.join(sub)) {
            Ok(list) => list,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for e in list {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let segment = name.len() > 33 && name.as_bytes()[32] == b'.' && name.as_bytes()[..32].iter().all(u8::is_ascii_hexdigit);
            let ours = if sub == packs::DIR { packs::is_ours(&name) || half_written(&name) } else { e.file_type()?.is_file() && (segment || half_written(&name)) };
            if ours {
                out.push(format!("{sub}{name}"));
            }
        }
    }
    Ok(out)
}

impl Folder<'_> {
    /// The folder has this file of the manifest, as far as a cheap look can say (`sync`).
    fn has(&self, name: &str, at: &FileAt) -> bool {
        let path = self.live.join(name);
        std::fs::metadata(&path).is_ok_and(|md| md.is_file() && md.len() == at.size)
            && (!name.ends_with(".del") || self.dels.get(name) == Some(&at.key))
            && if packs::is_name(name) { packs::file_ok(&path, self.read_all) } else { internals::file_ok(&path, self.read_all) }
    }

    /// Deletes the files of `ours` that `keep` does not name. Returns how many.
    fn sweep(&self, keep: impl Fn(&str) -> bool) -> Res<u64> {
        let mut n = 0;
        for name in ours(&self.live)? {
            if !keep(&name) {
                let path = self.live.join(&name);
                // A pack job works in folders of its own.
                match if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) } {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => n += u64::from(!half_written(name.rsplit('/').next().unwrap_or(&name))),
                }
            }
        }
        Ok(n)
    }

    /// The files that are missing, and the bytes of the ones that are there.
    fn plan(&self) -> (Vec<(&String, &FileAt)>, Synced) {
        let mut done = Synced { manifest: self.m.n, wal_seq: self.m.wal_seq, ..Default::default() };
        let mut todo = Vec::new();
        for (name, at) in &self.m.files {
            if self.has(name, at) {
                (done.kept_files, done.kept_bytes) = (done.kept_files + 1, done.kept_bytes + at.size);
            } else {
                (done.fetched_files, done.fetched_bytes) = (done.fetched_files + 1, done.fetched_bytes + at.size);
                todo.push((name, at));
            }
        }
        (todo, done)
    }

    /// Makes the folders that the files of the manifest go to: `traces/`, and `packs/` when it names a pack.
    fn make_folders(&self) -> Res<()> {
        std::fs::create_dir_all(self.live.join("traces"))?;
        if self.has_packs() {
            std::fs::create_dir_all(self.live.join(packs::DIR))?;
        }
        Ok(())
    }

    fn has_packs(&self) -> bool {
        self.m.files.keys().any(|n| packs::is_name(n))
    }

    /// The names of the packs are on the drive, before a `meta.json` names them.
    fn flush_packs(&self) -> Res<()> {
        if self.has_packs() {
            flush_folder(&self.live.join(packs::DIR))?;
        }
        Ok(())
    }

    /// Both `meta.json` of the manifest, the one of the span index last: a folder with it is whole. With each the list
    /// of its files for Tantivy, which deletes only files that its list (`.managed.json`) names: without it, the files
    /// of a segment that is merged away later would stay on the disk until the next open.
    fn write_metas(&self) -> Res<()> {
        for (sub, meta) in [("traces/", &self.m.traces_meta), ("", &self.m.spans_meta)] {
            let mut managed: Vec<&str> = self.m.files.keys().filter_map(|n| if sub.is_empty() { (!n.contains('/')).then_some(n.as_str()) } else { n.strip_prefix(sub) }).collect();
            managed.push("meta.json");
            let mut list = serde_json::to_vec(&managed)?;
            list.push(b'\n');
            for (name, bytes) in [(".managed.json", list.as_slice()), ("meta.json", meta.as_bytes())] {
                let tmp = self.live.join(sub).join(format!("{name}{PART}"));
                let f = File::create(&tmp)?;
                std::io::Write::write_all(&mut &f, bytes)?;
                f.sync_all()?;
                drop(f);
                std::fs::rename(&tmp, self.live.join(sub).join(name))?;
            }
            step(if sub.is_empty() { "write meta.json" } else { "write traces/meta.json" });
        }
        flush_folder(&self.live.join("traces"))?;
        step("flush traces/");
        flush_folder(&self.live)?;
        step("flush folder");
        Ok(())
    }
}

/// Flushes a folder: the names in it are on the drive (on macOS a full flush, `F_FULLFSYNC`).
pub(crate) fn flush_folder(dir: &Path) -> Res<()> {
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// A file of the manifest is not in the bucket.
#[derive(Debug)]
pub(crate) struct Gone(pub String);

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not in the bucket any more: the cleanup of the writer deleted it during the download", self.0)
    }
}

impl std::error::Error for Gone {}

/// Is there room for `need` more bytes in `dir`, with the reserve of the volume left?
fn room(dir: &Path, need: u64, min_free_bytes: Option<u64>) -> Result<(), SyncError> {
    match internals::free_and_reserve(dir, min_free_bytes) {
        Some((free, reserve)) if need > 0 && free < need.saturating_add(reserve) => Err(SyncError::NoRoom { folder: dir.display().to_string(), need, reserve, free }),
        _ => Ok(()),
    }
}

/// Downloads `todo` into the live folder of `dir`, each under the name that `place` gives it. A file is written beside its place and renamed
/// when it is whole and on the disk. With an error everything that was whole stays (the next call needs it), but for a
/// disk with no room: then every file of this call goes.
fn download(bucket: &Bucket, dir: &Path, live: &Path, todo: &[(&String, &FileAt)], opts: &SyncOptions, place: impl Fn(&str) -> String + Sync) -> Res<()> {
    let (progress, place) = (opts.progress.as_deref(), &place);
    let stopped = || progress.is_some_and(|p| p.stop.load(Relaxed));
    let one = |name: &String, at: &FileAt| {
        let (to, tmp) = (live.join(place(name)), live.join(format!("{name}{PART}")));
        let (name, at) = (name.clone(), at.clone());
        async move {
            if stopped() {
                return Err(SyncError::Stopped.into());
            }
            // Another program can fill the volume meanwhile: never under the reserve.
            room(dir, at.size, opts.min_free_bytes)?;
            let failed = |e: object_store::Error| -> Box<dyn std::error::Error + Send + Sync> {
                match redact::s3("GET seg", &e) {
                    f if f.not_found => Gone(name.clone()).into(),
                    f => f.into(),
                }
            };
            let mut body = bucket.s3().get(&bucket.key(&at.key)).await.map_err(failed)?.into_stream();
            let mut f = tokio::fs::File::create(&tmp).await?;
            let mut n = 0u64;
            let res: Res<()> = async {
                while let Some(chunk) = body.next().await {
                    let chunk = chunk.map_err(redact::on("GET seg"))?;
                    n += chunk.len() as u64;
                    f.write_all(&chunk).await?;
                    if let Some(p) = progress {
                        p.bytes.fetch_add(chunk.len() as u64, Relaxed);
                    }
                    if stopped() {
                        return Err(SyncError::Stopped.into());
                    }
                }
                if n != at.size {
                    return Err(format!("{}: {}: {n} bytes, the manifest says {}", bucket.url, at.key, at.size).into());
                }
                f.sync_data().await?;
                Ok(())
            }
            .await;
            drop(f);
            if let Err(e) = res {
                if let Some(p) = progress {
                    p.bytes.fetch_sub(n, Relaxed);
                }
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e);
            }
            tokio::fs::rename(&tmp, &to).await?;
            step("a file");
            Res::Ok(())
        }
    };
    let res = bucket.block(futures::stream::iter(todo.iter().map(|(name, at)| wire::sized(at.size, one(name, at)))).buffer_unordered(opts.parallel.max(1)).try_collect::<Vec<()>>());
    let Err(e) = res else { return Ok(()) };
    let full = e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded));
    if !full && !matches!(e.downcast_ref::<SyncError>(), Some(SyncError::NoRoom { .. })) {
        return Err(e);
    }
    for (name, _) in todo {
        for name in [place(name), format!("{name}{PART}")] {
            let _ = std::fs::remove_file(live.join(name));
        }
    }
    let need = todo.iter().map(|(_, at)| at.size).sum();
    let (free, reserve) = internals::free_and_reserve(dir, opts.min_free_bytes).unwrap_or_default();
    Err(SyncError::NoRoom { folder: dir.display().to_string(), need, reserve, free }.into())
}

fn told(opts: &SyncOptions, m: &Manifest, done: &Synced) {
    if let Some(p) = &opts.progress {
        p.manifest.store(m.n, Relaxed);
        p.target_bytes.store(done.kept_bytes + done.fetched_bytes, Relaxed);
        p.bytes.store(done.kept_bytes, Relaxed);
    }
}

/// The download into a folder with no whole store: an empty one, or one with the mark. The folder has the mark after it:
/// `finish` takes it away. The caller holds the writer lock of the folder.
///
/// The flush order (docs/DESIGN-UPGRADE.md B9, built in gate D): the mark and the folder are flushed BEFORE the first
/// byte of the download, so that after a power cut a folder with files of the download has the mark; each file is
/// flushed; both `meta.json`; then `traces/` and the live folder, so that the whole download is on the drive before
/// `finish` writes the record and takes the mark away.
pub(crate) fn fill(bucket: &Bucket, dir: &Path, m: &Manifest, opts: &SyncOptions) -> Res<Synced> {
    std::fs::create_dir_all(dir)?;
    // A switch that stopped in the middle goes on in the folder where it was: the generation that the record names.
    let live = internals::live_folder_of_any(dir)?;
    // Never a delete file: the note may be of the state before the one whose files are here.
    let folder = Folder { live, m, dels: BTreeMap::new(), read_all: opts.check_bytes };
    let again = dir.join(RESTORING).exists();
    // The files of another download, or of the state before: nothing needs them, and their room is needed now. (A file
    // of the target is looked at below.)
    let mut deleted = if again { folder.sweep(|n| m.files.contains_key(n))? } else { 0 };
    let (todo, done) = folder.plan();
    told(opts, m, &done);
    room(dir, done.fetched_bytes, opts.min_free_bytes)?;
    if folder.live.join("meta.json").exists() {
        // A read-only store can still be open here, from the time before the switch that stopped.
        internals::begin_switch(dir)?;
    } else {
        File::create(dir.join(RESTORING))?.sync_all()?;
        step("make mark");
        step("flush mark");
        flush_folder(dir)?;
        step("flush folder");
    }
    drop_log(&folder.live)?;
    folder.make_folders()?;
    download(bucket, dir, &folder.live, &todo, opts, str::to_string)?;
    folder.flush_packs()?;
    step("download files");
    folder.write_metas()?;
    deleted += folder.sweep(|n| m.files.contains_key(n))?;
    Ok(Synced { deleted_files: deleted, ..done })
}

/// The folder is whole: it is a store from now on. Its record first (with its own flushes), then the mark goes, and the
/// folder is flushed. The caller holds the writer lock of the folder (as for the download: the mark of another download
/// must not be taken away). `number`: the format of the manifest.
pub(crate) fn finish(dir: &Path, number: u32) -> Res<()> {
    internals::write_record(dir, number)?;
    step("write record");
    internals::end_switch(dir)?;
    step("remove mark");
    step("flush folder");
    Ok(())
}

/// The write log and the spool of the state before: the records in them must never be applied to the new one.
fn drop_log(live: &Path) -> Res<()> {
    for name in ["wal", "spool"] {
        match std::fs::remove_dir_all(live.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// From a whole store to the state of `m`. The old state stays whole and in use until every file of the new one is on
/// the drive.
fn switch(bucket: &Bucket, dir: &Path, m: &Manifest, note: Note, opts: &SyncOptions) -> Res<Synced> {
    let live = internals::live_folder(dir)?;
    let read = |name: &str| std::fs::read(live.join(name));
    let (spans_meta, traces_meta) = (read("meta.json")?, read("traces/meta.json").unwrap_or_default());
    let same = spans_meta == m.spans_meta.as_bytes() && traces_meta == m.traces_meta.as_bytes();
    // The names that the old state uses. (A traces index with no `meta.json` uses none: the store does not open.) None: they cannot be read (a payload whose list of packs is damaged, which the
    // door does not read). Then every whole file here may be one of them, and none goes before the switch (D-pack-int5-2).
    let old: Option<HashSet<String>> = match traces_meta.is_empty() {
        true => Some(HashSet::new()),
        false => names(&CommitPoint { wal_seq: 0, spans_meta, traces_meta }).map(|n| n.into_iter().collect()).ok(),
    };
    let of_old = |name: &str| old.as_ref().map_or(!half_written(name.rsplit('/').next().unwrap_or(name)), |old| old.contains(name));
    let dels = if note.url == bucket.url { note.dels.clone() } else { BTreeMap::new() };
    let folder = Folder { live, m, dels, read_all: opts.check_bytes };
    // What an earlier call left: files half written, and files that neither state names.
    let mut deleted = folder.sweep(|n| of_old(n) || m.files.contains_key(n))?;
    let (todo, done) = folder.plan();
    told(opts, m, &done);
    let new_note = Note::at(&bucket.url, m);
    if same && todo.is_empty() && !internals::writes_after(dir, m.wal_seq).unwrap_or(true) {
        // Nothing to switch to. (The note can be of an earlier manifest of the same commit: a renewal of the lease.)
        if note != new_note {
            write_note(dir, &new_note, true)?;
        }
        return Ok(Synced { deleted_files: deleted, ..done });
    }
    room(dir, done.fetched_bytes, opts.min_free_bytes)?;
    folder.make_folders()?;
    let waits = |name: &str| of_old(name) && folder.live.join(name).exists();
    let waiting: Vec<&String> = todo.iter().map(|t| t.0).filter(|n| waits(n)).collect();
    let place = |name: &str| if waiting.iter().any(|w| *w == name) { format!("{name}{WAITS}") } else { name.to_string() };
    download(bucket, dir, &folder.live, &todo, opts, place)?;
    flush_folder(&folder.live.join("traces"))?;
    folder.flush_packs()?;
    flush_folder(&folder.live)?;
    step("download files");
    internals::begin_switch(dir)?;
    step("begin switch");
    drop_log(&folder.live)?;
    step("drop log");
    for name in &waiting {
        std::fs::rename(folder.live.join(format!("{name}{WAITS}")), folder.live.join(name))?;
        step("a file that waited");
    }
    folder.write_metas()?;
    write_note(dir, &new_note, true)?;
    flush_folder(dir)?;
    step("write note");
    internals::end_switch(dir)?;
    step("end switch");
    // A reader that is open keeps the files of its state open by itself: a file that is deleted stays readable.
    deleted += folder.sweep(|n| m.files.contains_key(n))?;
    step("delete old files");
    Ok(Synced { deleted_files: deleted, ..done })
}
