//! The full local copy of a reader (`Reader::keep_copy`, `magpie-server --copy-dir`, ANU-145; docs/S3.md, "A read-only
//! server with a full local copy").
//!
//! A thread of its own makes a folder equal to the newest manifest (`sync`), and again for each newer one. While the
//! folder is behind its first whole state, the bucket answers as without a copy. From then on every question runs on the
//! folder: a read-only store, which takes each new state whole.
//!
//! Who does what:
//!
//! - The refresh of the reader (`Reader::refresh`, the timer of the owner) stays the only one that looks at the bucket
//!   for a newer manifest. It tells this thread (`Copy::saw`).
//! - This thread downloads, opens the store of the folder, and switches the questions to it (`Copy::lap`), under the
//!   lock of the refresh, and never to a state that is older than the one shown.
//! - The questions go back to the bucket when the copy cannot follow for `Copy::patience`, or when a question met an
//!   error in the files of the folder (`Copy::leave`). The thread goes on, and the copy answers again when it is whole.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use magpiedb::{Options, Store};

use crate::sync::{self, LocalWrites, Progress, SyncError, SyncOptions};
use crate::{show, Bucket, Manifest, Moment, Reader, Res};

/// Held by the one process that keeps a copy in this folder, while it runs.
pub(crate) const LOCK: &str = ".magpie-copy.lock";

#[derive(Clone, Debug)]
pub struct CopyOptions {
    /// The bytes that stay free on the volume of the copy (`SyncOptions::min_free_bytes`).
    pub min_free_bytes: Option<u64>,
    /// Files fetched at once. Fewer than the start of a writer fetches: questions read the bucket at the same time.
    pub parallel: usize,
}

impl Default for CopyOptions {
    fn default() -> Self {
        CopyOptions { min_free_bytes: None, parallel: 4 }
    }
}

/// The longest wait after a try that failed (the first is 1 s, then twice as long each time).
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The whole copy is read against its checksums at most this often, after a question met an error in it.
const CHECK_EVERY: Duration = Duration::from_secs(3600);

pub(crate) struct Copy {
    dir: PathBuf,
    opts: CopyOptions,
    progress: Arc<Progress>,
    /// The store of the folder, while it answers the questions. None: the bucket does.
    answers: RwLock<Option<Arc<Store>>>,
    work: Mutex<Work>,
    news: Condvar,
    /// The last time when the state of the folder was the newest one of the bucket, as far as the looks of the reader say.
    fresh: Moment,
    syncs: AtomicU64,
    errors: AtomicU64,
    fetched_files: AtomicU64,
    fetched_bytes: AtomicU64,
    /// Why the last try failed, until one works.
    error: Mutex<Option<String>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    _lock: std::fs::File,
}

struct Work {
    /// The newest manifest that the reader knows.
    newest: Arc<Manifest>,
    /// The manifest that the folder holds whole. None: not known yet.
    held: Option<Arc<Manifest>>,
    /// The states of the bucket after `held`, each with the number of its manifest and when a look first saw it. The time
    /// of the first one is since when the folder is behind (`Work::behind`). Empty: the folder has the files of `newest`.
    later: VecDeque<(u64, Instant)>,
    /// Since when the store of the bucket is held at the manifest it shows, so that a copy that is nearly whole can
    /// take over (`Copy::instead`).
    held_back: Option<Instant>,
    /// The last try failed: no try before this time, and how long the next wait is.
    wait: Option<(Instant, Duration)>,
    /// A question met an error in the files: the next try reads every byte, not before this time.
    check: Option<Instant>,
    checked: Option<Instant>,
    stop: bool,
}

impl Work {
    /// A look at the bucket found this manifest.
    fn learn(&mut self, m: &Arc<Manifest>) {
        if m.n <= self.newest.n {
            return;
        }
        if !same(m, &self.newest) {
            let (now, patience) = (Instant::now(), Copy::patience(m));
            // Of the states that are older than the patience the last one is enough: too old is too old.
            while self.later.get(1).is_some_and(|(_, t)| now - *t >= patience) {
                self.later.pop_front();
            }
            // Two states close together are one, with the time of the first: the list stays under 100 entries.
            match self.later.back_mut() {
                Some((n, t)) if now - *t < patience / 64 => *n = m.n,
                _ => self.later.push_back((m.n, now)),
            }
        }
        self.newest = m.clone();
    }

    /// The folder holds this manifest whole now.
    fn hold(&mut self, m: Arc<Manifest>) {
        self.later.retain(|(n, _)| *n > m.n);
        if same(&m, &self.newest) {
            self.later.clear();
        } else if self.later.is_empty() {
            self.later.push_back((self.newest.n, Instant::now()));
        }
        self.held = Some(m);
    }

    /// For how long the state of the folder is not the newest one of the bucket any more. NOT for how long the folder
    /// was never equal to the newest one: a copy that follows a writer that uploads all the time is always one step
    /// behind, and its state is young.
    fn behind(&self) -> Option<Duration> {
        self.later.front().filter(|_| self.held.is_some()).map(|(_, t)| t.elapsed())
    }
}

/// The same store content: the manifests of an idle writer, which only keep its lease.
fn same(a: &Manifest, b: &Manifest) -> bool {
    a.spans_meta == b.spans_meta && a.traces_meta == b.traces_meta && a.files == b.files
}

/// A bug that stops the thread shows in the status, and the questions go back to the bucket when the copy gets too old.
struct Ended(Arc<Copy>);

impl Drop for Ended {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.errors.fetch_add(1, Relaxed);
            *self.0.error.lock().unwrap_or_else(|e| e.into_inner()) = Some("the thread of the copy stopped with a panic (the log has it): the copy follows again after a restart".into());
        }
    }
}

impl Copy {
    /// Takes the folder and starts the thread. An error: another process keeps a copy there, or the folder holds
    /// something that is no copy of this bucket.
    pub fn start(dir: &Path, opts: CopyOptions, bucket: &Arc<Bucket>, newest: Arc<Manifest>) -> Res<Arc<Copy>> {
        sync::may_hold_a_copy(dir, &bucket.url, &newest)?; // before the first byte in a folder of somebody else
        std::fs::create_dir_all(dir)?;
        let lock = std::fs::File::create(dir.join(LOCK))?;
        lock.try_lock().map_err(|_| format!("{}: another read-only server keeps its copy in this folder. Give each server its own --copy-dir", dir.display()))?;
        Ok(Arc::new(Copy {
            dir: dir.into(),
            opts,
            progress: Arc::default(),
            answers: RwLock::new(None),
            work: Mutex::new(Work { newest, held: None, later: VecDeque::new(), held_back: None, wait: None, check: None, checked: None, stop: false }),
            news: Condvar::new(),
            fresh: Moment::default(),
            syncs: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            fetched_files: AtomicU64::new(0),
            fetched_bytes: AtomicU64::new(0),
            error: Mutex::new(None),
            thread: Mutex::new(None),
            _lock: lock,
        }))
    }

    pub fn run(self: &Arc<Self>, bucket: &Arc<Bucket>, reader: Weak<Reader>) -> Res<()> {
        let (copy, bucket) = (self.clone(), bucket.clone());
        let thread = std::thread::Builder::new().name("magpie-s3-copy".into()).spawn(move || {
            let _ended = Ended(copy.clone());
            // The store of the folder: opened once it is whole, also before it answers.
            let mut store = None;
            while let Some((m, check)) = copy.next() {
                match copy.lap(&bucket, &reader, &mut store, &m, check) {
                    Ok(()) => {}
                    Err(e) if matches!(e.downcast_ref(), Some(SyncError::Stopped)) => return,
                    Err(e) => copy.failed(e.to_string()),
                }
            }
        })?;
        *self.thread.lock().unwrap() = Some(thread);
        Ok(())
    }

    /// Waits for work: a manifest with other files than the folder has, a check that is due, or a try that failed and
    /// whose wait is over. None: stop.
    fn next(&self) -> Option<(Arc<Manifest>, bool)> {
        let mut w = self.work.lock().unwrap();
        loop {
            if w.stop {
                return None;
            }
            let todo = w.check.is_some() || w.held.as_ref().is_none_or(|h| !same(h, &w.newest));
            let not_before = [w.wait.map(|t| t.0), w.check].into_iter().flatten().max();
            let left = not_before.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
            if todo && left.is_zero() {
                return Some((w.newest.clone(), w.check.is_some()));
            }
            w = if todo { self.news.wait_timeout(w, left).unwrap().0 } else { self.news.wait(w).unwrap() };
        }
    }

    /// One way from the state of the folder to manifest `m`, and the questions with it.
    fn lap(&self, bucket: &Arc<Bucket>, reader: &Weak<Reader>, store: &mut Option<Arc<Store>>, m: &Manifest, check: bool) -> Res<()> {
        if check {
            *store = None; // its maps can hold what the check finds wrong
        }
        // A folder that holds nothing but a copy may follow the bucket wherever it goes, also to a store that was put
        // there in place of the first one. A folder of a writer that stopped only when the bucket has all of its writes.
        sync::leave_other_format(&self.dir, &bucket.url)?;
        let local_writes = if sync::only_a_copy(&self.dir, &bucket.url) { LocalWrites::Drop } else { LocalWrites::Refuse };
        let opts = SyncOptions { local_writes, min_free_bytes: self.opts.min_free_bytes, check_bytes: check, parallel: self.opts.parallel, progress: Some(self.progress.clone()) };
        let (done, newer) = sync::sync_to(bucket, &self.dir, m, &opts)?;
        let now = Arc::new(newer.unwrap_or_else(|| m.clone()));
        self.syncs.fetch_add(1, Relaxed);
        self.fetched_files.fetch_add(done.fetched_files, Relaxed);
        self.fetched_bytes.fetch_add(done.fetched_bytes, Relaxed);
        let cannot = |e: magpiedb::Error| format!("the copy in {} does not open: {e}", self.dir.display());
        let st = match store.take() {
            Some(st) => st.refresh().map(|()| st).map_err(cannot)?,
            None => Arc::new(Store::open(&self.dir, Options { read_only: true, ..Default::default() }).map_err(cannot)?),
        };
        *store = Some(st.clone());
        let Some(r) = reader.upgrade() else { return Err(SyncError::Stopped.into()) };
        // No refresh between the look at what is shown and the switch: an answer never goes back in time.
        let _one = r.refreshing.lock().unwrap();
        let mut w = self.work.lock().unwrap();
        w.learn(&now); // the sync met a deleted file, and looked by itself
        (w.wait, w.check) = (None, None);
        if check {
            w.checked = Some(Instant::now());
        }
        w.hold(now.clone());
        let behind = w.behind();
        self.fresh.set_ago(behind.unwrap_or_default());
        *self.error.lock().unwrap() = None;
        // (The same files as the newest one: what is shown is not newer, whatever its number.)
        if behind.is_none() || now.n >= r.shown() {
            w.held_back = None;
            if self.answers.write().unwrap().replace(st).is_none() {
                eprintln!("magpie-server: the copy in {} is whole (manifest {}, {} bytes): questions run on the local disk now", self.dir.display(), now.n, now.bytes());
            }
            r.shown_is(if behind.is_none() { &w.newest } else { &now });
        }
        Ok(())
    }

    fn failed(&self, why: String) {
        self.errors.fetch_add(1, Relaxed);
        let mut w = self.work.lock().unwrap();
        let wait = w.wait.map_or(Duration::from_secs(1), |(_, last)| (last * 2).min(LONGEST_WAIT));
        w.wait = Some((Instant::now() + wait, wait));
        let answers = if self.answers.read().unwrap().is_some() { "questions go on with the state that the copy has" } else { "questions go to the bucket" };
        let mut error = self.error.lock().unwrap();
        if error.as_ref() != Some(&why) {
            eprintln!("magpie-server: the local copy could not follow the bucket ({answers}; tried again, at the latest every {}): {why}", show(LONGEST_WAIT));
        }
        *error = Some(why);
    }

    /// How long the copy may answer from an older state than the newest one, and how long the store of the bucket is
    /// held back for a copy that is nearly whole: a quarter of the grace time of the writer, at most 5 minutes.
    fn patience(m: &Manifest) -> Duration {
        match m.gc_grace_ms / 4 {
            0 => Duration::from_secs(300),
            ms => Duration::from_millis(ms.min(300_000)),
        }
    }

    /// A look at the bucket found `newest` as its newest manifest. True: the store of the bucket need not move to it,
    /// because the copy answers, or is about to.
    pub fn saw(&self, newest: &Arc<Manifest>) -> bool {
        let answers = self.answers.read().unwrap().is_some();
        let mut w = self.work.lock().unwrap();
        w.learn(newest);
        if let Some(h) = w.held.clone() {
            w.hold(h); // (a manifest with the files that the folder has: not behind)
        }
        let (patience, behind) = (Copy::patience(&w.newest), w.behind());
        if w.held.is_some() && behind.is_none() {
            self.fresh.set_ago(Duration::ZERO);
        }
        self.news.notify_all();
        if answers {
            return behind.is_none_or(|t| t < patience);
        }
        // The first whole state is there, and the copy fetches what came since: with a writer that uploads all the
        // time, the bucket would be ahead of it at each end. Not while it waits after an error.
        // And not for a copy that was stopped: it does not come back.
        if w.held.is_none() || w.wait.is_some() || w.check.is_some() || w.stop {
            w.held_back = None;
            return false;
        }
        if w.held_back.get_or_insert_with(Instant::now).elapsed() < patience {
            return true;
        }
        w.held_back = None;
        false
    }

    /// The store of the folder, if it answers.
    pub fn store(&self) -> Option<Arc<Store>> {
        self.answers.read().unwrap().clone()
    }

    /// The questions go to the bucket from now on: its store shows the newest manifest (the caller holds the lock of the
    /// refresh). `damage`: a question met this error in the files of the folder.
    pub fn leave(&self, damage: Option<String>) {
        if self.answers.write().unwrap().take().is_none() {
            return;
        }
        let mut w = self.work.lock().unwrap();
        let why = match damage {
            Some(e) => {
                let now = Instant::now();
                w.check = Some(w.checked.map_or(now, |t| now.max(t + CHECK_EVERY)));
                let why = format!("a question met an error in the files of the copy; every file is read and checked now: {e}");
                self.errors.fetch_add(1, Relaxed);
                *self.error.lock().unwrap() = Some(why.clone());
                why
            }
            None => format!("its state is older than {}", show(Copy::patience(&w.newest))),
        };
        eprintln!("magpie-server: the local copy does not answer now, questions go to the bucket: {why}");
        self.news.notify_all();
    }

    /// Ends the thread and waits for it. What a download had fetched stays for the next start.
    pub fn stop(&self) {
        self.tell_to_stop();
        if let Some(t) = self.thread.lock().unwrap().take() {
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
        *self.answers.write().unwrap() = None;
    }

    pub fn tell_to_stop(&self) {
        self.work.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.progress.stop();
        self.news.notify_all();
    }

    pub fn status(&self) -> CopyStatus {
        let answers = self.answers.read().unwrap().is_some();
        let w = self.work.lock().unwrap();
        // While nothing is fetched: the state that the folder holds.
        let (target, target_bytes, bytes) = match &w.held {
            Some(h) if w.behind().is_none() && w.check.is_none() => {
                let all = h.files.values().map(|f| f.size).sum();
                (h.n, all, all)
            }
            // A newer state is known, and its download has not begun: the last one that began is that of the held state.
            Some(h) if w.check.is_none() && self.progress.manifest.load(Relaxed) == h.n => {
                let size = |held: bool| w.newest.files.iter().filter(|(name, f)| !held || h.files.get(*name) == Some(*f)).map(|(_, f)| f.size).sum();
                (w.newest.n, size(false), size(true))
            }
            _ => (self.progress.manifest.load(Relaxed), self.progress.target_bytes.load(Relaxed), self.progress.bytes.load(Relaxed)),
        };
        CopyStatus {
            answers,
            manifest: w.held.as_ref().map(|h| h.n),
            age_ms: self.fresh.age_ms(),
            target_manifest: target,
            target_bytes,
            bytes: bytes.min(target_bytes),
            syncs: self.syncs.load(Relaxed),
            errors: self.errors.load(Relaxed),
            fetched_files: self.fetched_files.load(Relaxed),
            fetched_bytes: self.fetched_bytes.load(Relaxed),
            last_error: self.error.lock().unwrap().clone(),
        }
    }
}

/// What the local copy of a reader is at (`Reader::copy`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyStatus {
    /// The questions run on the copy. False: on the bucket.
    pub answers: bool,
    /// The manifest that the folder holds whole. None: no one yet since the start.
    pub manifest: Option<u64>,
    /// How old the state of the folder is: how long ago it was the newest one of the bucket (ms). None: no state yet.
    pub age_ms: Option<i64>,
    /// The manifest that the copy goes to (or holds), the bytes of its files, and how many of them are in the folder.
    pub target_manifest: u64,
    pub target_bytes: u64,
    pub bytes: u64,
    /// The downloads that ended, the tries that failed, and what was fetched, since the start.
    pub syncs: u64,
    pub errors: u64,
    pub fetched_files: u64,
    pub fetched_bytes: u64,
    pub last_error: Option<String>,
}

impl CopyStatus {
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "answers": self.answers, "manifest": self.manifest, "ageMs": self.age_ms, "targetManifest": self.target_manifest,
            "targetBytes": self.target_bytes, "bytes": self.bytes, "syncs": self.syncs, "errors": self.errors,
            "fetchedFiles": self.fetched_files, "fetchedBytes": self.fetched_bytes, "lastError": self.last_error,
        })
    }
}
