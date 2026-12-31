//! Many tenants (customers) in one server: one store per tenant, in `<root>/<tenant id>` (ANU-34). A request names
//! its tenant in the `x-magpie-tenant` header. The store opens when a request needs it and closes when it has been
//! idle, or when the limit of open stores is reached and it is the one used longest ago.
//!
//! Why a limit: an open store holds 8 threads (`threads::store_threads`; 14 to 21 before ANU-51) and about 7 to 12 MB of memory (bench/tenants), and macOS allows
//! 6,144 threads per process. Tenants are apart by construction: each has its own folder, files and writer.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use magpiedb::upgrade::UpgradeProgress;
use magpiedb::{Health, Options, Store};

use crate::tenant_settings::Settings;
use crate::threads::{self, Limit};
use crate::Failure;

/// The request header that names the tenant. Set it in a proxy that authenticates the caller; the server trusts it.
pub const TENANT_HEADER: &str = "x-magpie-tenant";

/// The longest tenant id.
const MAX_ID: usize = 64;

pub struct Tenants {
    root: PathBuf,
    opts: Options,
    /// The threads that one open store holds with `opts` (`magpiedb::internals::store_threads`).
    per_store: u64,
    max_open: usize,
    /// Open stores and when a request last asked for each.
    // ponytail: one lock, held while a store opens or closes (ms, or longer when a close waits for a merge);
    // per-tenant slots if that shows in request times.
    open: Mutex<HashMap<String, (Arc<Store>, Instant)>>,
    /// Stores that are open read-only because they did not open for writing (a full disk; `local.rs` has the rule
    /// for one store): not before this time is the open for writing tried again.
    held: Mutex<HashMap<String, Instant>>,
    /// The settings per tenant (`--tenant-settings`): a tenant's own retention over `opts.retention`.
    settings: Option<Arc<Settings>>,
    /// The retention that each open store has now (`Store::set_retention` changes it with no close).
    kept: Mutex<HashMap<String, Option<Duration>>>,
    /// What the log said last about the health of the stores (`look`).
    said: Mutex<&'static str>,
    /// The limit of threads with the least room (`threads::tightest`; a test gives its own).
    threads: Box<dyn Fn() -> Option<Limit> + Send + Sync>,
    /// `--upgrade auto`: a tenant store of an older format is upgraded in place by the server. Without it such a
    /// tenant answers `NEEDS_UPGRADE`. (`opts.upgrade` is always `Never`: an open never upgrades under the lock of
    /// all tenants.)
    auto_upgrade: bool,
    /// When the log last named the old copy of an upgrade of each tenant (one line a day).
    old_copy_said: Mutex<HashMap<String, Option<Instant>>>,
    /// The upgrades of tenant stores (ANU-118, B14): one at a time in the whole server.
    upgrades: Arc<Mutex<Upgrades>>,
}

/// The tenant stores of an older format that the server saw.
#[derive(Default)]
struct Upgrades {
    /// The tenant whose store is upgraded now.
    now: Option<String>,
    /// The thread that upgrades, and the way to stop its upgrade (the stop of the server).
    thread: Option<std::thread::JoinHandle<()>>,
    progress: Arc<UpgradeProgress>,
    /// The server stops: no upgrade starts.
    stopping: bool,
    /// The tenants that wait for their turn.
    line: std::collections::VecDeque<String>,
    /// The tenants whose upgrade failed: not tried again by this server.
    failed: std::collections::HashSet<String>,
    /// The tenants that the log named (one line per tenant).
    said: std::collections::HashSet<String>,
}

/// The answer for a tenant whose store an older release wrote, with no `--upgrade auto`. Fixed: no path, no number.
pub const NEEDS_UPGRADE: &str = "UPGRADE: the store of this tenant needs an upgrade: run magpie-server upgrade";
/// With `--upgrade auto`, while the upgrade runs or waits for its turn.
pub const UPGRADING: &str = "UPGRADE: the store of this tenant is being upgraded: send the request again later";
/// With `--upgrade auto`, after the upgrade failed.
pub const UPGRADE_FAILED: &str = "UPGRADE: the upgrade of the store of this tenant failed: see the log of the server";

/// The tenants folder takes one more open store than there is room for: the store that is upgraded has a place.
const UPGRADE_HAS_A_PLACE: &str = "UPGRADE: the store of another tenant is being upgraded and takes the place of an open store, and every other open store is in use: send the request again later";

/// The longest wait of a read for the other requests that hold a store which cannot write (`get`). A write never
/// waits.
const LET_GO: Duration = Duration::from_secs(1);

/// The answer when the system has no thread for one more open store (D343). No id and no number in it.
pub const NO_THREADS: &str = "THREADS: the store of this tenant cannot be opened now: the server is at the limit of threads of its system, and every open store is in use. Send the request again. To end it: fewer stores open at once (--max-open-tenants) or a higher limit of threads (the pids limit of the container)";

/// The wait before a store that did not open for writing is tried again.
const TRY_AGAIN: Duration = Duration::from_secs(5);

/// A tenant id names a folder (and later an S3 prefix): 1 to 64 of `a-z 0-9 _ -`. Lower case only: on a file system
/// that ignores case (macOS by default), `Acme` and `acme` would be one folder, so two tenants would share a store.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = (1..=MAX_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!("tenant id {id:?}: 1 to {MAX_ID} characters of a-z, 0-9, _ and -"))
    }
}

/// `check_id` for the tenant of a request: a 400 that never names the id, which can be a header of a client (`--auth
/// trusted-header`; D267).
pub(crate) fn check_header(id: &str) -> Result<(), Failure> {
    check_id(id).map_err(|_| (StatusCode::BAD_REQUEST, format!("{TENANT_HEADER} is not a tenant id: 1 to {MAX_ID} characters of a-z, 0-9, _ and -")))
}

fn unavailable(m: String) -> Failure {
    (StatusCode::SERVICE_UNAVAILABLE, m)
}

impl Tenants {
    /// `root`: one folder per tenant goes here. `opts`: for every tenant's store, with the merge threads of a
    /// tenant store unless they are set (`threads::tenant_options`). `max_open`: stores open at once.
    pub fn new(root: impl Into<PathBuf>, opts: Options, max_open: usize) -> std::io::Result<Tenants> {
        let root = root.into();
        // A folder that a backup of tenants did not finish: tenants may be missing in it (backup.rs).
        crate::backup::refuse_unfinished(&root)?;
        std::fs::create_dir_all(&root)?;
        let opts = threads::tenant_options(opts);
        let per_store = magpiedb::internals::store_threads(&opts) as u64;
        let auto_upgrade = opts.upgrade == magpiedb::Upgrade::Auto;
        let opts = Options { upgrade: magpiedb::Upgrade::Never, ..opts };
        Ok(Tenants { root, opts, per_store, max_open: max_open.max(1), open: Mutex::new(HashMap::new()), held: Mutex::new(HashMap::new()), auto_upgrade, old_copy_said: Mutex::new(HashMap::new()), upgrades: Arc::default(), settings: None, kept: Mutex::new(HashMap::new()), said: Mutex::new(crate::local::HEALTHY), threads: Box::new(threads::tightest) })
    }

    /// With the settings per tenant (`--tenant-settings`, `tenant_settings.rs`).
    pub fn with_settings(mut self, settings: Arc<Settings>) -> Tenants {
        self.settings = Some(settings);
        self
    }

    /// How long this tenant keeps its spans now: its own value of the settings file, else the server's
    /// `--retention`. None: everything.
    fn keep(&self, id: &str) -> Option<Duration> {
        match &self.settings {
            Some(s) => s.retention(id, self.opts.retention),
            None => self.opts.retention,
        }
    }

    /// Gives an open store the retention of its tenant when the settings changed since it got one. With no close:
    /// a store that requests hold all the time gets the new value too (a store that kept the old one would go on
    /// dropping what the operator now wants to keep).
    fn align(&self, id: &str, s: &Store) {
        if self.settings.is_none() {
            return;
        }
        let now = self.keep(id);
        let mut kept = self.kept.lock().unwrap();
        // A store that is open read-only (a full disk) refuses: it drops nothing, and its next open takes the value.
        if kept.get(id) != Some(&now) && s.set_retention(now).is_ok() {
            kept.insert(id.to_string(), now);
        }
    }

    /// After a reload of the settings file: every open store gets the retention of its tenant now. (A store that
    /// opens later takes it at its open; the stores of tenants with no requests: `visit`.)
    pub fn apply_settings(&self) {
        for (id, (s, _)) in self.open.lock().unwrap().iter() {
            self.align(id, s);
        }
    }

    /// The tenant's store, opened if needed. `create`: make the store if the tenant has none (writes). Without it, a
    /// tenant with no store is a 404, and no folder is made (reads).
    pub(crate) fn get(&self, id: &str, create: bool) -> Result<Arc<Store>, Failure> {
        check_header(id)?;
        let mut open = self.open.lock().unwrap();
        // A store whose writer failed holds writes that were answered OK and that no query shows (they are in its
        // write log): it must be opened again, and that needs every request to let go of it. Under steady load
        // there is always one that holds it, so a READ waits for them and takes no handle; the reads that come
        // after it wait too, and the requests that hold the store end. (ANU-88: before, a tenant with two requests
        // at any time kept its failed store until the load stopped.) A request that takes longer than the wait
        // keeps the failed store in use as before: it answers queries from its last commit.
        // Never a write (`create`): it holds one of the write places of ALL tenants while it is here
        // (`Admission`: 16), so the writes of one failed tenant would hold up every other tenant (the review of
        // 6eeb626: 1.91 s for the write of another tenant). A write goes on at once: it opens the store again when
        // no request holds it, else the failed store refuses it (503), as before.
        let held_failed = |open: &HashMap<String, (Arc<Store>, Instant)>| open.get(id).is_some_and(|(s, _)| Arc::strong_count(s) > 1 && matches!(s.health(), Health::Failed(_)));
        if !create && held_failed(&open) {
            drop(open);
            // Asked once, and not under the lock of all tenants (it reads the volume and the folder). With no
            // room for the open the store would not be opened again anyway (below): no wait.
            let room = magpiedb::internals::open_room(&self.root.join(id), self.opts.min_free_bytes).is_none_or(|(have, need)| have >= need);
            let until = Instant::now() + LET_GO;
            open = self.open.lock().unwrap();
            while room && held_failed(&open) && Instant::now() < until {
                drop(open);
                std::thread::sleep(Duration::from_millis(2));
                open = self.open.lock().unwrap();
            }
        }
        // The store was open and could not write: it is opened again here (then also read-only, for any reason).
        let mut reopening = false;
        if let Some((s, used)) = open.get_mut(id) {
            *used = Instant::now();
            // A store that cannot write (D-FULL-e) is opened again, as a restart does: a writer that failed, when no
            // request holds it; a store that is held read-only, when its wait is over.
            // Only with room for the open (`open_room`): a failed store still answers queries, and a try with no room
            // would end with a store that is not open.
            let room = || magpiedb::internals::open_room(&self.root.join(id), self.opts.min_free_bytes).is_none_or(|(have, need)| have >= need);
            let again = match s.health() {
                Health::Failed(_) => Arc::strong_count(s) == 1 && room(),
                Health::ReadOnly => self.held.lock().unwrap().get(id).is_some_and(|at| Instant::now() >= *at) && room(),
                Health::Ok | Health::LowSpace { .. } => false,
            };
            if !again {
                self.align(id, s);
                return Ok(s.clone());
            }
            let (s, _) = open.remove(id).expect("found above");
            close(id, s);
            reopening = true;
        } else if let Some(at) = self.held.lock().unwrap().get(id).copied() {
            // The store opened in no way at the last try (no room): not again before its wait is over, and only
            // with room for the open. A try at every request would only write files that the next try removes.
            let room = magpiedb::internals::open_room(&self.root.join(id), self.opts.min_free_bytes).is_none_or(|(have, need)| have >= need);
            if Instant::now() < at || !room {
                return Err(unavailable("the store of this tenant cannot be opened now: its volume has no room. The server tries again by itself; no accepted write is lost".to_string()));
            }
            reopening = true;
        }
        let dir = self.root.join(id);
        let new = !dir.exists();
        if !create && new {
            return Err((StatusCode::NOT_FOUND, "this tenant has no data".to_string()));
        }
        // The threads of one more store, with the search pool of the process if it does not run yet and the reserve
        // (`threads.rs`): asked before the open, so that the open of this store, and the commits of the stores that
        // are open, get their threads. With no room, the store used longest ago closes first, as at the limit of
        // open stores.
        let no_threads = (self.threads)().is_some_and(|l| !l.room_for(self.per_store));
        // An upgrade that runs is one open store (its build is a writer), but it never takes the last place: with
        // `--max-open-tenants 1` every other tenant would be refused until it ends.
        let upgrading = usize::from(self.upgrades.lock().unwrap().now.is_some());
        let places = self.max_open.saturating_sub(upgrading).max(1);
        if open.len() >= places || no_threads {
            // Under the lock no request can take a new handle: a count of 1 means no request holds the store.
            let lru = open.iter().filter(|(_, (s, _))| Arc::strong_count(s) == 1).min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone());
            let Some(k) = lru else {
                return Err(unavailable(match open.len() {
                    n if n >= self.max_open => format!("{} tenant stores are open and all in use; try again", self.max_open),
                    n if n >= places => UPGRADE_HAS_A_PLACE.to_string(),
                    _ => NO_THREADS.to_string(),
                }));
            };
            let (s, _) = open.remove(&k).expect("found above");
            close(&k, s);
        }
        {
            // The upgrade of this store runs or waits (`--upgrade auto`): it holds the writer lock of the store.
            let up = self.upgrades.lock().unwrap();
            if up.now.as_deref() == Some(id) || up.line.iter().any(|t| t == id) {
                return Err(unavailable(UPGRADING.to_string()));
            }
        }
        // Each tenant's store gets its own `Options` here: its own retention (`keep`); the rest is the same for all.
        let keep = self.keep(id);
        let s = match Store::open(&dir, Options { retention: keep, on_retention_drop: Some(crate::say::log_drops(Some(id))), on_pack_error: Some(crate::say::log_pack_errors(Some(id))), ..self.opts.clone() }) {
            Ok(s) => {
                // One line for a store that could not write and can again (its failure is in the line of its close).
                if self.held.lock().unwrap().remove(id).is_some() || reopening {
                    eprintln!("magpie-server: the store of tenant {id:?} could not write; it is open for writing again: its writes are taken again.");
                }
                s
            }
            // A store that an older release wrote (ANU-118, B14). The open changed nothing.
            Err(magpiedb::Error::NeedsUpgrade { from, to, .. }) => return Err(self.needs_upgrade(id, &dir, from, to)),
            // No room on the volume: the store is held read-only, so the tenant's queries answer, and the open for
            // writing is tried again later. With room, a store that does not open is an error, as it was.
            Err(e) if reopening || e.disk_full() || magpiedb::internals::low_space(&dir, self.opts.min_free_bytes).is_some() => {
                let first = self.held.lock().unwrap().insert(id.to_string(), Instant::now() + TRY_AGAIN).is_none();
                match crate::local::open_read_only(&dir, &self.opts) {
                    Ok(ro) => {
                        if first {
                            eprintln!("magpie-server: the store of tenant {id:?} cannot write: it does not open for writing ({e}). It is open read-only: queries answer, writes are refused (503). The server tries again every {TRY_AGAIN:?}; no accepted write is lost.");
                        }
                        ro
                    }
                    // A store that stopped between its two commits opens only for writing.
                    Err(ro) => {
                        if first {
                            eprintln!("magpie-server: the store of tenant {id:?} does not open for writing ({e}) and not read-only ({ro}): its requests are refused (503). The server tries again every {TRY_AGAIN:?} when there is room; no accepted write is lost.");
                        }
                        return Err(unavailable(format!("cannot open the store of tenant {id:?}: {e}")));
                    }
                }
            }
            Err(e) => {
                // The system gave no thread (the reserve was not enough, or another process of the container took
                // them): the documented refusal, and the same request passes later.
                if threads::none_left(&e) {
                    // The open of a tenant with no store made its folder and then failed: nothing was accepted
                    // into it, so it goes (an empty tenant folder would be opened by the retention and counted as
                    // a tenant). Only for this error: this open held the writer lock of the folder then (the lock
                    // is the first thing of an open), so the folder is of no other process (an import).
                    if new {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                    return Err(unavailable(NO_THREADS.to_string()));
                }
                return Err(unavailable(format!("cannot open the store of tenant {id:?}: {e}")));
            }
        };
        crate::local::say_old_copy(&s, &format!("the store of tenant {id:?}"), &self.command("--finalize", Some(id)), &mut self.old_copy_said.lock().unwrap().entry(id.to_string()).or_default());
        let s = Arc::new(s);
        {
            // The values of stores that closed go when there are many: the list stays near the open stores.
            let mut kept = self.kept.lock().unwrap();
            if kept.len() > open.len() + 64 {
                kept.retain(|k, _| open.contains_key(k));
            }
            kept.insert(id.to_string(), keep);
        }
        open.insert(id.to_string(), (s.clone(), Instant::now()));
        Ok(s)
    }

    /// For `/healthz` (`Server::health`): `200 ok` while every open store takes writes and the volume of the
    /// tenants has room for a new one; else `503` with a fixed text.
    pub(crate) fn health(&self) -> (StatusCode, &'static str) {
        let Ok(open) = self.open.try_lock() else { return (StatusCode::OK, crate::local::HEALTHY) }; // a store opens or closes now
        let mut text = crate::local::HEALTHY;
        for (s, _) in open.values() {
            match s.health() {
                Health::Ok => {}
                Health::LowSpace { .. } if text == crate::local::HEALTHY => text = crate::local::NEARLY_FULL,
                Health::LowSpace { .. } => {}
                Health::Failed(_) | Health::ReadOnly => text = crate::local::CANNOT_WRITE,
            }
        }
        if text == crate::local::HEALTHY && magpiedb::internals::low_space(&self.root, self.opts.min_free_bytes).is_some() {
            text = crate::local::NEARLY_FULL;
        }
        (if text == crate::local::HEALTHY { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, text)
    }

    /// One look at the health of the stores (the server's task, once a second): one log line when it changes.
    pub fn look(&self) {
        let (_, now) = self.health();
        let mut said = self.said.lock().unwrap();
        if *said != now {
            match now {
                crate::local::HEALTHY => eprintln!("magpie-server: every open store takes writes again."),
                crate::local::NEARLY_FULL => eprintln!(
                    "magpie-server: the disk is nearly full: the volume of {} is under the reserve of free space (--min-free-mb). New spans and scores are refused (503). Queries, deletes, drops, the retention and the purge go on. Writes are taken again when there is room.",
                    self.root.display()
                ),
                _ => eprintln!("magpie-server: a store cannot write: its writes are refused (503), its queries go on. It is opened again at the next request for it when no request holds it."),
            }
            *said = now;
        }
    }

    /// Opens the store of every tenant that has one, as a read does. For retention: a store drops its old spans
    /// when it opens and while it is open (`Options::retention`), and a tenant with no requests has no open store.
    /// At most `max_open` are open at once, as always; `sweep` closes them when they are idle. Returns how many
    /// stores it asked for.
    pub fn open_all(&self) -> usize {
        let Ok(dirs) = std::fs::read_dir(&self.root) else { return 0 };
        let ids: Vec<String> = dirs.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect();
        // A folder that is no tenant (a bad name) or a store that does not open now is left for the next time.
        ids.iter().filter(|id| self.get(id, false).is_ok()).count()
    }

    /// The round of the retention (the server: at start, every hour, and after a change of the settings file): opens
    /// the store of every tenant that has a retention now, as `open_all` does. A tenant that keeps everything is
    /// not opened: it has nothing to drop. Returns how many stores it asked for.
    pub fn visit(&self) -> usize {
        let Ok(dirs) = std::fs::read_dir(&self.root) else { return 0 };
        let ids: Vec<String> = dirs.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect();
        ids.iter().filter(|id| check_id(id).is_ok() && self.keep(id).is_some()).filter(|id| self.get(id, false).is_ok()).count()
    }

    /// The settings per tenant, if the server has a file.
    pub fn settings(&self) -> Option<&Arc<Settings>> {
        self.settings.as_ref()
    }

    /// Closes the stores that no request asked for in `idle` and that no request holds. Returns how many it closed.
    pub fn sweep(&self, idle: Duration) -> usize {
        let mut open = self.open.lock().unwrap();
        let old: Vec<String> =
            open.iter().filter(|(_, (s, used))| used.elapsed() >= idle && Arc::strong_count(s) == 1).map(|(k, _)| k.clone()).collect();
        for k in &old {
            let (s, _) = open.remove(k).expect("listed above");
            close(k, s);
        }
        old.len()
    }

    /// Closes every store (at shutdown). A store that a request still holds is committed; it stops when the request
    /// drops it. Returns false if a commit or close failed.
    ///
    /// A store whose writer failed (no thread for its commit, a full disk) and that no request asked for again is
    /// still open here. Its close fails by design, but nothing of it is lost: its accepted writes are in its write
    /// log. It is opened once more and closed, as the next start would do: when that works the stop is clean; when
    /// not, the line names the tenant and the stop is not clean (ANU-88: before, any such store made the exit 1).
    pub fn close_all(&self) -> bool {
        self.stop_upgrades();
        let mut ok = true;
        for (k, (s, _)) in self.open.lock().unwrap().drain() {
            ok &= match Arc::try_unwrap(s) {
                Ok(s) => {
                    let failed = matches!(s.health(), Health::Failed(_));
                    match s.close() {
                        Ok(()) => true,
                        Err(e) if failed => match Store::open(self.root.join(&k), Options { retention: self.keep(&k), on_retention_drop: Some(crate::say::log_drops(Some(&k))), on_pack_error: Some(crate::say::log_pack_errors(Some(&k))), ..self.opts.clone() }).and_then(Store::close) {
                            Ok(()) => {
                                eprintln!("magpie-server: the store of tenant {k:?} could not write ({e}). It was opened again and closed at this stop: its accepted writes are applied, nothing is lost.");
                                true
                            }
                            Err(again) => {
                                eprintln!("magpie-server: the store of tenant {k:?} could not write ({e}) and did not open again at this stop ({again}). Its accepted writes are in its write log; the next start applies them.");
                                false
                            }
                        },
                        Err(e) => {
                            eprintln!("magpie-server: closing the store of tenant {k:?}: {e}");
                            false
                        }
                    }
                }
                Err(s) => s.commit().inspect_err(|e| eprintln!("magpie-server: committing the store of tenant {k:?}: {e}")).is_ok(),
            };
        }
        ok
    }

    /// A request for a tenant whose store has an older format. With no `--upgrade auto`: the fixed refusal, and
    /// one log line per tenant with the command. With it: the upgrade starts on a thread of its own, or the
    /// tenant goes into the line (one upgrade at a time in the whole server), and the tenant answers 503 until it
    /// is done; no old copy is kept (as `Options::upgrade: Auto`).
    fn needs_upgrade(&self, id: &str, dir: &std::path::Path, from: u32, to: u32) -> Failure {
        let mut up = self.upgrades.lock().unwrap();
        if !self.auto_upgrade {
            if up.said.insert(id.to_string()) {
                eprintln!(
                    "magpie-server: the store of tenant {id:?} needs an upgrade: an older release of Magpie wrote it (format version {from}; this build works with {to}). Its requests are refused (503); the other tenants work. Nothing was changed. Stop the server, run `{}` (`--check` first says what it takes), and start the server again. Or start the server with --upgrade auto.",
                    self.command("", None)
                );
            }
            return unavailable(NEEDS_UPGRADE.to_string());
        }
        if up.failed.contains(id) {
            return unavailable(UPGRADE_FAILED.to_string());
        }
        if up.now.as_deref() == Some(id) || up.line.iter().any(|t| t == id) {
            return unavailable(UPGRADING.to_string());
        }
        if up.now.is_some() {
            up.line.push_back(id.to_string());
            return unavailable(UPGRADING.to_string());
        }
        if up.stopping {
            return unavailable(UPGRADING.to_string()); // the next start does it
        }
        up.now = Some(id.to_string());
        up.progress = Arc::default();
        let (root, opts, upgrades, first) = (self.root.clone(), self.opts.clone(), self.upgrades.clone(), (id.to_string(), dir.to_path_buf(), up.progress.clone()));
        let started = std::thread::Builder::new().name("magpie-upgrade".into()).spawn(move || {
            let mut next = Some(first);
            while let Some((id, dir, progress)) = next {
                eprintln!("magpie-server: the store of tenant {id:?} has an older format: its upgrade in place starts (--upgrade auto). The tenant answers 503 until it is done; no old copy is kept.");
                // A panic (a fault of the engine on this one store) is a failed upgrade of this tenant: the others in
                // the line get their turn, and this one its answer.
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::upgrading::run(&format!("the store of tenant {id:?}"), &dir, &opts, &progress)))
                    .map_or_else(|_| Err("it stopped by a panic (above)".to_string()), |done| done.map_err(|e| crate::upgrading::why(&e)));
                let mut up = upgrades.lock().unwrap_or_else(|e| e.into_inner());
                match done {
                    Ok(_) => {}
                    Err(e) if up.stopping => eprintln!("magpie-server: tenant {id:?}: {e}"),
                    Err(e) => {
                        eprintln!(
                            "magpie-server: the upgrade of the store of tenant {id:?} FAILED: {e}. No write is lost. Its requests are refused (503). Fix the cause, then run `{}` with the server stopped, or start the server again.",
                            command(&root, "", Some(&id))
                        );
                        up.failed.insert(id);
                    }
                }
                up.progress = Arc::default();
                next = if up.stopping { None } else { up.line.pop_front() }.map(|id| {
                    let dir = root.join(&id);
                    (id, dir, up.progress.clone())
                });
                up.now = next.as_ref().map(|(id, _, _)| id.clone());
            }
        });
        match started {
            Ok(t) => up.thread = Some(t),
            Err(e) => {
                up.now = None;
                return unavailable(format!("{}the upgrade of the store of this tenant did not start: {e}", crate::upgrading::WORD));
            }
        }
        unavailable(UPGRADING.to_string())
    }

    /// Ends the upgrade that runs, at the stop of the server: it removes what it made, so the disk does not hold half
    /// a store, and the store is as it was. The next start begins it again.
    fn stop_upgrades(&self) {
        let thread = {
            let mut up = self.upgrades.lock().unwrap_or_else(|e| e.into_inner());
            up.stopping = true;
            up.progress.stop();
            up.thread.take()
        };
        if let Some(t) = thread {
            let _ = t.join();
        }
    }

    /// The command `magpie-server upgrade` for this folder, or for one tenant of it.
    fn command(&self, flags: &str, tenant: Option<&str>) -> String {
        command(&self.root, flags, tenant)
    }

    pub fn open_count(&self) -> usize {
        self.open.lock().unwrap().len()
    }
}

/// `magpie-server upgrade` for a folder of tenants, or for one of them, to copy into a shell.
pub(crate) fn command(root: &std::path::Path, flags: &str, tenant: Option<&str>) -> String {
    let gap = if flags.is_empty() { "" } else { " " };
    let one = tenant.map_or(String::new(), |t| format!(" --tenant {t}"));
    format!("magpie-server upgrade {flags}{gap}--tenants-dir {}{one}", magpiedb::upgrade::quoted(&root.display().to_string()))
}

/// Closes a store that no request holds. A failed close is logged: its writes stay in the write log (durability
/// `os` or `disk`) and come back at the next open.
/// (Callers check that no request holds it. If one did, the store would stop when that request drops it.)
fn close(id: &str, s: Arc<Store>) {
    if let Ok(s) = Arc::try_unwrap(s) {
        if let Err(e) = s.close() {
            eprintln!("magpie-server: closing the store of tenant {id:?}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use magpiedb::{testing, DeleteTraces, Span};

    use super::*;
    use crate::tenant_settings::Settings;

    /// The store of a tenant whose writer failed is closed and opened again only when the volume has the room of an
    /// open (`internals::open_room`). With no room (here: a reserve that no volume has) the next request gets the
    /// failed store, which still answers queries; with no reserve it gets a new writer.
    #[test]
    fn a_failed_store_of_a_tenant_is_not_closed_for_an_open_that_has_no_room() {
        for (min_free, opens_again) in [(u64::MAX / 4, false), (0, true)] {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
            let root = std::env::temp_dir().join(format!("magpie-tenants-room-{}-{nanos}", std::process::id()));
            let st = Store::open(root.join("acme"), Options { min_free_bytes: Some(0), ..Default::default() }).unwrap();
            let mut span = Span::new("t", "s", "model_generation", 4_000_000);
            span.user_id = Some("ann".into());
            st.write(vec![span]).unwrap();
            st.close().unwrap();
            let tenants = Tenants::new(&root, Options { min_free_bytes: Some(min_free), ..Default::default() }, 4).unwrap();
            let store = tenants.get("acme", false).unwrap();
            testing::fail_deletes(&store, 1);
            assert!(store.delete_traces(&DeleteTraces::UserId("ann".into())).is_err());
            assert!(matches!(store.health(), Health::Failed(_)), "{:?}", store.health());
            drop(store); // no request holds it
            let store = tenants.get("acme", false).unwrap();
            assert_eq!(!matches!(store.health(), Health::Failed(_)), opens_again, "reserve {min_free}: {:?}", store.health());
            if !opens_again {
                assert_eq!(store.span_count(), 1, "the failed store still answers queries");
            }
            drop(store);
            drop(tenants);
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    /// ANU-88. A commit of an open store got no thread (`testing::fail_commits`: what Tantivy answers at the thread
    /// limit of the process or of a container). The write before it was answered OK, so the server must show it:
    /// the next request for the tenant gets a store that has the span, with no restart.
    #[test]
    fn a_write_answered_ok_is_shown_after_a_commit_that_got_no_thread() {
        for at in [0, 1] {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
            let root = std::env::temp_dir().join(format!("magpie-tenants-threads-{}-{nanos}", std::process::id()));
            let opts = Options { durability: magpiedb::Durability::Os, commit_interval: Some(Duration::from_millis(20)), min_free_bytes: Some(0), ..Default::default() };
            let tenants = Tenants::new(&root, opts, 4).unwrap();
            let store = tenants.get("acme", true).unwrap();
            store.write(vec![Span::new("t1", "s1", "model_generation", 4_000_000)]).unwrap();
            store.commit().unwrap();
            testing::fail_commits(&store, 1, at);
            assert_eq!(store.write(vec![Span::new("t2", "s2", "model_generation", 5_000_000)]).unwrap(), 1, "the write is answered OK");
            drop(store); // the request ended
            let until = Instant::now() + Duration::from_secs(20);
            let mut seen = (0, Health::Ok);
            while Instant::now() < until && seen.0 != 2 {
                std::thread::sleep(Duration::from_millis(50));
                let store = tenants.get("acme", false).unwrap();
                seen = (store.span_count(), store.health());
            }
            assert_eq!(seen.0, 2, "commit {at}: the accepted span is not shown; the store is {:?}", seen.1);
            assert!(tenants.close_all(), "commit {at}: the stop is clean");
            drop(tenants);
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        std::env::temp_dir().join(format!("magpie-tenants-{name}-{}-{nanos}", std::process::id()))
    }

    fn with_log() -> Options {
        Options { durability: magpiedb::Durability::Os, commit_interval: Some(Duration::from_millis(20)), min_free_bytes: Some(0), ..Default::default() }
    }

    /// A tenant with one write answered OK whose commit then got no thread: the store has failed when this returns.
    /// The handle is the request that wrote: the store is in use until it is dropped.
    fn failed_tenant(tenants: &Tenants, id: &str) -> Arc<Store> {
        let store = tenants.get(id, true).unwrap();
        store.write(vec![Span::new("t1", "s1", "model_generation", 4_000_000)]).unwrap();
        store.commit().unwrap();
        testing::fail_commits(&store, 1, 0);
        assert_eq!(store.write(vec![Span::new("t2", "s2", "model_generation", 5_000_000)]).unwrap(), 1, "the write is answered OK");
        let until = Instant::now() + Duration::from_secs(20);
        while !matches!(store.health(), Health::Failed(_)) {
            assert!(Instant::now() < until, "the commit on the timer did not fail");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(store.span_count(), 1, "the failed store shows its last commit");
        store
    }

    /// ANU-88. The same under steady load: two requests take turns so that one of them holds the store at every
    /// moment. The failed store must still be opened again, and the accepted span shown.
    #[test]
    fn a_failed_store_that_is_always_in_use_is_opened_again() {
        let root = scratch("busy");
        let tenants = Arc::new(Tenants::new(&root, with_log(), 4).unwrap());
        let first = failed_tenant(&tenants, "acme"); // a request that is in work when the two start
        let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let until = Instant::now() + Duration::from_secs(4);
        let requests: Vec<_> = (0..2)
            .map(|i| {
                let (tenants, seen) = (tenants.clone(), seen.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(30 * i)); // the turns overlap
                    while Instant::now() < until && seen.load(std::sync::atomic::Ordering::Relaxed) < 2 {
                        let store = tenants.get("acme", false).unwrap();
                        seen.fetch_max(store.span_count(), std::sync::atomic::Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(60)); // the request works
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(100));
        drop(first);
        requests.into_iter().for_each(|r| r.join().unwrap());
        assert_eq!(seen.load(std::sync::atomic::Ordering::Relaxed), 2, "under steady load the accepted span was never shown");
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// ANU-88. A stop with a failed store that no request asked for again: nothing is lost (the write log has the
    /// span), so the stop is clean, and the next start shows the span.
    #[test]
    fn a_stop_with_a_failed_store_is_clean_and_loses_nothing() {
        let root = scratch("stop");
        let tenants = Tenants::new(&root, with_log(), 4).unwrap();
        drop(failed_tenant(&tenants, "acme"));
        assert!(tenants.close_all(), "the stop is not clean");
        let tenants = Tenants::new(&root, with_log(), 4).unwrap();
        assert_eq!(tenants.get("acme", false).unwrap().span_count(), 2);
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
    }

    /// A span that started `hours` ago (and a little more: the cutoff is a whole hour).
    fn aged(trace: &str, hours: i64) -> Span {
        Span::new(trace, "s", "agent_run", now_ms() - hours * 3_600_000 - 1)
    }

    fn settings(dir: &std::path::Path, text: &str) -> Arc<Settings> {
        std::fs::write(dir.join("settings.json"), text).unwrap();
        Arc::new(Settings::open(dir.join("settings.json")).unwrap())
    }

    fn wait_for(store: &Store, spans: u64, what: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        while store.span_count() != spans {
            assert!(Instant::now() < until, "{what}: {} spans, expected {spans}", store.span_count());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// ANU-121. A store that a request holds all the time gets the new retention of its tenant with no close, in
    /// both directions: at the reload (`apply_settings`) and at a request (`get`). A store that kept its old value
    /// would go on dropping what the operator now keeps.
    #[test]
    fn an_open_store_that_is_in_use_gets_the_new_retention_of_its_tenant() {
        let root = scratch("retention-held");
        std::fs::create_dir_all(&root).unwrap();
        let hours = |n: u64| Duration::from_secs(n * 3600);
        let file = settings(&root, r#"{"tenants": {"acme": {"retention": "forever"}}}"#);
        let opts = Options { durability: magpiedb::Durability::None, commit_interval: None, retention: Some(hours(24)), min_free_bytes: Some(0), ..Default::default() };
        let tenants = Tenants::new(root.join("t"), opts, 4).unwrap().with_settings(file.clone());
        // Other tests of this process have no retention: the period is theirs to ignore.
        testing::RETENTION_PERIOD_MS.store(50, std::sync::atomic::Ordering::Relaxed);
        let held = tenants.get("acme", true).unwrap(); // a request that never ends
        held.write(vec![aged("h3", 3), aged("h30", 30), aged("now", 0)]).unwrap();
        held.commit().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(held.span_count(), 3, "forever: nothing goes, though the server keeps 24 h");
        // No value of its own: the server's 24 hours, at the reload, with no request and no close.
        std::fs::write(root.join("settings.json"), r#"{"tenants": {}}"#).unwrap();
        assert_eq!(file.reload(Some(hours(24))), Ok(Some(crate::tenant_settings::Change { own: 0, shorter: 1 })));
        tenants.apply_settings();
        wait_for(&held, 2, "the server's 24 h");
        // 2 hours, seen by the next request for the tenant (no `apply_settings` here).
        std::fs::write(root.join("settings.json"), r#"{"tenants": {"acme": {"retention": "2h"}}}"#).unwrap();
        file.reload(Some(hours(24))).unwrap();
        let second = tenants.get("acme", false).unwrap();
        assert!(Arc::ptr_eq(&held, &second), "the same open store");
        wait_for(&held, 1, "2 h");
        // Forever again: an old span that comes now stays over many rounds of the timer.
        std::fs::write(root.join("settings.json"), r#"{"tenants": {"acme": {"retention": "forever"}}}"#).unwrap();
        file.reload(Some(hours(24))).unwrap();
        tenants.apply_settings();
        held.write(vec![aged("late", 30)]).unwrap();
        held.commit().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(held.span_count(), 2, "forever again");
        drop((held, second));
        assert!(tenants.close_all());
        // The next open takes the value of the file too (forever), not the server's 24 hours.
        let again = tenants.get("acme", false).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(again.span_count(), 2);
        drop(again);
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// ANU-88. The open of a new tenant's store gets no thread: the documented refusal, and no folder of the tenant
    /// stays. The next request, with threads, passes.
    #[test]
    fn an_open_that_gets_no_thread_is_refused_and_leaves_no_folder() {
        let root = scratch("open");
        let tenants = Tenants::new(&root, with_log(), 4).unwrap();
        testing::NO_THREAD_AT_OPEN.set(1);
        let (status, text) = tenants.get("acme", true).err().expect("refused");
        assert_eq!((status, text.as_str()), (StatusCode::SERVICE_UNAVAILABLE, NO_THREADS));
        assert!(!root.join("acme").exists(), "the folder of the tenant stays: {:?}", std::fs::read_dir(root.join("acme")).map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
        assert_eq!(tenants.open_all(), 0, "a tenant with no accepted write is no tenant");
        assert_eq!(tenants.get("acme", true).unwrap().span_count(), 0);
        // A tenant that HAS a store keeps its folder when its open gets no thread.
        assert!(tenants.close_all());
        testing::NO_THREAD_AT_OPEN.set(1);
        assert_eq!(tenants.get("acme", false).err().expect("refused").1, NO_THREADS);
        assert!(root.join("acme").join("store.json").exists());
        assert!(tenants.get("acme", false).is_ok());
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// ANU-88. Before the threads run out: with no room for the threads of one more store (and the reserve), the
    /// store used longest ago closes first; when every open store is in use, the request is refused with the
    /// documented text, before any file of the tenant is made.
    #[test]
    fn with_no_room_for_its_threads_a_store_is_not_opened() {
        let root = scratch("gate");
        let mut tenants = Tenants::new(&root, with_log(), 100).unwrap();
        let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let f = full.clone();
        tenants.threads = Box::new(move || Some(if f.load(std::sync::atomic::Ordering::Relaxed) { Limit { used: 1000, max: 1024, what: "test" } } else { Limit { used: 10, max: 1024, what: "test" } }));
        let a = tenants.get("a", true).unwrap();
        full.store(true, std::sync::atomic::Ordering::Relaxed);
        let (status, text) = tenants.get("b", true).err().expect("refused: the one open store is in use");
        assert_eq!((status, text.as_str()), (StatusCode::SERVICE_UNAVAILABLE, NO_THREADS));
        assert!(!root.join("b").exists());
        drop(a);
        tenants.get("b", true).unwrap(); // `a` closed for it
        assert_eq!(tenants.open_count(), 1);
        assert!(tenants.get("a", false).is_ok(), "an open store needs no new thread");
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
    }


    /// ANU-88, the review of 6eeb626 (its test). Tenant "a": its store failed and a long request (a query of 3 s)
    /// holds it. Its 32 OTLP writes must not wait in `get` with their write place (16 for all tenants): tenant "b"
    /// is healthy, and its write must not wait for "a". On 6eeb626 each write of "a" waited 1 s and the write of
    /// "b" took 1 to 2 s; now the writes of "a" get their 503 at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_writes_of_a_failed_tenant_do_not_hold_up_other_tenants() {
        use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
        use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span as OSpan};
        use prost::Message;
        use tower::ServiceExt;
        let root = scratch("slots");
        let tenants = Arc::new(Tenants::new(&root, with_log(), 8).unwrap());
        let srv = crate::Server::with_tenants(tenants.clone(), 16 << 20);
        let app = srv.http();
        let send = |tenant: &'static str, i: u64| {
            let app = app.clone();
            let span = OSpan { trace_id: vec![1; 16], span_id: (i + 1).to_be_bytes().to_vec(), name: "x".into(), start_time_unix_nano: 1_764_000_000_000_000_000, end_time_unix_nano: 1_764_000_000_000_000_001, ..Default::default() };
            let body = ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans: vec![span], ..Default::default() }], ..Default::default() }] }.encode_to_vec();
            async move {
                let req = axum::http::Request::post("/v1/traces").header("content-type", "application/x-protobuf").header(TENANT_HEADER, tenant).body(axum::body::Body::from(body)).unwrap();
                let t = Instant::now();
                let status = app.oneshot(req).await.unwrap().status();
                (status, t.elapsed())
            }
        };
        let (status, took) = send("b", 0).await;
        eprintln!("REVIEW: b alone: {status} in {took:?}");
        let t = tenants.clone();
        let held = tokio::task::spawn_blocking(move || failed_tenant(&t, "a")).await.unwrap();
        let hold = tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_secs(3)); // the long query of tenant a
            drop(held);
        });
        let writers: Vec<_> = (0..32).map(|i| tokio::spawn(send("a", 100 + i))).collect();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, took) = send("b", 1).await;
        eprintln!("REVIEW: b while a waits: {status} in {took:?}");
        let mut a = Vec::new();
        for w in writers {
            a.push(w.await.unwrap());
        }
        eprintln!("REVIEW: a: {:?}", a.iter().map(|(s, d)| (s.as_u16(), d.as_millis())).collect::<Vec<_>>());
        let slowest = a.iter().map(|(_, d)| *d).max().unwrap();
        hold.await.unwrap();
        drop((srv, app));
        assert!(tenants.close_all());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(took < Duration::from_millis(300), "tenant b waited {took:?} for the writes of tenant a (status {status})");
        assert_eq!(status, StatusCode::OK);
        assert!(a.iter().all(|(s, _)| *s == StatusCode::SERVICE_UNAVAILABLE), "a write of the failed store is refused: {a:?}");
        assert!(slowest < Duration::from_millis(900), "a write of tenant a waited {slowest:?}");
    }
}
