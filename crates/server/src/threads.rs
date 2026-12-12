//! The threads of this process and the limit that the system puts on them (ANU-88, D343).
//!
//! Why: an open store holds `store_threads()` threads (8 for a tenant store: its writer, and for each of its two
//! indexes an indexing worker, a segment updater and its merge threads, 2 and 1), the process holds one search pool
//! for all its stores (one thread for each CPU up to 8, ANU-51), and a commit starts a thread again each time
//! (Tantivy 0.27, `index_writer.rs`, `prepare_commit`). At the limit the system refuses a new thread (`EAGAIN`): a store does not
//! open, and the commit of a store that is open fails. So the tenants' router asks here before it opens a store,
//! and keeps a reserve.
//!
//! The limits that are read. macOS: `kern.num_taskthreads` (threads of one process). Linux: `pids.max` of the
//! cgroup of the process and of every cgroup above it (Docker `--pids-limit`, Kubernetes `podPidsLimit`; it counts
//! the threads of every process in the cgroup, `pids.current`), `RLIMIT_NPROC` and
//! `/proc/sys/kernel/threads-max` (both count more than this process: they are read as limits of this process
//! alone, so they are only an upper bound). Any other system: no limit is known, and nothing is refused here.

use magpiedb::{Error, Options};

/// The merge threads of the span index of a tenant store (`Options::merge_threads`; its traces index gets 1). A
/// server holds many stores, most of them small: two merges at once per store, not the 4 to 16 of one big store
/// (ANU-51). Before: 4 and 4.
pub const TENANT_MERGE_THREADS: usize = 2;

/// The options of a tenant store, with the merge threads of a tenant store unless they are set (`Tenants::new`).
pub fn tenant_options(mut opts: Options) -> Options {
    opts.merge_threads.get_or_insert(TENANT_MERGE_THREADS);
    opts
}

/// The threads that one open tenant store holds, before any write and after a commit, with the options of the
/// binary (`magpiedb::internals::store_threads`: 8; it was 21 with a search pool per store). The search pool of the
/// process is not in it: it starts once, with the first store (`pool_to_start`). Measured by
/// `an_open_store_holds_its_threads` (`tests/threads.rs`), which fails when the number changes. Never under the real
/// count: the router keeps room for this many before it opens a store.
pub fn store_threads() -> u64 {
    magpiedb::internals::store_threads(&tenant_options(Options::default())) as u64
}

/// The threads of the search pool of the process when it does not run yet: the first open store starts it.
pub fn pool_to_start() -> u64 {
    if magpiedb::internals::search_pool_running() { 0 } else { magpiedb::internals::search_threads() as u64 }
}

/// One limit of the system and how much of it is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// Threads that count against the limit now.
    pub used: u64,
    pub max: u64,
    /// The name of the limit, for a log line.
    pub what: &'static str,
}

impl Limit {
    /// The threads that stay free for the server itself: the threads that serve requests (tokio starts up to 512
    /// of them when requests wait for a store), the thread a commit starts again, the threads of merges. An eighth
    /// of the limit, at least 16 and at most 512.
    pub fn reserve(&self) -> u64 {
        (self.max / 8).clamp(16, 512)
    }

    /// Is there room for one more open store of `per_store` threads (`magpiedb::internals::store_threads`), with the
    /// search pool if it does not run yet (`pool_to_start`) and the reserve?
    pub fn room_for(&self, per_store: u64) -> bool {
        self.room_given(per_store, pool_to_start())
    }

    /// `room_for` with the threads of the pool that the open would start.
    pub fn room_given(&self, per_store: u64, pool: u64) -> bool {
        self.used.saturating_add(per_store).saturating_add(pool).saturating_add(self.reserve()) <= self.max
    }

    /// How many tenant stores can be open at once under this limit, when `others` threads are not of a store.
    pub fn stores(&self, others: u64) -> u64 {
        self.stores_given(others, pool_to_start(), store_threads())
    }

    /// `stores` with the threads of the pool still to start and the threads of one store.
    pub fn stores_given(&self, others: u64, pool: u64, per_store: u64) -> u64 {
        self.max.saturating_sub(self.reserve()).saturating_sub(others).saturating_sub(pool) / per_store.max(1)
    }
}

/// The limit with the least room, of those the system shows. None: no limit is known.
pub fn tightest() -> Option<Limit> {
    limits().into_iter().min_by_key(|l| l.max.saturating_sub(l.used))
}

/// The threads of this process. None: the system does not say.
pub fn now() -> Option<u64> {
    own()
}

/// Is this the error of a system that gave no new thread? By the kind of an I/O error (`EAGAIN`), or by the text
/// of an error that was wrapped on its way: Tantivy 0.27 gives the error of a worker as an `IoError`, and a thread
/// pool that did not start as a `SystemError` with a fixed text (`segment_updater.rs`, `executor.rs`).
pub fn none_left(e: &Error) -> bool {
    let by_text = |text: String| {
        text.contains("Resource temporarily unavailable") || text.contains("os error 35") || text.contains("os error 11") || text.contains("Failed to spawn") || text.contains("operation would block")
    };
    match e {
        Error::Io(io) => io.kind() == std::io::ErrorKind::WouldBlock || by_text(io.to_string()),
        Error::Index(t) => by_text(t.to_string()),
        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn own() -> Option<u64> {
    // SAFETY: `proc_pidinfo` fills at most `size` bytes of the zeroed struct that it gets.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&mut info as *mut libc::proc_taskinfo).cast(), size);
        (got == size && info.pti_threadnum > 0).then_some(info.pti_threadnum as u64)
    }
}

#[cfg(target_os = "macos")]
fn limits() -> Vec<Limit> {
    let mut max: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name ends with a zero byte, and the system writes at most `len` bytes into `max`.
    let ok = unsafe { libc::sysctlbyname(c"kern.num_taskthreads".as_ptr(), (&mut max as *mut libc::c_int).cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
    match (ok && max > 0, own()) {
        (true, Some(used)) => vec![Limit { used, max: max as u64, what: "kern.num_taskthreads (the threads of one process on macOS)" }],
        _ => vec![],
    }
}

#[cfg(target_os = "linux")]
fn own() -> Option<u64> {
    threads_of_status(&std::fs::read_to_string("/proc/self/status").ok()?)
}

#[cfg(target_os = "linux")]
fn limits() -> Vec<Limit> {
    let mut all = Vec::new();
    let read = |p: &std::path::Path| std::fs::read_to_string(p).ok();
    // The cgroup of the process and every cgroup above it: each can have a limit of its own.
    for dir in cgroup_dirs(&read(std::path::Path::new("/proc/self/cgroup")).unwrap_or_default(), "pids") {
        let dir = std::path::Path::new(&dir);
        let max = read(&dir.join("pids.max")).and_then(|t| t.trim().parse::<u64>().ok()); // "max": no limit
        let used = read(&dir.join("pids.current")).and_then(|t| t.trim().parse::<u64>().ok());
        if let (Some(max), Some(used)) = (max, used) {
            all.push(Limit { used, max, what: "pids.max of the cgroup (the pids limit of the container)" });
        }
    }
    let Some(used) = own() else { return all };
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `getrlimit` writes one `rlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut lim) } == 0 && lim.rlim_cur != libc::RLIM_INFINITY {
        all.push(Limit { used, max: lim.rlim_cur as u64, what: "RLIMIT_NPROC (ulimit -u)" });
    }
    if let Some(max) = read(std::path::Path::new("/proc/sys/kernel/threads-max")).and_then(|t| t.trim().parse::<u64>().ok()) {
        all.push(Limit { used, max, what: "/proc/sys/kernel/threads-max" });
    }
    all
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn own() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn limits() -> Vec<Limit> {
    vec![]
}

/// The memory that the process can have, in bytes: the smallest limit of its container (the cgroup of the process and
/// every cgroup above it), else the memory of the machine. None: the system does not say.
#[cfg(target_os = "linux")]
pub(crate) fn memory() -> Option<u64> {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let dirs = cgroup_dirs(&read("/proc/self/cgroup").unwrap_or_default(), "memory");
    // Version 2: `max` when there is no limit. Version 1: a number above the memory of the machine.
    let limits = dirs.iter().flat_map(|d| [format!("{d}/memory.max"), format!("{d}/memory.limit_in_bytes")]).filter_map(|p| read(&p)?.trim().parse().ok());
    limits.chain(read("/proc/meminfo").as_deref().and_then(memory_of_meminfo)).min()
}

#[cfg(target_os = "macos")]
pub(crate) fn memory() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: the name ends with a zero byte, and the system writes at most `len` bytes into `bytes`.
    let ok = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&mut bytes as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
    (ok && bytes > 0).then_some(bytes)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn memory() -> Option<u64> {
    None
}

/// `MemTotal:` of `/proc/meminfo`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn memory_of_meminfo(t: &str) -> Option<u64> {
    let kib: u64 = t.lines().find_map(|l| l.strip_prefix("MemTotal:"))?.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}

/// `Threads:` of `/proc/self/status`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn threads_of_status(status: &str) -> Option<u64> {
    status.lines().find_map(|l| l.strip_prefix("Threads:")).and_then(|n| n.trim().parse().ok())
}

/// The folders that hold the limits of a `controller` (`pids`, `memory`) for the process, from the text of
/// `/proc/self/cgroup`: its own cgroup first, then each one above it. Version 2 has one line `0::<path>` under
/// `/sys/fs/cgroup`; version 1 has a line whose controllers name it, under `/sys/fs/cgroup/<controller>`. In a container the path is `/`: the mount point itself.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn cgroup_dirs(cgroup: &str, controller: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    for line in cgroup.lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(_), Some(controllers), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let base = match controllers {
            "" => "/sys/fs/cgroup".to_string(),
            c if c.split(',').any(|c| c == controller) => format!("/sys/fs/cgroup/{controller}"),
            _ => continue,
        };
        if path.split('/').any(|p| p == "..") {
            continue;
        }
        let mut path = path.trim_end_matches('/');
        loop {
            dirs.push(format!("{base}{path}"));
            match path.rfind('/') {
                Some(i) => path = &path[..i],
                None => break,
            }
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reserve_is_an_eighth_of_the_limit_between_16_and_512() {
        let l = |max| Limit { used: 0, max, what: "" };
        assert_eq!([l(64).reserve(), l(1024).reserve(), l(6144).reserve(), l(4_194_304).reserve()], [16, 128, 512, 512]);
        // A tenant store: its writer, 1 indexing worker, 1 segment updater and 2 merge threads in its span index, 1,
        // 1 and 1 in its traces index (ANU-51).
        let per = store_threads();
        assert_eq!(per, 8);
        // macOS: 6,144 threads, 512 of them the reserve, 40 of the server itself, 8 of the search pool: 698 stores
        // (266 with the 21 threads of a store before).
        assert_eq!(l(6144).stores_given(40, 8, per), (6144 - 512 - 40 - 8) / per);
        assert_eq!(l(6144).stores_given(40, 8, per), 698);
        assert_eq!(l(6144).stores_given(40, 0, 21), 266);
        assert!(Limit { used: 6144 - 512 - per, max: 6144, what: "" }.room_given(per, 0));
        assert!(!Limit { used: 6144 - 512 - per + 1, max: 6144, what: "" }.room_given(per, 0));
        // The first store also starts the pool.
        assert!(!Limit { used: 6144 - 512 - per, max: 6144, what: "" }.room_given(per, 8));
        // A tenant store with merge threads of its own keeps them.
        let own = tenant_options(Options { merge_threads: Some(6), ..Options::default() });
        assert_eq!((own.merge_threads, tenant_options(Options::default()).merge_threads), (Some(6), Some(TENANT_MERGE_THREADS)));
    }

    #[test]
    fn the_text_of_the_system_is_read() {
        assert_eq!(threads_of_status("Name:\tmagpie-server\nThreads:\t37\nSigQ:\t0/1\n"), Some(37));
        assert_eq!(threads_of_status("Name:\tx\n"), None);
        // Version 2, in a container and on a host; version 1.
        assert_eq!(cgroup_dirs("0::/\n", "pids"), ["/sys/fs/cgroup"]);
        assert_eq!(cgroup_dirs("0::/kubepods/pod1/c1\n", "memory"), ["/sys/fs/cgroup/kubepods/pod1/c1", "/sys/fs/cgroup/kubepods/pod1", "/sys/fs/cgroup/kubepods", "/sys/fs/cgroup"]);
        assert_eq!(cgroup_dirs("12:memory:/docker/abc\n5:cpu,pids:/docker/abc\n", "pids"), ["/sys/fs/cgroup/pids/docker/abc", "/sys/fs/cgroup/pids/docker", "/sys/fs/cgroup/pids"]);
        assert_eq!(cgroup_dirs("12:memory:/x\n5:cpu,pids:/docker/abc\n", "memory"), ["/sys/fs/cgroup/memory/x", "/sys/fs/cgroup/memory"]);
        assert_eq!(cgroup_dirs("0::/../../x\nnot a line\n", "pids"), Vec::<String>::new());
        assert_eq!(memory_of_meminfo("MemTotal:       16384 kB\nMemFree:  1 kB\n"), Some(16 << 20));
        assert_eq!(memory_of_meminfo("MemFree:  1 kB\n"), None);
    }

    #[test]
    fn the_error_of_no_thread_is_known() {
        let io = |e: std::io::Error| Error::Io(e);
        assert!(none_left(&io(std::io::ErrorKind::WouldBlock.into())));
        assert!(none_left(&io(std::io::Error::other("index: An IO error occurred: 'Resource temporarily unavailable (os error 35)'"))));
        assert!(none_left(&io(std::io::Error::other("Failed to spawn segment updater thread"))));
        assert!(!none_left(&io(std::io::ErrorKind::NotFound.into())));
        assert!(!none_left(&Error::InvalidQuery("Failed to spawn".into())));
    }

    /// On macOS and Linux the process has threads and a limit above them.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn this_system_says_its_threads_and_a_limit() {
        let used = now().expect("the threads of this process");
        let limit = tightest().expect("a limit");
        assert!(used >= 1 && limit.max >= limit.used, "{used} {limit:?}");
        assert!(memory().expect("the memory of this system") > 64 << 20);
    }
}
