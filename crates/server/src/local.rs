//! The one store of a server on local disk, which the server can open again (D-FULL-c to D-FULL-f; the design is in
//! `crates/core/docs/agent-storage.md`, "A full disk").
//!
//! A writer that failed (a write on a full disk, any other failure of the writer thread) cannot go on: only
//! `Store::open` knows how to go on from a write log whose last record may be cut. So the server does what a
//! restart does, by itself: it closes the store and opens it again. While the store cannot be opened for writing it
//! is open read-only, so queries answer, and the server tries again with a longer wait each time. Nothing is
//! written to disk for this: a stop at any point is a stop of a server that is starting.
//!
//! One task calls `look` once a second. It also writes the log lines: one line when the state changes, never one
//! for each request.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use magpiedb::{Health, Options, Store};

use crate::Failure;

/// The wait before the next try to open the store for writing: it starts here and doubles up to `LONGEST`.
const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(30);

/// How long one look waits for the requests that hold a failed store, before it lets them go on and comes back at
/// the next look. (A request holds the store while its call runs.)
const BUSY: Duration = Duration::from_secs(5);

/// What `/healthz` says. The route is public: no path, no number, no tenant.
pub(crate) const HEALTHY: &str = "ok\n";
pub(crate) const NEARLY_FULL: &str = "writes are refused: the disk is nearly full\n";
pub(crate) const CANNOT_WRITE: &str = "writes are refused: the store cannot write\n";

/// What the log said last.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Said {
    Writes,
    NearlyFull,
    Cannot,
}

struct State {
    said: Said,
    /// Not before this: the next try to open the store for writing.
    next: Instant,
    wait: Duration,
    /// `Store::refused_writes` at the last look: a time with refused writes that was shorter than a look is in
    /// the log too.
    refused: u64,
}

pub struct Local {
    dir: PathBuf,
    opts: Options,
    /// The retention of `start_retention`: every later open for writing takes it. None: the one of `opts`.
    keep: OnceLock<Duration>,
    /// The store in use. A request takes a handle under the read lock; a reopen holds the write lock, so a
    /// request that comes then waits for the new store. None: nothing opens (the next look tries again).
    slot: RwLock<Option<Arc<Store>>>,
    state: Mutex<State>,
    /// Why the store cannot write: the error of the writer, or of the last open for writing.
    why: Mutex<String>,
    /// The server is stopping: no more reopen.
    stopping: AtomicBool,
    /// When the log last named the old copy of an upgrade (one line a day).
    old_copy_said: Mutex<Option<Instant>>,
}

/// Has the volume of `dir` too little room to open a store for writing: under the reserve of `opts`, or under 1 MiB?
fn no_room(dir: &Path, opts: &Options) -> Option<(u64, u64)> {
    magpiedb::internals::low_space(dir, opts.min_free_bytes)
}

fn read_only(opts: &Options) -> Options {
    Options { read_only: true, ..opts.clone() }
}

/// Opens the store read-only, after an open for writing that failed. First the repair alone
/// (`magpiedb::internals::repair`): the failed open can have stopped between the two commits of the commit of its
/// replay, and a store between its two commits does not open read-only. The repair writes little; when it cannot
/// write either, the read-only open says so.
pub(crate) fn open_read_only(dir: &Path, opts: &Options) -> Result<Store, magpiedb::Error> {
    let repaired = magpiedb::internals::repair(dir, opts);
    Store::open(dir, read_only(opts)).map_err(|e| match repaired {
        Ok(()) => e,
        Err(r) => magpiedb::Error::Io(std::io::Error::other(format!("{e} (and its repair failed: {r})"))),
    })
}

/// The message of a start that a store of an older format stops: what the store is, that nothing was changed, and
/// every way on, each as a command to copy.
pub fn needs_upgrade(dir: &Path, e: &magpiedb::Error) -> String {
    let (from, to) = match e {
        magpiedb::Error::NeedsUpgrade { from, to, .. } => (*from, *to),
        _ => (0, 0),
    };
    let cmd = |flags| magpiedb::upgrade::command(flags, dir);
    format!(
        "the server did not start: the store {} needs an upgrade. An older release of Magpie wrote it (format version {from}); this build works with format version {to}. Nothing was changed. Do one of:\n  \
         1. See what it takes:  {}\n     \
            Then upgrade:       {}\n     \
            (it keeps the old files as an old copy, so `{}` goes back). Then start the server again.\n  \
         2. Or let the server do it at its start: add --upgrade auto (no old copy is kept: no undo).\n  \
         3. Or start the release of Magpie that wrote the store: it still opens it.",
        dir.display(),
        cmd("--check"),
        cmd(""),
        cmd("--undo")
    )
}

/// How often the log names the old copy that an upgrade in place kept.
const OLD_COPY_LINE: Duration = Duration::from_secs(24 * 3600);

/// One log line a day while a store has the old copy of an upgrade in place (docs/DESIGN-UPGRADE.md B10): it holds
/// text that deletes and the retention removed from the store since, and it uses disk. `said`: when the line was
/// last written for this store. `finalize`: the command that removes the copy.
pub(crate) fn say_old_copy(store: &Store, what: &str, finalize: &str, said: &mut Option<Instant>) {
    if said.is_some_and(|at| at.elapsed() < OLD_COPY_LINE) {
        return;
    }
    *said = Some(Instant::now());
    if let Ok(Some((bytes, since))) = store.old_copy() {
        let days = since.map(|ms| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            format!(", kept for {} days", (now - ms).max(0) / 86_400_000)
        });
        eprintln!(
            "magpie-server: {what} still has the old copy of its upgrade ({} MB{}). It holds the store as it was before the upgrade, also text that was deleted or dropped since. When you are sure of the upgrade, remove it: `{finalize}` (stop the server first). A purge removes it too.",
            bytes.div_ceil(1 << 20),
            days.unwrap_or_default()
        );
    }
}

impl Local {
    /// Opens the store for writing. When that fails AND the volume has no room (`no_room`), the store is opened
    /// read-only, the log says why, and `look` tries again: a server on a full disk starts and answers queries.
    /// With room, a store that does not open is an error, as it always was (a damaged store, another writer, another
    /// format: none of them may hide behind a read-only start).
    pub fn open(dir: &Path, opts: Options) -> Result<Local, String> {
        let local = |store, said, wait| Local {
            dir: dir.to_path_buf(),
            opts: opts.clone(),
            keep: OnceLock::new(),
            slot: RwLock::new(Some(Arc::new(store))),
            state: Mutex::new(State { said, next: Instant::now() + wait, wait, refused: 0 }),
            why: Mutex::new(String::new()),
            stopping: AtomicBool::new(false),
            old_copy_said: Mutex::new(None),
        };
        let e = match Store::open(dir, opts.clone()) {
            Ok(store) => return Ok(local(store, Said::Writes, FIRST)),
            // A store of an older format (ANU-118): the start stops, and the message is the whole instruction.
            Err(e @ magpiedb::Error::NeedsUpgrade { .. }) => return Err(needs_upgrade(dir, &e)),
            Err(e) => e,
        };
        // Read-only only when the cause is room: the error says so, or the volume is under what an open needs.
        let low = no_room(dir, &opts);
        if !(e.disk_full() || low.is_some()) {
            return Err(format!("cannot open store {}: {e}", dir.display()));
        }
        let room = low.map_or(String::new(), |(free, need)| format!(" The volume has {free} bytes free, and the store keeps {need}."));
        // Read-only, so that queries answer. A store that stopped between its two commits does not open read-only
        // (only a writer repairs it, and the repair needs room): then the server starts with no store, and every
        // request is a 503 that says why, until there is room.
        let store = match open_read_only(dir, &opts) {
            Ok(store) => {
                eprintln!(
                    "magpie-server: the store cannot write: it does not open for writing ({e}).{room} \
                     The server starts read-only: queries answer, writes are refused (503). It opens the store for writing by itself when there is room; no accepted write is lost."
                );
                Some(Arc::new(store))
            }
            Err(ro) => {
                eprintln!(
                    "magpie-server: the store cannot write: it does not open for writing ({e}).{room} It does not open read-only either ({ro}). \
                     The server starts with no store: every request is refused (503). It opens the store by itself when there is room; no accepted write is lost."
                );
                None
            }
        };
        let l = Local {
            dir: dir.to_path_buf(),
            opts: opts.clone(),
            keep: OnceLock::new(),
            slot: RwLock::new(store),
            state: Mutex::new(State { said: Said::Cannot, next: Instant::now() + FIRST, wait: FIRST, refused: 0 }),
            why: Mutex::new(e.to_string()),
            stopping: AtomicBool::new(false),
            old_copy_said: Mutex::new(None),
        };
        Ok(l)
    }

    /// Starts the retention. A server opens its store with `Options::retention` None and calls this when nothing can
    /// stop its start any more: an open with a retention drops old spans at once, and a start that is refused after
    /// that has deleted data (D-RC-1). A store that is held read-only (a full disk) takes it when it opens for writing.
    pub fn start_retention(&self, keep: Duration) {
        let keep = *self.keep.get_or_init(|| keep);
        if let Some(s) = self.slot.read().unwrap().as_ref() {
            let _ = s.set_retention(Some(keep));
        }
    }

    /// The options of an open for writing after the first one.
    fn opts_now(&self) -> Options {
        Options { retention: self.keep.get().copied().or(self.opts.retention), ..self.opts.clone() }
    }

    /// The spans of the store, for the start message. None: no store is open.
    pub fn spans(&self) -> Option<u64> {
        self.slot.read().unwrap().as_ref().map(|s| s.span_count())
    }

    /// The store, for one request. A request that comes while the store is opened again waits here.
    pub(crate) fn get(&self) -> Result<Arc<Store>, Failure> {
        self.slot.read().unwrap().clone().ok_or_else(|| {
            (StatusCode::SERVICE_UNAVAILABLE, format!("the store is not open: {}. The server opens it again by itself when there is room; no accepted write is lost", self.why.lock().unwrap()))
        })
    }

    /// Why a write is refused before it is read, if the store is held read-only until it opens for writing again.
    pub(crate) fn no_writes(&self) -> Result<(), Failure> {
        let Ok(slot) = self.slot.try_read() else { return Ok(()) }; // a reopen runs: the write waits for it in `get`
        match slot.as_ref().map(|s| s.health()) {
            Some(Health::ReadOnly) | None => Err((
                StatusCode::SERVICE_UNAVAILABLE,
                format!("the store cannot write: {}. The server opens it for writing again by itself; no accepted write is lost", self.why.lock().unwrap()),
            )),
            _ => Ok(()),
        }
    }

    /// For `/healthz`: is the store taking writes? It never waits for a reopen: while one runs, the answer is
    /// "cannot write".
    pub(crate) fn health(&self) -> (StatusCode, &'static str) {
        let Ok(slot) = self.slot.try_read() else { return (StatusCode::SERVICE_UNAVAILABLE, CANNOT_WRITE) };
        match slot.as_ref().map(|s| s.health()) {
            Some(Health::Ok) => (StatusCode::OK, HEALTHY),
            Some(Health::LowSpace { .. }) => (StatusCode::SERVICE_UNAVAILABLE, NEARLY_FULL),
            Some(Health::Failed(_) | Health::ReadOnly) | None => (StatusCode::SERVICE_UNAVAILABLE, CANNOT_WRITE),
        }
    }

    /// One look at the store (the server's task, once a second; it can block for as long as an open takes). Writes
    /// the log line of a change of state, and opens a store that cannot write again when its wait is over.
    pub fn look(&self) {
        self.step(true)
    }

    /// `look`. `reopen` false: the log lines only (the last look, in `close`).
    fn step(&self, reopen: bool) {
        if self.stopping.load(Relaxed) {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if let Some(s) = self.slot.read().unwrap().as_ref() {
            say_old_copy(s, "the store", &magpiedb::upgrade::command("--finalize", &self.dir), &mut self.old_copy_said.lock().unwrap());
        }
        let (health, refused) = match self.slot.read().unwrap().as_ref() {
            Some(s) => (Some(s.health()), s.refused_writes()),
            None => (None, 0),
        };
        // The writes that the reserve refused since the last look (a new store counts from 0).
        let newly = refused.saturating_sub(state.refused.min(refused));
        state.refused = refused;
        match health {
            Some(Health::Ok) => {
                match state.said {
                    Said::Writes if newly > 0 => {
                        eprintln!("magpie-server: the disk was nearly full for a moment: {newly} writes were refused (503 DISK_FULL). There is room again: writes are taken again.")
                    }
                    Said::Writes => {}
                    Said::NearlyFull => eprintln!("magpie-server: there is room on the disk again: writes are taken again."),
                    Said::Cannot => eprintln!("magpie-server: the store is open for writing again: writes are taken again."),
                }
                (state.said, state.wait) = (Said::Writes, FIRST);
            }
            Some(Health::LowSpace { free, min }) => {
                if state.said != Said::NearlyFull {
                    eprintln!(
                        "magpie-server: the disk is nearly full: the volume of {} has {free} bytes free, and the store keeps {min} free (--min-free-mb). \
                         New spans and scores are refused (503). Queries, deletes, drops, the retention and the purge go on. Writes are taken again when there is room.",
                        self.dir.display()
                    );
                }
                (state.said, state.wait) = (Said::NearlyFull, FIRST);
            }
            Some(Health::Failed(_) | Health::ReadOnly) | None => {
                if let Some(Health::Failed(why)) = &health {
                    *self.why.lock().unwrap() = why.clone();
                }
                if state.said != Said::Cannot {
                    eprintln!(
                        "magpie-server: the store cannot write: {}. Writes are refused (503); queries answer from the last commit. \
                         The server opens the store again by itself; no accepted write is lost.",
                        self.why.lock().unwrap()
                    );
                    (state.said, state.next, state.wait) = (Said::Cannot, Instant::now(), FIRST);
                }
                // Not while the volume has less room than an open needs (`open_room`: the bytes of the write log,
                // which the open applies again, and the reserve). A failed store still answers queries from its
                // last commit: closing it for a try that has no room would end with a store that is not open.
                let room = || magpiedb::internals::open_room(&self.dir, self.opts.min_free_bytes).is_none_or(|(have, need)| have >= need);
                if reopen && Instant::now() >= state.next && room() {
                    let opened = self.reopen();
                    if opened {
                        // Said at once: the next look is a second away. (If the volume is under the reserve, that
                        // look says so.)
                        eprintln!("magpie-server: the store is open for writing again: writes are taken again.");
                        (state.said, state.wait) = (Said::Writes, FIRST);
                    } else {
                        state.wait = (state.wait * 2).min(LONGEST);
                    }
                    state.next = Instant::now() + state.wait;
                }
            }
        }
    }

    /// Opens the store for writing again. True: the store in use is a new writer.
    fn reopen(&self) -> bool {
        let writer = |why: &Mutex<String>| match Store::open(&self.dir, self.opts_now()) {
            Ok(store) => Some(Arc::new(store)),
            Err(e) => {
                let e = e.to_string();
                let mut why = why.lock().unwrap();
                if *why != e {
                    eprintln!("magpie-server: the store does not open for writing yet: {e}");
                }
                *why = e;
                None
            }
        };
        // A store that is held read-only has no writer lock: the open for writing runs next to it, with no lock of
        // the slot, so queries go on while the log is applied again. Then the new store takes its place; the
        // requests that hold the old handle end on it.
        if matches!(self.slot.read().unwrap().as_ref().map(|s| s.health()), Some(Health::ReadOnly)) {
            return match writer(&self.why) {
                Some(new) => {
                    *self.slot.write().unwrap() = Some(new);
                    true
                }
                None => false,
            };
        }
        let mut slot = self.slot.write().unwrap(); // from here on no request takes a handle
        match slot.take() {
            // A writer that failed. It holds the folder until it is closed, and it can be closed only when no
            // request holds it: wait for them, for a bounded time.
            Some(mut old) => {
                let until = Instant::now() + BUSY;
                let store = loop {
                    match Arc::try_unwrap(old) {
                        Ok(store) => break store,
                        Err(held) if Instant::now() >= until => {
                            *slot = Some(held);
                            return false;
                        }
                        Err(held) => {
                            old = held;
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                };
                // A failed store gives its error again here. The close waits for its merges and frees the folder.
                let _ = store.close();
                self.open_any(&mut slot, writer(&self.why))
            }
            None => self.open_any(&mut slot, writer(&self.why)),
        }
    }

    /// Puts the new writer in use; with none, the store read-only, so that queries go on.
    fn open_any(&self, slot: &mut Option<Arc<Store>>, writer: Option<Arc<Store>>) -> bool {
        let opened = writer.is_some();
        *slot = writer.or_else(|| match open_read_only(&self.dir, &self.opts) {
            Ok(store) => Some(Arc::new(store)),
            Err(e) => {
                eprintln!("magpie-server: the store does not open read-only either: {e}. Queries are refused until it opens.");
                None
            }
        });
        opened
    }

    /// At the end of the server: commits and closes the store. A store that a request still holds is committed; it
    /// stops when the request drops it.
    pub fn close(&self) -> Result<(), magpiedb::Error> {
        // One last look, with no reopen: a change of state in the second since the last look still gets its line
        // (writes that were refused and pass again, a writer that has just failed). A test of the binary that was
        // quicker than a look found a log with no line.
        self.step(false);
        self.stopping.store(true, Relaxed);
        let Some(store) = self.slot.write().unwrap().take() else { return Ok(()) };
        match Arc::try_unwrap(store) {
            Ok(store) => store.close(),
            Err(store) => store.commit().map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use magpiedb::{testing, DeleteTraces, Span};

    use super::*;

    /// A store folder of its own with one span of the user `ann`, and a `Local` on it with the reserve `min_free`.
    fn local(tag: &str, min_free: u64) -> (std::path::PathBuf, Local) {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let dir = std::env::temp_dir().join(format!("magpie-local-{tag}-{}-{nanos}", std::process::id()));
        let st = Store::open(&dir, Options { min_free_bytes: Some(0), ..Default::default() }).unwrap();
        let mut span = Span::new("t", "s", "model_generation", 4_000_000);
        span.user_id = Some("ann".into());
        st.write(vec![span]).unwrap();
        st.close().unwrap();
        let local = Local::open(&dir, Options { min_free_bytes: Some(min_free), ..Default::default() }).unwrap();
        (dir, local)
    }

    /// Fails the writer of the store in use (the search of a delete fails: `testing::fail_deletes`).
    fn fail(local: &Local) {
        let store = local.get().unwrap();
        testing::fail_deletes(&store, 1);
        assert!(store.delete_traces(&DeleteTraces::UserId("ann".into())).is_err());
        assert!(matches!(store.health(), Health::Failed(_)), "{:?}", store.health());
    }

    /// A store that cannot write is closed and opened again only when the volume has the room of an open
    /// (`internals::open_room`: two times its write log and the reserve). With no room it stays as it is: a failed
    /// store still answers queries from its last commit. Here "no room" is a reserve that no volume has; with no
    /// reserve the same look opens the store again.
    #[test]
    fn a_store_that_cannot_write_is_not_closed_for_an_open_that_has_no_room() {
        let (dir, no_room) = local("no-room", u64::MAX / 4);
        fail(&no_room);
        no_room.look();
        let store = no_room.get().unwrap();
        assert!(matches!(store.health(), Health::Failed(_)), "the failed store was closed for an open that has no room: {:?}", store.health());
        assert_eq!(store.span_count(), 1, "it still answers queries");
        assert_eq!(no_room.health(), (StatusCode::SERVICE_UNAVAILABLE, CANNOT_WRITE));
        drop(store);
        let _ = no_room.close();
        std::fs::remove_dir_all(&dir).unwrap();

        let (dir, room) = local("room", 0);
        fail(&room);
        room.look();
        assert_eq!(room.get().unwrap().health(), Health::Ok, "with room the look opens the store again");
        assert_eq!(room.health(), (StatusCode::OK, HEALTHY));
        room.close().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The log lines are written by a look, and `close` looks one last time, with no reopen: after it the state
    /// that the log knows is the state of the store. (A server that stops within the second after a change of
    /// state said nothing about it before.)
    #[test]
    fn the_close_looks_one_last_time_and_opens_nothing() {
        // Writes were refused for a moment, and the stop comes before the next look.
        let (dir, nearly) = local("last-look", 1 << 20);
        let store = nearly.get().unwrap();
        testing::free_bytes(&store, Some(1_000));
        assert!(store.write(vec![Span::new("t2", "s", "model_generation", 4_000_001)]).is_err());
        testing::free_bytes(&store, None); // room again
        drop(store);
        assert_eq!(nearly.state.lock().unwrap().refused, 0, "no look has counted the refused write yet");
        nearly.close().unwrap();
        assert_eq!(nearly.state.lock().unwrap().refused, 1, "the close must count the refused write, and say so");
        std::fs::remove_dir_all(&dir).unwrap();

        // A writer that failed, and the stop comes before the next look: the close says so.
        let (dir, failed) = local("last-look-failed", 0);
        fail(&failed);
        assert!(failed.state.lock().unwrap().said == Said::Writes);
        let _ = failed.close();
        assert!(failed.state.lock().unwrap().said == Said::Cannot, "the close must say that the writer failed");
        std::fs::remove_dir_all(&dir).unwrap();

        // The last look opens nothing: a store that failed stays as it is.
        let (dir, failed) = local("last-look-no-open", 0);
        fail(&failed);
        failed.step(false);
        assert!(failed.state.lock().unwrap().said == Said::Cannot);
        assert!(matches!(failed.get().unwrap().health(), Health::Failed(_)), "the last look must not open the store again");
        let _ = failed.close();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A reopen that fails while the server runs (`open_any`): the store is then open READ-ONLY, so queries go on,
    /// writes say why, and the next try that works puts a writer in its place, with the write log applied. Here
    /// the open for writing fails because the folders of the store take no new file (their permissions), and it
    /// works when they do again.
    #[cfg(unix)]
    #[test]
    fn a_reopen_that_fails_leaves_the_store_read_only_and_the_next_one_writes() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, local) = local("fallback", 0);
        let folders = |mode: u32| {
            let live = magpiedb::testing::live(&dir); // the folders that the store writes into
            for d in [live.clone(), live.join("wal"), live.join("traces")] {
                std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        };
        fail(&local);
        folders(0o555);
        if std::fs::write(magpiedb::testing::live(&dir).join("probe"), b"x").is_ok() {
            // A user that no permission stops (root): this test cannot make the open fail.
            folders(0o755);
            let _ = local.close();
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
        local.look();
        let store = local.get().expect("the store must be open read-only");
        assert_eq!((store.health(), store.span_count()), (Health::ReadOnly, 1), "after a reopen that failed");
        assert_eq!(local.health(), (StatusCode::SERVICE_UNAVAILABLE, CANNOT_WRITE));
        let refused = local.no_writes().expect_err("a write on a store that is held read-only");
        assert!(refused.0 == StatusCode::SERVICE_UNAVAILABLE && refused.1.contains("the store cannot write"), "{refused:?}");
        drop(store);
        folders(0o755);
        local.state.lock().unwrap().next = Instant::now(); // the wait before the next try is over
        local.look();
        let store = local.get().unwrap();
        // The open applied the log: the delete that the failed writer had accepted in its log is done.
        assert_eq!((store.health(), store.span_count()), (Health::Ok, 0), "the next try, with folders that take files");
        drop(store);
        local.close().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
