//! A backup of a store while its writer runs (ANU-114; docs/PLAN.md D425 to D431, and D545 to D547 of ANU-136).
//!
//! The copy is the last commit of the store: both `meta.json` at one write-log number, and the segment files that
//! they name, and the pack files that the payload of the span index names (docs/pack-design.md section 10; a build
//! with packs only). Those files never change once a `meta.json` names them (`CommitPoint::files`), so a copy of them
//! is a whole store as of that commit, whatever the writer does meanwhile. Of `packs/` only the named files are
//! copied: never the files of a pack job in work, which hold text too. Nothing else of the folder is copied: not the
//! write log (every record up to the commit is in the indexes, and the records after it are not part of the
//! backup), not the spool, the locks, the mark of a damaged log, or the note and the lock of an S3 writer.
//!
//! The one race: a merge of the writer, or the clean-up after a commit, deletes the files of an older `meta.json`
//! (Tantivy's garbage collection, which always keeps the files of the `meta.json` on disk). So the backup reads
//! both `meta.json`, then OPENS every file they name, and copies from the open files: on Unix a deleted file stays
//! readable while it is open. A file that is gone before its open means that the writer moved on: the backup reads
//! the new `meta.json` and opens again (as a read-only store does, `Follow::open`). It writes nothing in the store
//! folder and never holds a lock that a running writer needs, so it cannot block or damage the live store, also when
//! it is killed. In two cases it asks the writer lock (shared, for a moment, which a writer that starts waits out)
//! whether a writer runs. The write log holds records after the commit: with no writer those accepted writes would be
//! missing, and the backup is refused (D431). There is no whole commit to copy (the two indexes are at two
//! commits): with a writer it waits for one, with none it is refused at once (`snapshot`).
//!
//! The copy goes into a new or empty folder. Its order (as the S3 download, D254): the mark `backup-unfinished` and
//! the folder are flushed before the first byte; each file; both `.managed.json` and `meta.json` (the span index's
//! last); `traces/` and the folder are flushed; the record `store.json`; then the mark goes and the folder is
//! flushed. Every open refuses a folder with the mark (door.rs), and a folder with files and no record. On an error
//! (a full disk, a read that fails) the backup deletes what it made, and only that. At the end it opens the copy
//! read-only and counts its spans and traces: a copy that does not open is deleted and is an error.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::store::{commit_seq, testing, CommitPoint, WriterLook, Writing, TRACES_DIR};
use crate::{Error, Options, Result, Store};

/// The mark of a backup that did not finish, in the folder of the copy.
///
/// A folder with it is not a store: every open refuses it. The backup makes it before the first byte of the copy and
/// removes it as its last step.
pub const UNFINISHED_BACKUP: &str = "backup-unfinished";

/// The waits of a backup for a whole commit of a live writer, in ms (`snapshot`, D545): [the end, the first line that
/// says that it waits, the time between two lines].
pub(crate) const WAIT_MS: [u64; 3] = [600_000, 2_000, 30_000];

/// What a backup copied (`magpiedb::backup`, `Store::backup`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    /// The last write-log record that the copy holds: the commit it is a copy of. Every write that the store had
    /// committed then is in the copy, and none after it.
    pub wal_seq: u64,
    /// Spans and traces of the copy, counted by a read-only open of the copy.
    pub spans: u64,
    pub traces: u64,
    /// Files copied (the segment files of both indexes, and both `meta.json`), and their bytes as on disk.
    pub files: usize,
    pub bytes: u64,
}

fn refuse(msg: String) -> Error {
    Error::Io(io::Error::other(msg))
}

/// Copies the store in `from` into `to`, while a writer may run on `from` (in this process or another).
///
/// `to` is a folder that is not there or is empty (names that start with a dot excepted). The copy is a store: it opens
/// for writing, read-only, and with `magpie-server --dir`.
///
/// The copy holds the store's last commit when the backup read it. A writer commits on its own timer
/// (`Options::commit_interval`); `Store::backup` on a writer commits first, so that every write accepted before the
/// call is in the copy.
///
/// While the writer is between the two commits of one commit there is no whole commit to copy: the call waits for it,
/// up to 10 minutes.
///
/// These are errors:
///
/// - `from` is no store of this build, or has no commit yet.
/// - The writer of `from` ended (a crash, a kill) with accepted writes that only its write log holds: a copy would miss
///   them. Open the store for writing once, then back it up.
/// - The two indexes of `from` are at two commits and no writer runs (it stopped between them). Open the store for
///   writing once, then back it up.
/// - `to` is not empty, or lies inside the store folder.
/// - The volume of `to` has too little room (`DISK_FULL:`). A copy on the volume of the store must also leave the
///   default reserve of a store free there (`backup_keeping` takes another).
/// - The system is not Unix.
// Unix only: the copy reads files that a merge may have deleted. "No store of this build": the door (door.rs). Only the
// next writer applies the records of the log that no commit holds (`all_committed`). See also the top of this file.
pub fn backup(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<BackupReport> {
    backup_keeping(from, to, None, &mut |_| {})
}

/// As `backup`, but the caller says how much space stays free on the volume of the store.
///
/// `min_free_bytes`: when the copy goes there, it leaves this many bytes free, so that it does not make the store
/// refuse writes. Give the reserve of the store (`Options::min_free_bytes`, `--min-free-mb` of magpie-server);
/// `Store::backup` gives its own. None: the default reserve.
///
/// `waiting` gets a line for a person each time the backup says that it still waits for a whole commit, and why: after
/// 2 s, then every 30 s.
// `WAIT_MS` has the times. `magpie-server backup` prints the lines on stderr.
pub fn backup_keeping(from: impl AsRef<Path>, to: impl AsRef<Path>, min_free_bytes: Option<u64>, waiting: &mut dyn FnMut(&str)) -> Result<BackupReport> {
    let (from, to) = (from.as_ref(), to.as_ref());
    if cfg!(not(unix)) {
        // A file that a merge deletes must stay readable while it is open: proven on Unix only.
        return Err(refuse("a backup of a running store works on Unix only (Linux, macOS). Stop the writer, and copy the folder".into()));
    }
    let mut steps = Steps(0);
    // The door first: a store of another build, a download or a backup that did not finish, a folder with files and
    // no record. It only reads.
    // `live`: the folder of the files of the store (the store folder, or its generation after an upgrade). The copy
    // is a store with its files in its own folder, whatever the layout of the source (docs/DESIGN-UPGRADE.md B3).
    let crate::door::Look::Store { live } = crate::door::look(from, false)? else {
        return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, format!("no store at {}", from.display()))));
    };
    inside(from, to)?;
    let snap = snapshot(from, &live, waiting).map_err(|e| named(e, &live, from))?;
    steps.step("snapshot");
    all_committed(from, &live, snap.point.wal_seq)?;
    let bytes = snap.files.iter().map(|h| h.len).sum::<u64>() + (snap.point.spans_meta.len() + snap.point.traces_meta.len()) as u64;
    room(from, to, bytes, min_free_bytes)?;
    let target = Target::claim(to, &mut steps)?;
    let mut guard = Unfinished(Some(&target));
    let copied = copy(&snap, to, &mut steps)?;
    let report = (|| -> Result<BackupReport> {
        // The copy is a store now. A read-only open counts it: a copy that does not open is not a backup.
        let st = Store::open(to, Options { read_only: true, ..Default::default() })?;
        let report = BackupReport { wal_seq: snap.point.wal_seq, spans: st.span_count(), traces: st.trace_count(), files: copied, bytes };
        drop(st);
        Ok(report)
    })()
    .map_err(|e| refuse(format!("{}: the copy does not open, so it was deleted: {e}", to.display())))?;
    steps.step("verified");
    guard.0 = None;
    Ok(report)
}

/// Refuses a store whose writer ended with accepted writes that no commit holds (a crash, a kill): they are only in
/// the write log, and only the next writer applies them, so a copy of the last commit would miss them (review of
/// ANU-114: a backup after a `kill -9` said exit 0 and held 9 of 24 spans). With a writer running they are its
/// own: it commits them, and the copy is its last commit, as documented. The log is read first: the writer lock is
/// asked only when it holds such records (a running writer's lock is then refused at once, and is never held).
/// `from`: the store folder (the writer lock). `live`: the folder of its files (the write log).
fn all_committed(from: &Path, live: &Path, seq: u64) -> Result<()> {
    match crate::wal::records_after(live, seq)? {
        0 => Ok(()),
        _ if crate::store::writer_runs(from)? => Ok(()),
        n => {
            let (s, is, them) = if n == 1 { ("", "is", "it") } else { ("s", "are", "them") };
            Err(refuse(format!(
                "{}: {n} accepted write{s} {is} only in the write log: the writer of the store ended (a crash or a kill) before its next commit, and only the next writer applies the log. A backup now would miss {them}. Open the store for writing once (start the server on it: it applies the log at its start; a server with --tenants-dir opens a tenant at its first request, so send one request for that tenant), then back it up, or back it up while the server runs. Nothing was copied",
                from.display()
            )))
        }
    }
}

/// An error of the snapshot names the store folder, not the folder of its generation.
fn named(e: Error, live: &Path, from: &Path) -> Error {
    match e {
        Error::Io(io) if live != from => Error::Io(io::Error::new(io.kind(), io.to_string().replace(&live.display().to_string(), &from.display().to_string()))),
        e => e,
    }
}

/// Refuses a target folder inside the store folder (the copy would be files of the store's folder).
fn inside(from: &Path, to: &Path) -> Result<()> {
    let from = fs::canonicalize(from)?;
    if absolute(to)?.starts_with(&from) {
        return Err(refuse(format!("{}: the backup folder is inside the store folder {}: give a folder outside it", to.display(), from.display())));
    }
    Ok(())
}

/// The path with its nearest folder that is there made canonical (links, `..`), and the rest added as it is.
fn absolute(p: &Path) -> Result<PathBuf> {
    let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
    let mut rest = vec![];
    let mut at = p.as_path();
    loop {
        match fs::canonicalize(at) {
            Ok(mut real) => {
                for c in rest.iter().rev() {
                    real.push(c);
                }
                return Ok(real);
            }
            Err(_) => match (at.parent(), at.components().next_back()) {
                (Some(up), Some(Component::Normal(name))) => {
                    rest.push(name.to_os_string());
                    at = up;
                }
                // `..` or `.` at the end of a path that is not there: as it is.
                _ => return Ok(p),
            },
        }
    }
}

/// The steps of one backup, for the tests of a crash in the middle (`testing::BACKUP_ABORT_AT`,
/// `testing::BACKUP_STEPS`).
struct Steps(u64);

impl Steps {
    fn step(&mut self, name: &str) {
        self.0 += 1;
        testing::BACKUP_STEPS.with_borrow_mut(|s| {
            if let Some(s) = s {
                s.push(name.to_string());
            }
        });
        if testing::BACKUP_ABORT_AT.load(std::sync::atomic::Ordering::Relaxed) == self.0 {
            std::process::abort();
        }
    }
}

/// A file of the commit, open (relative to the store folder), and its length when it was opened.
struct Held {
    rel: PathBuf,
    file: File,
    len: u64,
}

/// The commit to copy, and every file it names, open.
struct Snapshot {
    point: CommitPoint,
    files: Vec<Held>,
}

/// Both `meta.json` at one commit, and every file they name, open. `root`: the store folder (the writer lock); `from`:
/// the folder of its files.
///
/// A LIVE writer can be between its two commits, or its merges can delete files before they are opened: it waits, and
/// tells `waiting` why, up to `WAIT_MS` (D545). Before the order of D549 a busy machine was apart for up to 9.4 s of a
/// commit (F141), and for more than 10 s, the limit of before, with four test runs on it. 10 minutes is far over both,
/// and still an end for a writer that hangs. With NO writer running nothing changes any more: refused at once, with the
/// way out (D546).
fn snapshot(root: &Path, from: &Path, waiting: &mut dyn FnMut(&str)) -> Result<Snapshot> {
    let what = from.display().to_string();
    let [end, first, next] = testing::BACKUP_WAIT.get().map(Duration::from_millis);
    let mut look = WriterLook::new(Some(root));
    let mut tell = look.started + first;
    loop {
        // Spans first: the traces index commits first, so it is then at the same commit or ahead (`Follow::newest`).
        let metas = [fs::read(from.join("meta.json"))?, fs::read(from.join(TRACES_DIR).join("meta.json"))?];
        let gone = match (commit_seq(&metas[0], &what)?, commit_seq(&metas[1], &what)?) {
            (Some(a), Some(b)) if a == b => {
                let [spans_meta, traces_meta] = metas.clone();
                let point = CommitPoint { wal_seq: a, spans_meta, traces_meta };
                if let Some(between) = testing::BACKUP_READ.with_borrow_mut(|b| b.take()) {
                    between();
                }
                match open_all(from, &point)? {
                    Ok(files) => return Ok(Snapshot { point, files }),
                    Err(gone) => Some(gone),
                }
            }
            (Some(_), Some(_)) => None,
            _ => return Err(refuse(format!("{what}: the store has no commit yet: open it for writing once, then back it up"))),
        };
        if look.writer(&metas)? == Writing::Stopped {
            return Err(refuse(match gone {
                None => format!(
                    "{what}: the two indexes of the store are at different commits, and no writer runs: the last one stopped between its two commits (a crash or a kill). Open the store for writing once (start the server on it; a server with --tenants-dir opens a tenant at its first request, so send one request for that tenant): that repairs it. Then back it up. Nothing was copied"
                ),
                Some(gone) => format!("{what}: the file {} of the last commit is not there, and no writer runs: the store is damaged. Nothing was copied", gone.display()),
            }));
        }
        let why = match gone {
            None => "the writer of the store runs and is between the two commits of one commit (a busy machine; or a write of it failed: see its log)",
            Some(_) => "the writer of the store runs, and its merges deleted files of each commit before the backup could open them",
        };
        let now = Instant::now();
        if now >= look.started + end {
            return Err(refuse(format!("{what}: no whole commit to copy in {end:?}: {why}. Nothing was copied: run the backup again")));
        }
        if now >= tell {
            tell = now + next;
            waiting(&format!(
                "{}: waits for a whole commit, {} s so far: {why}. The copy starts by itself; the backup gives up after {} min",
                root.display(),
                (now - look.started).as_secs(),
                end.as_secs() / 60
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Opens every file of the commit. The inner Err: this one is gone (a merge or the clean-up of a later commit deleted
/// it).
fn open_all(from: &Path, point: &CommitPoint) -> Result<std::result::Result<Vec<Held>, PathBuf>> {
    let mut out = vec![];
    let files = point.files()?;
    let n = files.len();
    for rel in files {
        match File::open(from.join(&rel)) {
            Ok(file) => {
                let len = file.metadata()?.len();
                out.push(Held { rel, file, len });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Err(rel)),
            // EMFILE, 24 on Linux and macOS: the soft limit of open files (magpie-server raises it to the hard one).
            Err(e) if e.raw_os_error() == Some(24) => {
                return Err(refuse(format!(
                    "{}: the backup holds every file of the commit open at once ({n} files: a merge may delete them during the copy), and this process may open fewer ({e}). Raise the limit of open files (`ulimit -n`), then back it up again. Nothing was copied",
                    from.display()
                )))
            }
            Err(e) => return Err(refuse(format!("{}: {e}", from.join(&rel).display()))),
        }
    }
    Ok(Ok(out))
}

/// The bytes that a copy of `bytes` bytes needs on its volume: the bytes, a part more for the blocks of the file
/// system, and 1 MiB.
fn needs(bytes: u64) -> u64 {
    bytes.saturating_add(bytes / 16).saturating_add(1 << 20)
}

/// Refuses a backup whose volume has not the room for it (`DISK_FULL:`, an error of the kind `StorageFull`). On the
/// volume of the store, the reserve of the store stays free too (`min_free`; None: `space::default_reserve`): the
/// copy must not make the live store refuse writes. A volume that gives no numbers is not looked at (the copy then
/// fails by itself, or not).
fn room(from: &Path, to: &Path, bytes: u64, min_free: Option<u64>) -> Result<()> {
    let to = absolute(to)?;
    let Some(there) = to.ancestors().find(|p| p.exists()) else { return Ok(()) };
    let Ok((free, total)) = crate::space::volume(there) else { return Ok(()) };
    let same = same_volume(from, there);
    let reserve = if same { min_free.unwrap_or_else(|| crate::space::default_reserve(total)) } else { 0 };
    let need = needs(bytes).saturating_add(reserve);
    if free < need {
        let mb = |b: u64| b.div_ceil(1 << 20);
        let why = if same {
            format!(
                " (the copy, and the {} MB that the store keeps free on its volume: min_free_bytes, --min-free-mb of magpie-server, by default 5% and at most 1 GiB; the backup is on the volume of the store)",
                mb(reserve)
            )
        } else {
            String::new()
        };
        return Err(Error::Io(io::Error::new(
            io::ErrorKind::StorageFull,
            format!("DISK_FULL: the backup needs {} MB on the volume of {}{why}, and it has {} MB free. Nothing was copied; the store was not changed", mb(need), to.display(), mb(free)),
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((fs::metadata(a), fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev())
}

#[cfg(not(unix))]
fn same_volume(_: &Path, _: &Path) -> bool {
    true
}

/// The folder of the copy, taken for this backup.
struct Target {
    dir: PathBuf,
    /// This backup made the folder (else it was there, empty).
    made: bool,
    /// The names that were in the folder before (names with a dot): what a clean-up keeps.
    before: HashSet<OsString>,
}

impl Target {
    /// Makes the folder, or takes an empty one, and makes the mark in it (`create_new`: a second backup into the same
    /// folder at the same time is refused here). The mark and the folder are flushed before the first byte.
    fn claim(to: &Path, steps: &mut Steps) -> Result<Target> {
        let (made, before) = match fs::read_dir(to) {
            Ok(list) => {
                let names: HashSet<OsString> = list.map(|e| e.map(|e| e.file_name())).collect::<io::Result<_>>()?;
                if names.contains(std::ffi::OsStr::new(UNFINISHED_BACKUP)) {
                    return Err(refuse(format!(
                        "{}: holds a backup that did not finish (the file {UNFINISHED_BACKUP} is there): delete the folder, or give another one",
                        to.display()
                    )));
                }
                if let Some(n) = names.iter().find(|n| !n.to_string_lossy().starts_with('.')) {
                    return Err(refuse(format!("{}: the folder is not empty ({:?} is there): a backup goes into a new folder or an empty one", to.display(), n)));
                }
                (false, names)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if let Some(up) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(up)?;
                }
                fs::create_dir(to).map_err(|e| refuse(format!("{}: cannot make the folder of the backup: {e}", to.display())))?;
                (true, HashSet::new())
            }
            Err(e) => return Err(refuse(format!("{}: {e}", to.display()))),
        };
        let target = Target { dir: to.to_path_buf(), made, before };
        let mut guard = Unfinished(Some(&target));
        steps.step("folder");
        let mut mark = OpenOptions::new().write(true).create_new(true).open(to.join(UNFINISHED_BACKUP)).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => refuse(format!("{}: another backup into this folder started at the same time", to.display())),
            _ => refuse(format!("{}: {e}", to.join(UNFINISHED_BACKUP).display())),
        })?;
        mark.write_all(b"A backup of a Magpie store into this folder did not finish: the folder is not a whole store. Delete it, and make the backup again.\n")?;
        mark.sync_all()?; // on macOS: F_FULLFSYNC
        drop(mark);
        flush_folder(to)?;
        if made {
            if let Some(up) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
                flush_folder(up)?;
            }
        }
        steps.step("mark");
        guard.0 = None;
        drop(guard);
        Ok(target)
    }

    /// Deletes what this backup made in the folder, and the folder if it made it.
    fn remove(&self) -> io::Result<()> {
        if self.made {
            return fs::remove_dir_all(&self.dir);
        }
        for e in fs::read_dir(&self.dir)? {
            let e = e?;
            if self.before.contains(&e.file_name()) {
                continue;
            }
            match e.file_type()?.is_dir() {
                true => fs::remove_dir_all(e.path())?,
                false => fs::remove_file(e.path())?,
            }
        }
        Ok(())
    }
}

/// Deletes the copy when the backup ends with an error (or a panic), unless it is taken away.
struct Unfinished<'a>(Option<&'a Target>);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            if let Err(e) = t.remove() {
                eprintln!("magpiedb: the unfinished backup in {} could not be deleted ({e}): delete it by hand", t.dir.display());
            }
        }
    }
}

/// A flush of a folder: the names in it are on stable storage (on macOS a full flush of the drive, `F_FULLFSYNC`,
/// which puts every file that was written before with a plain `fsync` there too).
fn flush_folder(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()?;
    tell_flushed(dir);
    Ok(())
}

/// The data of a file of the copy goes to the disk (`dir::to_disk`).
fn file_to_disk(file: &File, path: &Path) -> io::Result<()> {
    crate::dir::to_disk(file)?;
    tell_flushed(path);
    Ok(())
}

/// The tests read what a backup flushed, in order (`testing::BACKUP_FLUSHED`).
fn tell_flushed(path: &Path) {
    testing::BACKUP_FLUSHED.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.push(path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
        }
    });
}

/// The bytes of a read and a write of the copy.
const CHUNK: usize = 1 << 20;

/// Copies the files of the snapshot, then the lists of managed files and both `meta.json`, then the record, then
/// removes the mark. Returns the count of files copied (both `meta.json` included).
fn copy(snap: &Snapshot, to: &Path, steps: &mut Steps) -> Result<usize> {
    fs::create_dir(to.join(TRACES_DIR)).map_err(|e| full(e, to))?;
    // The packs of the commit (docs/pack-design.md section 10): only a store with packs has the folder.
    let packs = snap.files.iter().any(|h| h.rel.starts_with(crate::packs::DIR));
    if packs {
        fs::create_dir(to.join(crate::packs::DIR)).map_err(|e| full(e, to))?;
    }
    let mut buf = vec![0u8; CHUNK];
    let mut copied = 0usize;
    for h in &snap.files {
        copy_file(h, &to.join(&h.rel), &mut buf).map_err(|e| full(e, to))?;
        copied += 1;
        testing::BACKUP_HOLD.with_borrow_mut(|hold| {
            if hold.as_ref().is_some_and(|(after, _)| *after == copied) {
                if let Some((_, h)) = hold.take() {
                    h.wait();
                }
            }
        });
        steps.step("file");
    }
    // Tantivy deletes only files that its list names (`.managed.json`): without it, the files of a segment that is
    // merged away later would stay on the disk until the next open of a writer. Then `meta.json`: the span index's
    // last, as the S3 download (a folder with it and the record is whole).
    for (sub, meta) in [(Path::new(TRACES_DIR), &snap.point.traces_meta), (Path::new(""), &snap.point.spans_meta)] {
        let mut managed: Vec<String> = snap.files.iter().filter_map(|h| h.rel.strip_prefix(sub).ok().filter(|r| r.components().count() == 1)).map(|r| r.to_string_lossy().into_owned()).collect();
        managed.push("meta.json".into());
        let mut list = serde_json::to_vec(&managed).map_err(io::Error::other)?;
        list.push(b'\n');
        write_new(&to.join(sub).join(".managed.json"), &list).map_err(|e| full(e, to))?;
        steps.step("managed");
        write_new(&to.join(sub).join("meta.json"), meta).map_err(|e| full(e, to))?;
        copied += 1;
        steps.step("meta");
    }
    flush_folder(&to.join(TRACES_DIR))?;
    if packs {
        flush_folder(&to.join(crate::packs::DIR))?;
    }
    flush_folder(to)?;
    steps.step("flush");
    crate::door::write_record(to).map_err(|e| match e {
        Error::Io(e) => full(e, to),
        e => e,
    })?;
    steps.step("record");
    fs::remove_file(to.join(UNFINISHED_BACKUP))?;
    steps.step("unmark");
    flush_folder(to)?;
    if let Some(up) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        flush_folder(up)?;
    }
    steps.step("flush folder");
    Ok(copied)
}

/// An error of a write of the copy; a full disk says `DISK_FULL:`.
fn full(e: io::Error, to: &Path) -> Error {
    if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) {
        return Error::Io(io::Error::new(
            e.kind(),
            format!("DISK_FULL: the volume of {} is full ({e}): the backup stopped and deleted what it had copied. The store was not changed", to.display()),
        ));
    }
    Error::Io(e)
}

/// Copies one open file of the store into a new file, checks its length, gives back the blocks past its end (on
/// APFS, as a segment file of the store does: dir.rs `release_slack`) and moves its data to the disk.
fn copy_file(h: &Held, to: &Path, buf: &mut [u8]) -> io::Result<()> {
    let mut out = OpenOptions::new().write(true).create_new(true).open(to)?;
    let (mut src, mut n) = (&h.file, 0u64);
    loop {
        let k = match src.read(buf) {
            Ok(0) => break,
            Ok(k) => k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: a read of the store's file failed: {e}", h.rel.display()))),
        };
        out.write_all(&buf[..k])?;
        n += k as u64;
    }
    if n != h.len {
        return Err(io::Error::other(format!("{}: {n} bytes copied, the file had {} when it was opened", h.rel.display(), h.len)));
    }
    crate::dir::release_slack(&out)?;
    file_to_disk(&out, to)
}

/// A new file with these bytes, moved to the disk.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    crate::dir::to_disk(&f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_made_absolute_through_the_folders_that_are_there() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-backup-absolute-{}-{nanos}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let real = fs::canonicalize(&d).unwrap();
        assert_eq!(absolute(&d.join("a/b")).unwrap(), real.join("a/b"));
        fs::create_dir(d.join("x")).unwrap();
        assert_eq!(absolute(&d.join("x/../y")).unwrap(), real.join("y"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_room_of_a_copy_has_a_margin() {
        assert_eq!(needs(0), 1 << 20);
        assert_eq!(needs(16 << 20), (17 << 20) + (1 << 20));
    }
}
