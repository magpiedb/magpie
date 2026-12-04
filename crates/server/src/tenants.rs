//! Many tenants (customers) in one server: one store per tenant, in `<root>/<tenant id>` (ANU-34). A request names
//! its tenant in the `x-magpie-tenant` header. The store opens when a request needs it and closes when it has been
//! idle, or when the limit of open stores is reached and it is the one used longest ago.
//!
//! Why a limit: an open store holds 21 threads and about 7 to 12 MB of memory (bench/tenants), and macOS allows
//! 6,144 threads per process. Tenants are apart by construction: each has its own folder, files and writer.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use magpiedb::{Health, Options, Store};

use crate::Failure;

/// The request header that names the tenant. Set it in a proxy that authenticates the caller; the server trusts it.
pub const TENANT_HEADER: &str = "x-magpie-tenant";

/// The longest tenant id.
const MAX_ID: usize = 64;

pub struct Tenants {
    root: PathBuf,
    opts: Options,
    max_open: usize,
    /// Open stores and when a request last asked for each.
    // ponytail: one lock, held while a store opens or closes (ms, or longer when a close waits for a merge);
    // per-tenant slots if that shows in request times.
    open: Mutex<HashMap<String, (Arc<Store>, Instant)>>,
    /// Stores that are open read-only because they did not open for writing (a full disk; `local.rs` has the rule
    /// for one store): not before this time is the open for writing tried again.
    held: Mutex<HashMap<String, Instant>>,
    /// What the log said last about the health of the stores (`look`).
    said: Mutex<&'static str>,
}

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

fn unavailable(m: String) -> Failure {
    (StatusCode::SERVICE_UNAVAILABLE, m)
}

impl Tenants {
    /// `root`: one folder per tenant goes here. `opts`: for every tenant's store. `max_open`: stores open at once.
    pub fn new(root: impl Into<PathBuf>, opts: Options, max_open: usize) -> std::io::Result<Tenants> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Tenants { root, opts, max_open: max_open.max(1), open: Mutex::new(HashMap::new()), held: Mutex::new(HashMap::new()), said: Mutex::new(crate::local::HEALTHY) })
    }

    /// The tenant's store, opened if needed. `create`: make the store if the tenant has none (writes). Without it, a
    /// tenant with no store is a 404, and no folder is made (reads).
    pub(crate) fn get(&self, id: &str, create: bool) -> Result<Arc<Store>, Failure> {
        // Never the id: it can be a header of a client (`--auth trusted-header`; D267).
        check_id(id).map_err(|_| (StatusCode::BAD_REQUEST, format!("{TENANT_HEADER} is not a tenant id: 1 to {MAX_ID} characters of a-z, 0-9, _ and -")))?;
        let mut open = self.open.lock().unwrap();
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
        if !create && !dir.exists() {
            return Err((StatusCode::NOT_FOUND, "this tenant has no data".to_string()));
        }
        if open.len() >= self.max_open {
            // Under the lock no request can take a new handle: a count of 1 means no request holds the store.
            let lru = open.iter().filter(|(_, (s, _))| Arc::strong_count(s) == 1).min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone());
            let Some(k) = lru else {
                return Err(unavailable(format!("{} tenant stores are open and all in use; try again", self.max_open)));
            };
            let (s, _) = open.remove(&k).expect("found above");
            close(&k, s);
        }
        // Each tenant's store gets its own `Options` here. Today they are all the same; a value per tenant (its own
        // retention) is a change of this line.
        let s = match Store::open(&dir, self.opts.clone()) {
            Ok(s) => {
                // One line for a store that could not write and can again (its failure is in the line of its close).
                if self.held.lock().unwrap().remove(id).is_some() || reopening {
                    eprintln!("magpie-server: the store of tenant {id:?} could not write; it is open for writing again: its writes are taken again.");
                }
                s
            }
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
            Err(e) => return Err(unavailable(format!("cannot open the store of tenant {id:?}: {e}"))),
        };
        let s = Arc::new(s);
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
    pub fn close_all(&self) -> bool {
        let mut ok = true;
        for (k, (s, _)) in self.open.lock().unwrap().drain() {
            ok &= match Arc::try_unwrap(s) {
                Ok(s) => s.close().inspect_err(|e| eprintln!("magpie-server: closing the store of tenant {k:?}: {e}")).is_ok(),
                Err(s) => s.commit().inspect_err(|e| eprintln!("magpie-server: committing the store of tenant {k:?}: {e}")).is_ok(),
            };
        }
        ok
    }

    pub fn open_count(&self) -> usize {
        self.open.lock().unwrap().len()
    }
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
}
