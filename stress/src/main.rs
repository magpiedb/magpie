//! Stress tests for magpiedb. See the subcommands in `main`. Each prints one JSON line and writes
//! `results/stress-<name>.json`. Stores live in `stress/work/` and are deleted after each run.
//! Gate 6 (bench/gate6): `--work-dir <new dir>` puts the store of a run in a fresh folder that the run makes (it
//! refuses one that exists, and deletes only that folder at the end), and `--out <file>` writes the result there in
//! place of `results/`. `--workload plain|long-texts|repeated-history` picks the generated texts apart from
//! `--pieces` (the engine option): see `Workload`.
use magpiedb::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fs, thread};

type R<T> = Result<T, Box<dyn std::error::Error>>;
const RSS_LIMIT: u64 = 2_800 << 20; // each process aborts above this; one heavy process at a time keeps the peak under 3 GB
const DISK_LIMIT: u64 = 4_500 << 20;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64
}
fn sleep_until(t: Instant) {
    let n = Instant::now();
    if t > n {
        thread::sleep(t - n);
    }
}
fn mb(b: u64) -> f64 {
    (b as f64 / 1048576.0 * 10.0).round() / 10.0
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo).max(1)
    }
}
fn rng(seed: u64) -> Rng {
    Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1)
}

/// Memory held by this process (macOS phys_footprint: no file cache; Linux: RssAnon), not `ps` RSS.
#[cfg(not(target_os = "macos"))]
fn rss_now() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    status.lines().find_map(|l| l.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB")?.parse::<u64>().ok()).unwrap_or(0) * 1024
}
#[cfg(target_os = "macos")]
fn rss_now() -> u64 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    if rc == 0 { info.ri_phys_footprint } else { 0 }
}
/// Highest footprint of this process so far (kernel counter; Linux has none without the mapped files: the RSS).
#[cfg(not(target_os = "macos"))]
fn peak_foot() -> u64 {
    peak_rss()
}
#[cfg(target_os = "macos")]
fn peak_foot() -> u64 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    if rc == 0 { info.ri_lifetime_max_phys_footprint } else { 0 }
}
/// Store options for every command: durability and queue limit come from `--durability none|os|disk` and `--maxq-mb`.
fn base_opts() -> Options {
    let mut o = Options::default();
    o.durability = match std::env::var("STRESS_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    if let Some(m) = std::env::var("STRESS_MAXQ_MB").ok().and_then(|v| v.parse::<usize>().ok()) {
        o.max_queued_bytes = m << 20;
    }
    o.pieces = pieces();
    o
}
fn dur_name() -> String {
    format!("{:?}", base_opts().durability).to_lowercase()
}
fn peak_rss() -> u64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    if cfg!(target_os = "macos") { u.ru_maxrss as u64 } else { u.ru_maxrss as u64 * 1024 }
}
fn free_disk() -> u64 {
    free_disk_at(&root())
}
fn free_disk_at(p: &Path) -> u64 {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let p = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
    unsafe { libc::statvfs(p.as_ptr(), &mut s) };
    s.f_bavail as u64 * s.f_frsize as u64
}
/// Free + inactive + speculative memory (macOS vm_stat). 0 if unknown.
fn avail_ram() -> u64 {
    let o = Command::new("vm_stat").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let page: u64 = o.split("page size of ").nth(1).and_then(|s| s.split(' ').next()).and_then(|s| s.parse().ok()).unwrap_or(4096);
    let pages = |k: &str| -> u64 {
        o.lines().find(|l| l.starts_with(k)).and_then(|l| l.split(':').nth(1)).and_then(|v| v.trim().trim_end_matches('.').parse().ok()).unwrap_or(0)
    };
    (pages("Pages free") + pages("Pages inactive") + pages("Pages speculative")) * page
}
fn watchdog() {
    thread::spawn(|| loop {
        thread::sleep(Duration::from_millis(400));
        let r = rss_now();
        if r > RSS_LIMIT {
            eprintln!("WATCHDOG: pid {} RSS {} MB over limit, aborting", std::process::id(), r >> 20);
            unsafe { libc::_exit(3) };
        }
    });
}

fn stats(v: &mut Vec<u64>) -> Value {
    v.sort_unstable();
    let p = |q: f64| v.get(((v.len() as f64 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0) as f64 / 1000.0;
    json!({"n": v.len(), "p50_ms": p(0.5), "p99_ms": p(0.99), "max_ms": p(1.0)})
}

// ---------- synthetic spans ----------
const VOCAB: [&str; 48] = [
    "alpha", "beta", "gamma", "delta", "refund", "order", "customer", "invoice", "search", "query", "agent", "tool", "model", "token",
    "latency", "retry", "timeout", "cache", "index", "trace", "span", "user", "session", "error", "payment", "ticket", "email", "draft",
    "review", "summary", "plan", "step", "result", "input", "output", "prompt", "answer", "context", "memory", "policy", "route",
    "branch", "commit", "deploy", "build", "test", "fix", "release",
];
fn blocks() -> &'static Vec<String> {
    static B: OnceLock<Vec<String>> = OnceLock::new();
    B.get_or_init(|| {
        (0..16u64).map(|i| {
            let mut r = rng(100 + i);
            let mut s = String::with_capacity(65600);
            while s.len() < 65536 {
                s.push_str(VOCAB[r.next() as usize % VOCAB.len()]);
                s.push(' ');
            }
            s
        }).collect()
    })
}
/// About `len` bytes of text: "marker u<seq> ", then repeated random-word blocks, then `tail`. `u<seq>` is unique per span.
fn text(len: usize, seq: u64, tail: &str) -> String {
    let mut s = String::with_capacity(len + 64);
    s.push_str(&format!("marker u{seq} "));
    let b = &blocks()[(seq % 16) as usize];
    let mut off = (seq as usize * 7919) % b.len();
    while s.len() + tail.len() < len {
        let take = (len - tail.len() - s.len()).min(b.len() - off);
        s.push_str(&b[off..off + take]);
        off = 0;
    }
    s.push_str(tail);
    s
}
/// `--pieces` (ANU-72): the stores of this process open with `Options::pieces` (a repeated piece of a long text is
/// kept once, as a pointer), and the texts of `span` and `gen_span` are long enough to be cut into several pieces.
/// A child gets `--pieces` on its command line from its parent, so parent and children make the same texts.
fn pieces() -> bool {
    static PIECES: OnceLock<bool> = OnceLock::new();
    *PIECES.get_or_init(|| std::env::args().any(|a| a == "--pieces"))
}

/// The hidden W of `bigtrace --writer-bytes N` (gate 6, row F4), from the variable its parent set for it and its
/// children: a number of bytes above 0, or none (the constant W). Anything else stops the run.
fn writer_bytes() -> Option<usize> {
    match std::env::var("STRESS_WRITER_BYTES") {
        Err(std::env::VarError::NotPresent) => None,
        Ok(v) => match v.parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            _ => panic!("--writer-bytes must be a number of bytes above 0, not {v:?}"),
        },
        Err(e) => panic!("--writer-bytes: {e}"),
    }
}

/// `STRESS_PUSH_OUT=N` (ANU-72 step C): the stores of this process and of its children push the tables of their cached
/// traces out after every N batches, as a store with no room for them does, and load them again at the next text that
/// repeats. They cut every long text and pay for every load (`testing::CUT_ALL`): the few texts between two kills do not
/// pay for one. `crash` counts both in its children.
fn push_out() -> u64 {
    std::env::var("STRESS_PUSH_OUT").ok().map_or(0, |v| v.parse().expect("STRESS_PUSH_OUT: a number of batches"))
}

/// The texts a run generates, chosen apart from the engine option `--pieces` (gate 6: the same bytes with pieces off
/// and on). `--workload <name>`; without it a run keeps its old texts: `long-texts` when `--pieces` is given to
/// `crash`, `updates` or `soak` (and their children), `plain` otherwise, so an old command makes the same data.
///   plain             the texts of the runs before gate 6 without `--pieces` (F35 for `bigtrace`)
///   long-texts        the long texts that `--pieces` made before (`span` 8 times longer, `gen_span` texts cut in pieces)
///   repeated-history  each span also sends the history of its trace again (an agent that sends its whole message list):
///                     `span`: the texts of the earlier spans of its trace; `gen_span`: the last 3 messages of its trace;
///                     `big_span`: the message of its parent. Long repeats inside one trace and hour: pointers with pieces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Workload {
    Plain,
    LongTexts,
    RepeatedHistory,
}
impl Workload {
    fn name(self) -> &'static str {
        match self {
            Workload::Plain => "plain",
            Workload::LongTexts => "long-texts",
            Workload::RepeatedHistory => "repeated-history",
        }
    }
    fn parse(v: &str) -> Option<Workload> {
        [Workload::Plain, Workload::LongTexts, Workload::RepeatedHistory].into_iter().find(|w| w.name() == v)
    }
}
fn workload() -> Workload {
    static W: OnceLock<Workload> = OnceLock::new();
    *W.get_or_init(|| {
        let a: Vec<String> = std::env::args().collect();
        match sflag(&a, "--workload") {
            Some(v) => Workload::parse(v).unwrap_or_else(|| panic!("--workload {v}: unknown (plain, long-texts, repeated-history)")),
            // child-bigrebuild: the child of `bigtrace-work --rebuild` that opens its store with pieces (its `work_span`
            // keeps the long input of `gen_span`, so its pointer cases have something to point to).
            None if pieces() && matches!(a.get(1).map(String::as_str), Some("crash" | "upgrade-crash" | "child-crash" | "child-upgrade" | "child-bigrebuild" | "updates" | "soak")) => Workload::LongTexts,
            None => Workload::Plain,
        }
    })
}
/// The long texts that `--pieces` made before gate 6 (`Workload::LongTexts`).
fn long_texts() -> bool {
    workload() == Workload::LongTexts
}
/// The flags a child gets from its parent so that both make the same texts and open their stores the same way.
fn child_flags() -> Vec<String> {
    let mut v = vec!["--workload".to_string(), workload().name().to_string()];
    if pieces() {
        v.push("--pieces".into());
    }
    if sink() {
        v.push("--sink".into());
    }
    if let Some(old) = old_bin() {
        v.extend(["--old-bin".to_string(), old.display().to_string()]);
    }
    v
}

/// `crash --sink` (ANU-122): the child gives a copy of its write log to a log sink (`Options::log_sink`) that writes
/// each `keep` call as a log file into a second folder (`<store>/.log-copy`, so the run deletes it with the store).
/// The copy holds the whole run. After each kill the parent compares the records of the store's log with the copy
/// (byte for byte), then opens the store in one of two ways. Odd kills: the copy in place of the store's log
/// (`wal/`), opened with the strict log and the same sink (a machine that took over with only the copy; the open of
/// a restore can write the outcome of a delete, which the copy must get: D700, F181). Even kills (whose child had a
/// slow `keep`, so the kill comes while it waits): the normal open with a sink on the same copy, the local log as it
/// is (the review of H1: the copy must get every record that the local log has and the copy lacks). After every
/// kill: a restore from the first backup of the store (`.base`) and the copy alone must be the state of the store.
/// `upgrade-crash --old-bin <magpie-stress of an OLDER build>` (ANU-118 gate N): the writer of every kill is that
/// binary, which writes the older store format; this binary (a build with a newer format: the normal build
/// against a build of a release up to 0.4.0, or the test feature `test-next-format` against the normal build) upgrades the store in place, is killed in it, checks the store, and takes the upgrade back
/// (`undo`) so that the older build can write again. None: one build does everything.
fn old_bin() -> Option<PathBuf> {
    static OLD: OnceLock<Option<PathBuf>> = OnceLock::new();
    OLD.get_or_init(|| {
        let a: Vec<String> = std::env::args().collect();
        sflag(&a, "--old-bin").map(PathBuf::from)
    })
    .clone()
}

fn sink() -> bool {
    static SINK: OnceLock<bool> = OnceLock::new();
    *SINK.get_or_init(|| std::env::args().any(|a| a == "--sink"))
}

/// The folder of the write log of a store: in its store folder, or in the generation that its record names (a store
/// after an upgrade in place, ANU-118).
fn wal_of(store: &Path) -> PathBuf {
    magpiedb::internals::live_folder(store).unwrap_or_else(|_| store.to_path_buf()).join("wal")
}

/// The folder of the copy of the log of `crash --sink`.
fn sink_dir(store: &Path) -> PathBuf {
    store.join(".log-copy")
}

/// The copy of a store folder with no writer (files and folders, not the locks and not the folders whose names start
/// with a dot: the copy of the log and the backup of `crash --sink`).
fn copy_store_folder(from: &Path, to: &Path) -> R<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.contains("lock") {
            continue;
        }
        if e.path().is_dir() {
            copy_store_folder(&e.path(), &to.join(&name))?;
        } else {
            fs::copy(e.path(), to.join(&name))?;
        }
    }
    Ok(())
}

/// `crash --sink`: a restore from the first backup of the store and the copy of the log alone (`.restore`, then
/// deleted): the backup's folder with the copy's files as its log, opened with the strict log.
fn restore_from_copy(dir: &Path) -> R<Store> {
    let to = dir.join(".restore");
    let _ = fs::remove_dir_all(&to);
    copy_store_folder(&dir.join(".base"), &to)?;
    let wal = wal_of(&to);
    for e in fs::read_dir(&wal)?.flatten() {
        fs::remove_file(e.path())?;
    }
    for e in fs::read_dir(sink_dir(dir))?.flatten() {
        if e.path().extension().is_some_and(|x| x == "log") {
            fs::copy(e.path(), wal.join(e.file_name()))?;
        }
    }
    Ok(Store::open(&to, Options { strict_log: true, ..base_opts() })?)
}

/// The log sink of `crash --sink`: each call as a file `<first record as 20 digits>.log` (a temporary file, then a
/// rename: a file there is always whole, also after a kill). No flush to the disk: the test kills the process, and the
/// system keeps what it wrote (a power cut is not tested here). It refuses a call whose records do not go on from the
/// last one of this process (the store then fails, and the child stops: a failure of the run). With a `linger` it has
/// a rate limit (H7, ANU-128): `ready_at` says the end of the last call plus the linger, and the store waits for that
/// moment before it takes the records that wait (kills 0 and 1 of every 4: a kill then can come in such a wait).
struct DirSink {
    dir: PathBuf,
    next: Mutex<u64>,
    /// A wait in each `keep` (the even kills of `crash --sink`: the kill then comes while `keep` waits).
    slow: Duration,
    /// Zero: no rate limit (`ready_at` is the default, None).
    linger: Duration,
    /// The end of the last call (with a linger).
    last: Mutex<Option<Instant>>,
}

impl DirSink {
    fn new(dir: PathBuf, slow: Duration, linger: Duration) -> DirSink {
        DirSink { dir, next: Mutex::new(0), slow, linger, last: Mutex::new(None) }
    }
}

impl LogSink for DirSink {
    /// What the folder holds: the run of records from its first one (an error when they do not go on by 1).
    fn start(&self) -> std::io::Result<SinkHolds> {
        let mut last: Option<u64> = None;
        for (q, _) in log_records_of(&self.dir) {
            if last.is_some_and(|l| q != l + 1) {
                return Err(std::io::Error::other(format!("the copy has record {q} after {last:?}")));
            }
            last = Some(q);
        }
        *self.next.lock().unwrap() = last.map_or(u64::MAX, |l| l + 1); // u64::MAX: a new copy takes the first record
        Ok(last.map_or(SinkHolds::Nothing, SinkHolds::UpTo))
    }
    fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        thread::sleep(self.slow);
        let mut next = self.next.lock().unwrap();
        if (*next != u64::MAX && first != *next) || last + 1 - first != records.len() as u64 || records.iter().enumerate().any(|(i, r)| r.seq() != first + i as u64) {
            return Err(std::io::Error::other(format!("keep({first}, {last}) of {} records; the next record is {}", records.len(), *next)));
        }
        let tmp = self.dir.join(format!("{first:020}.tmp"));
        let mut f = fs::File::create(&tmp)?;
        for b in records.blocks() {
            f.write_all(b)?;
        }
        drop(f);
        fs::rename(&tmp, self.dir.join(format!("{first:020}.log")))?;
        *next = last + 1;
        if !self.linger.is_zero() {
            *self.last.lock().unwrap() = Some(Instant::now());
        }
        Ok(())
    }
    fn ready_at(&self) -> Option<Instant> {
        match self.linger.is_zero() {
            true => None,
            false => self.last.lock().unwrap().map(|l| l + self.linger),
        }
    }
}

/// The whole records of the log files (`*.log`, in name order) of a folder: (number, bytes).
fn log_records_of(dir: &Path) -> Vec<(u64, Vec<u8>)> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect()).unwrap_or_default();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let Ok(bytes) = fs::read(&f) else { continue };
        let mut at = 0;
        while at + 16 <= bytes.len() {
            let end = at + 16 + u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            if end > bytes.len() {
                break;
            }
            out.push((u64::from_le_bytes(bytes[at + 8..at + 16].try_into().unwrap()), bytes[at..end].to_vec()));
            at = end;
        }
    }
    out
}
/// The message `j` of a history: a text of `len` bytes made of `VOCAB` with no word `marker` (`long`).
/// Without its first word (`u<j>`, a word that is unique to span `j` in `span`), so a history adds no such word.
fn history_msg(len: usize, j: u64) -> String {
    let m = long(len, j % 1_000_000, "");
    let mut m = m.split_once(' ').map_or(m.clone(), |x| x.1.to_string());
    m.push('\n');
    m
}

/// `text` without the word `marker` at its start: the model counts that word (one for each span of `span`).
fn long(len: usize, seq: u64, tail: &str) -> String {
    text(len, seq, tail).split_off("marker ".len())
}

/// Span `seq`: 5 spans per trace (t<seq/5>); the first is the root. Input tokens: 100 on the two model spans.
fn span(seq: u64, bytes: usize, tail: &str) -> Span {
    let bytes = if long_texts() { bytes * 8 } else { bytes };
    let (t, k) = (seq / 5, seq % 5);
    let kinds = ["agent_run", "model_generation", "tool_call", "model_generation", "tool_call"];
    let mut s = Span::new(format!("t{t}"), format!("s{seq}"), kinds[k as usize], 1_700_000_000_000 + seq as i64);
    if k > 0 {
        s.parent_span_id = Some(format!("s{}", seq - k));
    }
    s.name = format!("step{k}");
    s.ended_at = Some(s.started_at + 10);
    s.user_id = Some(format!("user{}", t % 100));
    s.session_id = Some(format!("sess{}", t % 1000));
    if k == 1 || k == 3 {
        s.model = Some("gpt-x".into());
        s.input_tokens = 100;
        s.output_tokens = 50;
        s.cost = Some(0.001);
    }
    if k == 4 && t % 7 == 0 {
        s.error = Some("boom".into());
    }
    s.input = text(bytes, seq, tail);
    if workload() == Workload::RepeatedHistory {
        // The texts of the earlier spans of the trace again, before its own (at least 2 KB each: they repeat as pieces).
        let mut h: String = (t * 5..seq).map(|j| history_msg(bytes.max(2048), j)).collect();
        h.push_str(&s.input);
        s.input = h;
    }
    s.output = "answer alpha beta".into();
    s
}

fn words(t: &str) -> Filter {
    Filter { text: Some(Text::words(t)), ..Default::default() }
}

/// Invariants that must hold for any store built from `span()` batches that are multiples of 5.
fn consistency(st: &Store, r: &mut Rng) -> (Vec<String>, Vec<String>) {
    let (mut f, mut notes) = (vec![], vec![]);
    let n = st.span_count();
    if n % 5 != 0 {
        f.push(format!("span_count {n} is not a multiple of 5: part of a batch is visible"));
    }
    match st.count(&words("marker")) {
        Ok(c) if c == n => {}
        x => f.push(format!("count(marker)={x:?} != span_count {n}")),
    }
    match st.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens]) {
        Ok(g) => {
            let (c, s) = g.first().map(|r| (r.count, r.sums[0])).unwrap_or((0, 0));
            if c != n || s != 200 * (n / 5) {
                f.push(format!("aggregate(All) count {c} sum {s}, expected {n} / {}", 200 * (n / 5)));
            }
        }
        Err(e) => f.push(format!("aggregate(All): {e}")),
    }
    match st.find_traces(&TraceQuery { limit: 5, ..Default::default() }) {
        Ok(t) if t.count == n / 5 => {}
        x => f.push(format!("find_traces count {:?} != {}", x.map(|t| t.count), n / 5)),
    }
    if st.trace_count() != n / 5 {
        f.push(format!("trace_count {} != {} distinct traces written", st.trace_count(), n / 5));
    }
    if n >= 5 {
        // the summary of a trace equals what get_trace of the same trace says
        for t in [n / 5 - 1, r.range(0, n / 5), r.range(0, n / 5), 0] {
            if let Some(m) = check_summary(st, &format!("t{t}")) {
                f.push(m);
            }
        }
        for t in [n / 5 - 1, r.range(0, n / 5), 0] {
            match st.get_trace(&format!("t{t}")) {
                Ok(v) if v.len() == 5 => {}
                x => f.push(format!("get_trace(t{t}) = {:?} spans, expected 5", x.map(|v| v.len()))),
            }
        }
        for u in [0, n - 1] {
            match st.count(&words(&format!("u{u}"))) {
                Ok(1) => {}
                x => f.push(format!("count(u{u}) = {x:?}, expected 1 (lost or duplicated span)")),
            }
        }
    }
    if matches!(st.get_trace(&format!("t{}", n / 5)), Ok(v) if !v.is_empty()) {
        f.push("trace beyond the last one exists".into());
    }
    if n / 5 <= 200_000 {
        match st.aggregate(&Filter::default(), GroupBy::Field(StrField::TraceId), &[]) {
            Ok(g) => {
                if g.len() as u64 != n / 5 || g.iter().any(|x| x.count != 5) {
                    f.push(format!("group by trace_id: {} groups, expected {} with 5 spans each", g.len(), n / 5));
                }
            }
            Err(e) => notes.push(format!("aggregate by trace_id over {} groups failed: {e}", n / 5)),
        }
    }
    (f, notes)
}

// ---------- shared reader load ----------
#[derive(Default)]
struct Shared {
    lat: Mutex<Vec<(u8, u64)>>,
    errs: AtomicU64,
    nonmono: AtomicU64,
    first_err: Mutex<String>,
}
impl Shared {
    fn err(&self, m: String) {
        if self.errs.fetch_add(1, Relaxed) == 0 {
            *self.first_err.lock().unwrap() = m;
        }
    }
}
fn reader_loop(st: &Store, stop: &AtomicBool, sh: &Shared, seed: u64) {
    let mut r = rng(seed);
    let (mut last_n, mut last_c, mut i) = (0u64, 0u64, 0u32);
    while !stop.load(Relaxed) {
        let n0 = st.span_count();
        if n0 < last_n {
            sh.nonmono.fetch_add(1, Relaxed);
            sh.err(format!("span_count went down {last_n} -> {n0}"));
        }
        last_n = n0;
        let kind = (i % 5) as u8;
        i += 1;
        let t = Instant::now();
        let res: Result<(), String> = match kind {
            0 => st.count(&words("marker")).map_err(|e| e.to_string()).and_then(|c| {
                if c < last_c {
                    sh.nonmono.fetch_add(1, Relaxed);
                    return Err(format!("count(marker) went down {last_c} -> {c}"));
                }
                last_c = c;
                Ok(())
            }),
            1 => st.find_traces(&TraceQuery {
                any_span: vec![Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() }],
                limit: 20,
                ..Default::default()
            }).map(|_| ()).map_err(|e| e.to_string()),
            2 => st.aggregate(&Filter::default(), GroupBy::Field(StrField::Model), &[Metric::TotalTokens]).map(|_| ()).map_err(|e| e.to_string()),
            3 if n0 >= 5 => {
                let id = format!("t{}", r.range(0, n0 / 5));
                match st.get_trace(&id) {
                    Ok(v) if v.len() == 5 => Ok(()),
                    x => Err(format!("get_trace({id}) = {:?} spans, expected 5", x.map(|v| v.len()))),
                }
            }
            4 if n0 >= 10 => match st.search(&words("marker"), Sort::Newest, 10) {
                Ok(v) if v.len() == 10 => Ok(()),
                x => Err(format!("search returned {:?} hits, expected 10", x.map(|v| v.len()))),
            },
            _ => Ok(()),
        };
        let us = t.elapsed().as_micros() as u64;
        match res {
            Ok(()) => sh.lat.lock().unwrap().push((kind, us)),
            Err(e) => sh.err(e),
        }
        thread::sleep(Duration::from_millis(5));
    }
}

// ---------- child processes ----------
fn exe() -> PathBuf {
    std::env::current_exe().unwrap()
}
/// Runs this binary with `args`, returns the last JSON line it printed and its exit code.
fn run_child(args: &[String]) -> (Value, i32) {
    let o = Command::new(exe()).args(args).stderr(Stdio::inherit()).output().expect("spawn child");
    let line = String::from_utf8_lossy(&o.stdout).lines().rev().find(|l| l.starts_with('{')).map(str::to_owned).unwrap_or_default();
    (serde_json::from_str(&line).unwrap_or(Value::Null), o.status.code().unwrap_or(-1))
}
fn s(x: impl ToString) -> String {
    x.to_string()
}

fn flag(a: &[String], name: &str, default: u64) -> u64 {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// What the writer of a store did in this process (ANU-72, docs/DESIGN-PIECES.md 4.3): the counts of the pointer
/// writer and of the rebuilds, by name. Counts, not times.
fn writer_counts(st: &Store) -> Value {
    let named = |names: &[&str], values: &[u64]| -> Value { names.iter().zip(values).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>().into() };
    json!({"pieces": named(&testing::PIECE_NAMES, &testing::piece_counts(st)), "rebuilds": named(&testing::REBUILD_NAMES, &testing::rebuild_counts(st))})
}

fn finish(name: &str, mut v: Value, dir: &Path) -> ! {
    let _ = fs::remove_dir_all(dir); // `fresh` made it (with `--work-dir`: that new folder, and only it)
    v["name"] = name.into();
    v["peak_rss_mb_parent"] = mb(peak_rss()).into();
    v["peak_footprint_mb_parent"] = mb(peak_foot()).into();
    v["durability"] = dur_name().into();
    v["workload"] = workload().name().into();
    v["texts_from_earlier_in_the_parent"] = json!(testing::texts_from_earlier()); // an open after a kill writes the log again
    let line = serde_json::to_string(&v).unwrap();
    let file = match out_file() {
        Some(f) => f,
        None => {
            let out = root().join("../results");
            let _ = fs::create_dir_all(&out);
            out.join(format!("stress-{name}.json"))
        }
    };
    if let Err(e) = fs::write(&file, serde_json::to_string_pretty(&v).unwrap()) {
        eprintln!("cannot write {}: {e}", file.display());
        std::process::exit(1);
    }
    println!("{line}");
    std::process::exit(if v["pass"] == true { 0 } else { 1 });
}

/// `--out <file>` (gate 6): the result file of this run, in place of `results/stress-<name>.json`.
fn out_file() -> Option<PathBuf> {
    let a: Vec<String> = std::env::args().collect();
    sflag(&a, "--out").map(PathBuf::from)
}
/// `--work-dir <dir>` (gate 6): the folder of this run's store. It must not exist: the run makes it, and `finish`
/// deletes it (and only it). Without the flag: `stress/work/<name>`, as before.
fn work_dir() -> Option<PathBuf> {
    let a: Vec<String> = std::env::args().collect();
    sflag(&a, "--work-dir").map(PathBuf::from)
}

fn fresh(name: &str) -> R<PathBuf> {
    if let Some(d) = work_dir() {
        let parent = d.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("--work-dir needs a path with a parent folder")?;
        if free_disk_at(parent) < 20 << 30 {
            return Err("less than 20 GB free disk, refusing to run".into());
        }
        // create_dir, not create_dir_all: it fails when the folder exists, so a run never takes over (or later
        // deletes) a folder it did not make.
        fs::create_dir(&d).map_err(|e| format!("--work-dir {}: {e} (it must be a new folder in a folder that exists)", d.display()))?;
        return Ok(d);
    }
    if free_disk() < 20 << 30 {
        return Err("less than 20 GB free disk, refusing to run".into());
    }
    let d = root().join("work").join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d)?;
    Ok(d)
}

fn has(a: &[String], name: &str) -> bool {
    a.iter().any(|x| x == name)
}
fn sflag<'a>(a: &'a [String], name: &str) -> Option<&'a str> {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).map(String::as_str)
}
fn mix(a: u64, b: u64) -> u64 {
    let mut x = a.wrapping_mul(0x9E3779B97F4A7C15) ^ b.wrapping_mul(0xC2B2AE3D27D4EB4F);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^ (x >> 32)
}

/// Limits of a bulk load (bulk.rs of the engine, ANU-131) so small that the few spans of this tool make groups, from a
/// seed. The model test has the same choices (`crates/core/tests/model.rs`, `groups`).
fn groups(seed: u64) -> testing::BulkLimits {
    let mut r = rng(seed);
    testing::BulkLimits {
        workers: r.range(1, 5) as usize,
        text_bytes: [1, 2_000, 30_000][r.range(0, 3) as usize],
        held_bytes: [20_000, 1 << 30][r.range(0, 2) as usize],
        heap_bytes: [1 << 20, 256 << 20][r.range(0, 2) as usize],
        start_bytes: [0, 0, 20_000][r.range(0, 3) as usize],
        commit_text: [100_000, 1 << 40][r.range(0, 2) as usize],
        commit_facts: 1 << 40,
        pieces_bytes: 0,
        commit_log: 1 << 40,
        max_wait_ms: [100, 400, 2_000][r.range(0, 3) as usize],
        slow_ms: r.range(0, 3) * 5,
        fail_group: 0,
    }
}

// ---------- spans that are written twice (start and end version), deterministic from (trace, index, ended) ----------
/// Span `i` of trace `{p}{t}`: i = 0 is the root. The start version has no end, no output, no tokens.
fn gen_span(p: &str, t: u64, i: u32, ended: bool) -> Span {
    let h = mix(t, i as u64);
    let kind = if i == 0 { "agent_run" } else if h & 1 == 0 { "tool_call" } else { "model_generation" };
    let start = 1_700_000_000_000 + (t as i64) * 1000 + i as i64;
    let mut s = Span::new(format!("{p}{t}"), if i == 0 { "root".to_string() } else { format!("s{i}") }, kind, start);
    if i > 0 {
        s.parent_span_id = Some("root".into());
    }
    s.name = if i == 0 { "agent".into() } else { format!("step{}", h % 7) };
    s.user_id = Some(format!("user{}", t % 100));
    s.session_id = Some(format!("sess{}", t % 1000));
    if kind == "model_generation" {
        s.model = Some("gpt-x".into());
    }
    s.input = format!("start of span {i} in trace {t} alpha beta");
    if workload() == Workload::RepeatedHistory && p != "big" {
        // The last 3 messages of the trace again (an agent that sends its message list), then its own text.
        // Not for "big" (`big_span` and `work_span` set their own input).
        let mut hist: String = (i.saturating_sub(3)..i).map(|j| history_msg(1500 + (mix(t, j as u64) % 1000) as usize, mix(t, j as u64))).collect();
        hist.push_str(&s.input);
        s.input = hist;
    }
    if long_texts() && h % 3 > 0 {
        // long: the start version and the end version of a span both bring a text that is cut
        s.input = long(300 + (h % 5000) as usize, h, &s.input);
    }
    if ended {
        s.ended_at = Some(start + 1 + ((h >> 8) % 5000) as i64);
        s.output = format!("result {h} gamma");
        if long_texts() && h % 5 > 1 {
            s.output = long(300 + ((h >> 4) % 4000) as usize, h >> 4, &format!("{} ...\n", s.output));
        }
        s.input_tokens = (h >> 16) % 500;
        s.output_tokens = (h >> 24) % 200;
        s.cost = Some((((h >> 32) % 1000) * 1000) as f64 / 1e9); // whole nano-dollars: the store rounds to them
        // The usage fields, only on the end version: the upsert that ends a span must bring them into every sum.
        // Parts of the tokens (never more than the whole) and of the cost (whole nano-dollars that add up to it).
        match (h >> 44) % 3 {
            0 => s.cache_read_tokens = s.input_tokens / 4,
            1 => (s.cache_read_tokens, s.cache_write_tokens) = (s.input_tokens / 2, s.input_tokens / 8),
            _ => {}
        }
        if (h >> 46) % 2 == 0 {
            s.reasoning_tokens = s.output_tokens / 2;
        }
        if kind == "model_generation" {
            s.time_to_first_token_ms = Some((h >> 48) % 700);
            let input = ((h >> 32) % 1000) * 400;
            (s.input_cost, s.output_cost) = (Some(input as f64 / 1e9), Some((((h >> 32) % 1000) * 1000 - input) as f64 / 1e9));
        }
        if i > 0 && (h >> 40) % 11 == 0 {
            s.error = Some("boom".into());
        }
    }
    // The traces of the crash test (`c`, and `r` for the drops): texts that the previews in the summaries must
    // follow (ANU-71). One root in three has no text, so another span gives the previews of its trace, and a
    // drop or an end version changes which. One text in five is longer than a summary keeps, with characters of
    // 2, 3 and 4 bytes at the cut.
    if p == "c" || p == "r" {
        let long = |text: &str| -> String {
            let mut out: Vec<char> = text.chars().collect();
            out.resize(KEPT_PREVIEW_CHARS - 2, 'x');
            out.into_iter().chain("é🦜漢ü tail".chars()).collect()
        };
        if i == 0 && t % 3 == 0 {
            (s.input, s.output) = (String::new(), String::new());
        } else {
            if h % 5 == 0 {
                s.input = long(&s.input);
            }
            if ended && (h >> 3) % 5 == 0 {
                s.output = long(&s.output);
            }
        }
    }
    s
}
const HOUR: i64 = 3_600_000;
/// Start of the retention traces `r<k>`: long before every other trace of the crash test, so a drop takes only them.
const RET_BASE: i64 = 100_000 * HOUR;
/// Trace `r<k>` has an hour of its own: its root and one span in hour k, one span in hour k + 1. So a drop at an hour
/// line cuts one of these traces in two. Three traces in a row share a session.
fn ret_spans(k: u64) -> Vec<Span> {
    let at = [10, HOUR / 2, HOUR + 5];
    (0..3u32)
        .map(|i| {
            let mut s = gen_span("r", k, i, true);
            let len = s.ended_at.unwrap() - s.started_at;
            s.started_at = RET_BASE + k as i64 * HOUR + at[i as usize];
            s.ended_at = Some(s.started_at + len);
            s.session_id = Some(format!("rsess{}", k / 3));
            s
        })
        .collect()
}
fn gen_score(t: u64, p: &str, v: f64) -> Score {
    let mut s = Score::new(format!("{p}{t}"), "quality", v, 1_700_100_000_000 + t as i64);
    s.source = Some("eval".into());
    s
}

/// The trace summary that the spans of a trace must give (as get_trace returns them: sorted by start, span id).
/// The six sums of the usage fields of a span: cache read, cache write and reasoning tokens, input cost and output
/// cost (nano-dollars), time to first token (0: none).
fn usage(s: &Span) -> [u64; 6] {
    let nanos = |c: Option<f64>| c.map_or(0, |c| (c * 1e9).round() as u64);
    [s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, nanos(s.input_cost), nanos(s.output_cost), s.time_to_first_token_ms.unwrap_or(0)]
}
const USAGE: [Metric; 6] =
    [Metric::CacheReadTokens, Metric::CacheWriteTokens, Metric::ReasoningTokens, Metric::InputCostNanos, Metric::OutputCostNanos, Metric::TimeToFirstTokenMs];

/// The copy order (magpiedb trace.rs `fact_cmp`, D140): of copies of one span id on one key (`write` twice), a pick
/// takes the least by the fact part, then by the first `KEPT_PREVIEW_CHARS` characters of the input and the output.
/// (The store then compares the line of `export`; copies equal in all this give the same summary.)
fn copy_cmp(a: &Span, b: &Span) -> std::cmp::Ordering {
    let nanos = |c: Option<f64>| c.map_or(0, |c| (c * 1e9).round() as u64);
    let fact = |s: &Span| {
        let name = (!s.name.is_empty()).then(|| s.name.clone());
        let text = (s.parent_span_id.is_none(), s.kind.clone(), name, s.model.clone(), s.user_id.clone(), s.session_id.clone(), s.service.clone(), s.environment.clone(), s.has_error(), s.ended_at);
        let parts = [s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, nanos(s.input_cost), nanos(s.output_cost)];
        (text, (s.input_tokens, s.output_tokens, nanos(s.cost), parts, s.time_to_first_token_ms, !s.input.is_empty(), !s.output.is_empty()))
    };
    let kept = |s: &Span| -> (String, String) { (s.input.chars().take(KEPT_PREVIEW_CHARS).collect(), s.output.chars().take(KEPT_PREVIEW_CHARS).collect()) };
    fact(a).cmp(&fact(b)).then_with(|| kept(a).cmp(&kept(b)))
}

/// The least by (start, span id), then by the copy order.
fn earliest<'a>(sp: impl Iterator<Item = &'a Span>) -> Option<&'a Span> {
    sp.min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)))
}

fn expect_ref(id: &str, sp: &[Span]) -> TraceRef {
    let started_at = sp.iter().map(|s| s.started_at).min().unwrap();
    let sum = |i: usize| sp.iter().map(|s| usage(s)[i]).sum::<u64>();
    let root = earliest(sp.iter().filter(|s| s.parent_span_id.is_none())).or_else(|| earliest(sp.iter())).unwrap();
    let first = |f: &dyn Fn(&Span) -> Option<String>| f(root).or_else(|| earliest(sp.iter().filter(|s| f(s).is_some())).and_then(|s| f(s)));
    TraceRef {
        trace_id: id.into(),
        root_span_id: root.span_id.clone(),
        started_at: sp.iter().map(|s| s.started_at).min().unwrap(),
        ended_at: sp.iter().filter_map(|s| s.ended_at).max(),
        name: (!root.name.is_empty()).then(|| root.name.clone()),
        user_id: first(&|s| s.user_id.clone()),
        session_id: first(&|s| s.session_id.clone()),
        span_count: sp.len() as u64,
        error_count: sp.iter().filter(|s| s.has_error()).count() as u64,
        input_tokens: sp.iter().map(|s| s.input_tokens).sum(),
        output_tokens: sp.iter().map(|s| s.output_tokens).sum(),
        cost_nanos: sp.iter().filter_map(|s| s.cost).map(|c| (c * 1e9).round() as u64).sum(),
        cache_read_tokens: sum(0),
        cache_write_tokens: sum(1),
        reasoning_tokens: sum(2),
        input_cost_nanos: sum(3),
        output_cost_nanos: sum(4),
        // the earliest first token of a span, from the start of the trace
        time_to_first_token_ms: sp.iter().filter_map(|s| Some(s.started_at as u64 + s.time_to_first_token_ms?)).min().map(|t| t - started_at as u64),
        input_preview: None,
        output_preview: None,
        step_spans: None,
        step_branch: None,
    }
}
/// The first `n` characters of the input and of the output of a trace (the rule of magpiedb trace.rs `Running`): the
/// root's input and output; a root with no input gives the input of the earliest span that has one; a root with
/// no output gives the output of the span that ended last among those that have one (ties: earlier start, then
/// smaller span id; of copies, the least by the copy order).
fn expect_texts(sp: &[Span], n: usize) -> (String, String) {
    let cut = |s: &str| s.chars().take(n).collect::<String>();
    let root = earliest(sp.iter().filter(|s| s.parent_span_id.is_none())).or_else(|| earliest(sp.iter())).unwrap();
    let first = earliest(sp.iter().filter(|s| !s.input.is_empty()));
    let last = sp
        .iter()
        .filter(|s| s.ended_at.is_some() && !s.output.is_empty())
        .min_by(|a, b| b.ended_at.cmp(&a.ended_at).then(a.started_at.cmp(&b.started_at)).then(a.span_id.cmp(&b.span_id)).then_with(|| copy_cmp(a, b)));
    let input = if root.input.is_empty() { first.map_or("", |s| &s.input) } else { &root.input };
    let output = if root.output.is_empty() { last.map_or("", |s| &s.output) } else { &root.output };
    (cut(input), cut(output))
}
/// The summary with the previews that a summary keeps: what `find_traces` gives with `preview_chars: KEPT_PREVIEW_CHARS`.
fn expect_row(id: &str, sp: &[Span]) -> TraceRef {
    let (input, output) = expect_texts(sp, KEPT_PREVIEW_CHARS);
    TraceRef { input_preview: Some(input), output_preview: Some(output), ..expect_ref(id, sp) }
}
/// The session rows that these traces must give (magpiedb session.rs rules), oldest first (start, session id).
fn expect_sessions(traces: &std::collections::HashMap<String, Vec<Span>>) -> Vec<SessionRef> {
    let mut by: std::collections::BTreeMap<String, Vec<(TraceRef, &[Span])>> = Default::default();
    for (id, sp) in traces {
        let t = expect_ref(id, sp);
        if let Some(s) = t.session_id.clone() {
            by.entry(s).or_default().push((t, sp));
        }
    }
    let texts = |(_, sp): &(TraceRef, &[Span])| expect_texts(sp, SESSION_PREVIEW_CHARS);
    let mut out: Vec<SessionRef> = by
        .into_iter()
        .map(|(id, mut v)| {
            v.sort_by(|a, b| (a.0.started_at, &a.0.trace_id).cmp(&(b.0.started_at, &b.0.trace_id)));
            let last = v.iter().min_by(|a, b| b.0.started_at.cmp(&a.0.started_at).then(a.0.trace_id.cmp(&b.0.trace_id))).unwrap();
            let sum = |f: &dyn Fn(&TraceRef) -> u64| v.iter().map(|x| f(&x.0)).sum();
            SessionRef {
                session_id: id,
                user_id: v.iter().find_map(|x| x.0.user_id.clone()),
                started_at: v[0].0.started_at,
                ended_at: v.iter().filter_map(|x| x.0.ended_at).max(),
                trace_count: v.len() as u64,
                span_count: sum(&|t| t.span_count),
                error_count: sum(&|t| t.error_count),
                input_tokens: sum(&|t| t.input_tokens),
                output_tokens: sum(&|t| t.output_tokens),
                cost_nanos: sum(&|t| t.cost_nanos),
                cache_read_tokens: sum(&|t| t.cache_read_tokens),
                cache_write_tokens: sum(&|t| t.cache_write_tokens),
                reasoning_tokens: sum(&|t| t.reasoning_tokens),
                input_cost_nanos: sum(&|t| t.input_cost_nanos),
                output_cost_nanos: sum(&|t| t.output_cost_nanos),
                first_trace_id: v[0].0.trace_id.clone(),
                last_trace_id: last.0.trace_id.clone(),
                first_input: texts(&v[0]).0,
                last_output: texts(last).1,
            }
        })
        .collect();
    out.sort_by(|a, b| (a.started_at, &a.session_id).cmp(&(b.started_at, &b.session_id)));
    out
}

/// Every session row equals the one the expected traces give.
fn check_sessions(st: &Store, traces: &std::collections::HashMap<String, Vec<Span>>) -> Option<String> {
    let want = expect_sessions(traces);
    match st.find_sessions(&SessionQuery { sort: Sort::Oldest, limit: want.len() + 10, ..Default::default() }) {
        Ok(l) if l.count == want.len() as u64 && l.sessions == want => None,
        Ok(l) => {
            let d = l.sessions.iter().zip(&want).find(|(a, b)| a != b);
            Some(format!("sessions: {} rows (count {}), expected {}; first difference: {d:?}", l.sessions.len(), l.count, want.len()))
        }
        Err(e) => Some(format!("find_sessions: {e}")),
    }
}

fn one_ref(st: &Store, id: &str) -> Result<(u64, Option<TraceRef>), String> {
    let l = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some(id.into()), ..Default::default() }, limit: 2, ..Default::default() })
        .map_err(|e| e.to_string())?;
    Ok((l.count, l.traces.into_iter().next()))
}
/// The row of one trace, with the previews that its summary keeps.
fn one_row(st: &Store, id: &str) -> Result<(u64, Option<TraceRef>), String> {
    let l = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some(id.into()), ..Default::default() }, limit: 2, preview_chars: Some(KEPT_PREVIEW_CHARS), ..Default::default() })
        .map_err(|e| e.to_string())?;
    Ok((l.count, l.traces.into_iter().next()))
}
/// find_traces(trace_id) must equal the summary computed from get_trace of the same trace.
fn check_summary(st: &Store, id: &str) -> Option<String> {
    let sp = match st.get_trace(id) {
        Ok(v) if !v.is_empty() => v,
        x => return Some(format!("get_trace({id}) = {:?}", x.map(|v| v.len()))),
    };
    let want = expect_row(id, &sp);
    match one_row(st, id) {
        Ok((1, Some(got))) if got == want => None,
        Ok((c, got)) => Some(format!("summary of {id}: count {c}, got {got:?}, from spans {want:?}")),
        Err(e) => Some(format!("find_traces({id}): {e}")),
    }
}

/// What one trace must look like.
struct Exp {
    spans: Vec<Span>,
    scores: Vec<Score>,
}
fn sort_scores(v: &mut [Score]) {
    v.sort_by(|a, b| (a.at, &a.name, &a.span_id, &a.source, &a.author_id, &a.eval_id).cmp(&(b.at, &b.name, &b.span_id, &b.source, &b.author_id, &b.eval_id)));
}
/// A yes/no score on a session (ANU-45), by an author or of one run of an eval.
fn session_score(session: String, value: bool, at: i64, author: Option<&str>, eval: Option<String>) -> Score {
    Score { score_type: Some(ScoreType::Boolean), author_id: author.map(Into::into), eval_id: eval, ..Score::on_session(session, "resolved", f64::from(u8::from(value)), at) }
}
/// Exact comparison of the whole store with the expected state. Counts, every trace summary (one list query),
/// and, for up to `deep_max` traces, spans, scores and the single-trace summary. `gone` traces must not exist.
fn verify(st: &Store, ids: &[String], expect: &(dyn Fn(usize) -> Exp + Sync), total_spans: u64, gone: &[String], deep_max: usize) -> Vec<String> {
    let mut f = vec![];
    if st.trace_count() != ids.len() as u64 {
        f.push(format!("trace_count {} != {} traces written", st.trace_count(), ids.len()));
    }
    if st.span_count() != total_spans {
        f.push(format!("span_count {} != {total_spans} distinct spans written (duplicate or lost versions)", st.span_count()));
    }
    // Every summary with its previews: the list reads them from the summaries, and no stored span.
    let read = testing::PREVIEW_READS.get()[0];
    let list = match st.find_traces(&TraceQuery { limit: ids.len() + 10, preview_chars: Some(KEPT_PREVIEW_CHARS), ..Default::default() }) {
        Ok(l) => l,
        Err(e) => {
            f.push(format!("find_traces(all): {e}"));
            return f;
        }
    };
    if list.count != ids.len() as u64 || list.traces.len() != ids.len() {
        f.push(format!("find_traces(all): count {} returned {}, expected {}", list.count, list.traces.len(), ids.len()));
    }
    if testing::PREVIEW_READS.get()[0] != read {
        f.push(format!("find_traces(all) with previews read {} stored spans", testing::PREVIEW_READS.get()[0] - read));
    }
    let map: std::collections::HashMap<&str, &TraceRef> = list.traces.iter().map(|t| (t.trace_id.as_str(), t)).collect();
    let step = (ids.len() / deep_max.max(1)).max(1);
    let (fails, nfail) = (Mutex::new(Vec::<String>::new()), AtomicU64::new(0));
    let bad = |m: String| {
        if nfail.fetch_add(1, Relaxed) < 8 {
            fails.lock().unwrap().push(m);
        }
    };
    let chunk = ids.len().div_ceil(4).max(1);
    thread::scope(|sc| {
        for (c, part) in ids.chunks(chunk).enumerate() {
            let (map, bad) = (&map, &bad);
            sc.spawn(move || {
                for (k, id) in part.iter().enumerate() {
                    let i = c * chunk + k;
                    let e = expect(i);
                    let want = expect_row(id, &e.spans);
                    match map.get(id.as_str()) {
                        None => bad(format!("summary of {id} missing from find_traces(all)")),
                        Some(got) if **got != want => bad(format!("summary of {id}: got {got:?} expected {want:?}")),
                        _ => {}
                    }
                    if i % step != 0 {
                        continue;
                    }
                    match st.get_trace(id) {
                        Ok(v) if v == e.spans => {}
                        Ok(v) => {
                            let d = v.iter().zip(&e.spans).find(|(x, y)| x != y);
                            bad(format!("spans of {id}: {} stored, {} expected; first difference: {d:?}", v.len(), e.spans.len()))
                        }
                        Err(x) => bad(format!("get_trace({id}): {x}")),
                    }
                    match st.get_scores(id) {
                        Ok(v) if v == e.scores => {}
                        x => bad(format!("scores of {id}: {x:?}, expected {:?}", e.scores)),
                    }
                    match one_row(st, id) {
                        Ok((1, Some(got))) if got == want => {}
                        x => bad(format!("find_traces(trace_id={id}): {x:?}, expected {want:?}")),
                    }
                }
            });
        }
    });
    for id in gone {
        let (c, _) = one_ref(st, id).unwrap_or((u64::MAX, None));
        if c != 0 || st.get_trace(id).map(|v| !v.is_empty()).unwrap_or(true) || st.get_scores(id).map(|v| !v.is_empty()).unwrap_or(true) {
            bad(format!("deleted trace {id} still has data"));
        }
    }
    f.extend(fails.into_inner().unwrap());
    if nfail.load(Relaxed) > 8 {
        f.push(format!("... {} trace mismatches in total", nfail.load(Relaxed)));
    }
    f
}

// ---------- 1. crash ----------
#[derive(Clone)]
enum Op {
    Write(Vec<Span>),
    Upsert(Vec<Span>),
    Scores(Vec<Score>),
    Delete(String),
    /// `drop_before` with this cutoff.
    Drop(i64),
    /// `delete_traces`: whole traces by user, by session, by id list or by filter.
    DeleteTraces(DeleteTraces),
    /// `purge_deleted`: changes no answer.
    Purge,
    /// `delete_traces` by a filter that the word limit of `contains` refuses (D322): the call gives the error and
    /// changes nothing. No open after a kill may run it, or stop by it.
    Refused(DeleteTraces),
}
/// D322: a trace of one span whose input has 17,000 different words that end in `x`, then the word `stop`. Every
/// segment that holds such a span is over the word limit of `too_wide`. Its time is above every drop. No word of
/// it is `marker` (the model counts that word).
fn wide_span(k: u64) -> Span {
    let mut s = Span::new(format!("w{k}"), "s0", "model_generation", 1_700_200_000_000 + k as i64);
    s.ended_at = Some(s.started_at + 10);
    s.user_id = Some(format!("wide{}", k % 3));
    s.input = (0..17_000).map(|i| format!("wide{i}x ")).collect::<String>() + "stop";
    s.output = "answer alpha beta".into();
    s
}
/// A delete by a filter of two short pieces, a word that ends in `x` and then a word that starts with `stop`: it
/// names the traces of `wide_span`, and the word limit refuses it while a segment holds one of them.
fn too_wide() -> DeleteTraces {
    DeleteTraces::Filter(TraceFilter { any_span: vec![Filter { text: Some(Text::contains("x stop")), ..Default::default() }], ..Default::default() })
}
/// Score values. By default exact binary fractions. With `--ugly-scores` values such as 1.1600000000000001, which
/// the write log gives back changed in the last digit (wal.rs reads them with serde_json without float_roundtrip).
fn ugly_or(j: u64, add: f64) -> f64 {
    (j % 100) as f64 / 100.0 + add // not exact in binary on purpose: the log must give it back unchanged
}
fn nch(j: u64) -> u32 {
    3 + (j % 4) as u32
}
/// The operations of commit `k` (k >= 1), the same in the child that runs them and in the parent that replays them.
/// Traces `c<j>` start in commit j/4 (root and children are written without an end), end 3 commits later
/// (every span written again with output, tokens, sometimes an error), get scores, and are deleted later.
/// Traces `t<n>` are plain `write`s of 5 spans (the old crash workload).
/// Traces `r<k>` are for retention (`ret_spans`), each with a score. Every 5th group drops everything before the
/// hour of group k - 4 (the cutoff is given off the hour line): the traces up to r<k-6> go whole, r<k-5> loses its
/// two spans of hour k - 5 and keeps one, and the trace that the drop before this one cut goes now.
/// Deletes for privacy (`delete_traces`) come in all four kinds, some on traces that are still open (their end
/// versions then start them again), and every 10th group ends with a `purge_deleted`.
fn crash_ops(k: u64) -> Vec<Op> {
    let mut r = rng(k * 7919 + 13);
    let mut ops = vec![];
    let (nt, bytes) = if k % 10 == 0 { (20, 1000) } else { (r.range(1, 5), r.range(200, 800) as usize) };
    ops.push(Op::Write((k * 1000..k * 1000 + nt * 5).map(|i| span(i, bytes, "")).collect()));
    let all = |j: u64, ended: bool| (0..=nch(j)).map(move |i| gen_span("c", j, i, ended));
    ops.push(Op::Upsert((4 * k..4 * k + 4).flat_map(|j| all(j, false)).collect()));
    ops.push(Op::Upsert(vec![gen_span("c", 4 * k, 1, true)])); // started and ended inside one commit
    if k > 3 {
        ops.push(Op::Upsert((4 * (k - 3)..4 * (k - 3) + 4).flat_map(|j| all(j, true)).collect()));
        let mut sc = vec![];
        for j in 4 * (k - 3)..4 * (k - 3) + 4 {
            if j % 2 == 0 {
                sc.push(gen_score(j, "c", ugly_or(j, 0.0)));
            }
            if j % 6 == 0 {
                let mut s = Score::new(format!("c{j}"), "toxicity", 0.0, 1_700_100_000_000 + j as i64);
                s.span_id = Some("s1".into());
                s.label = Some("pass".into());
                sc.push(s);
            }
            // The new kinds (ANU-45). A category: a label and no value (the store keeps 0 and the type).
            if j % 3 == 0 {
                let mut s = Score::new(format!("c{j}"), "verdict", f64::NAN, 1_700_100_000_000 + j as i64);
                s.label = Some(if j % 2 == 0 { "pass" } else { "fail" }.into());
                sc.push(s);
            }
            // A yes/no score on the session of the trace, by ann; every second one also by bob (both stay).
            if j % 4 < 2 {
                let at = 1_700_100_000_000 + j as i64;
                sc.push(session_score(format!("sess{}", j % 1000), (j / 4) % 2 == 0, at, Some("ann"), None));
                if j % 8 == 0 {
                    sc.push(session_score(format!("sess{}", j % 1000), true, at + 1, Some("bob"), None));
                }
            }
        }
        if k > 4 {
            for j in 4 * (k - 4)..4 * (k - 4) + 4 {
                if j % 2 == 0 {
                    sc.push(gen_score(j, "c", ugly_or(j, 0.5))); // overwrites the score of the commit before
                }
                if j % 4 < 2 {
                    // ann changes her mind: this replaces her score on the session
                    sc.push(session_score(format!("sess{}", j % 1000), (j / 4) % 2 == 1, 1_700_100_000_500 + j as i64, Some("ann"), None));
                }
            }
        }
        ops.push(Op::Scores(sc));
    }
    if k % 3 == 0 && k > 9 {
        ops.push(Op::Delete(format!("c{}", 4 * (k - 8) + k % 4)));
    }
    if k % 7 == 0 && k > 10 {
        let j = 4 * (k - 9); // delete, then write the same trace id again in the same commit: a trace with no root
        ops.push(Op::Delete(format!("c{j}")));
        ops.push(Op::Upsert(vec![gen_span("c", j, 7, true)]));
    }
    if k % 13 == 0 {
        ops.push(Op::Delete(format!("c{}", 4 * (k - 1) + 1))); // a trace still open: it comes back with its end versions
    }
    if k % 11 == 0 {
        ops.push(Op::Delete("nope".into()));
    }
    ops.push(Op::Upsert(ret_spans(k)));
    // Each retention trace has a score, and its session one per trace (three runs of an eval: all three stay). A
    // drop that takes the last trace of a session takes these.
    ops.push(Op::Scores(vec![gen_score(k, "r", 0.25), session_score(format!("rsess{}", k / 3), true, RET_BASE + k as i64, None, Some(format!("run{}", k % 3)))]));
    if k % 5 == 0 && k > 6 {
        ops.push(Op::Drop(RET_BASE + (k as i64 - 4) * HOUR + 1234));
    }
    if k % 4 == 2 && k > 6 {
        // A user: a trace of group k - 2 (still open), the older `c` traces with that user, and others.
        ops.push(Op::DeleteTraces(DeleteTraces::UserId(format!("user{}", (4 * (k - 2) + 1) % 100))));
    }
    if k % 6 == 3 && k > 6 {
        ops.push(Op::DeleteTraces(DeleteTraces::SessionId(format!("sess{}", 4 * (k - 1) % 1000))));
    }
    if k % 6 == 0 && k > 8 {
        // A session that has scores on it (written two groups ago): they go with it.
        ops.push(Op::DeleteTraces(DeleteTraces::SessionId(format!("sess{}", 4 * (k - 5) % 1000))));
    }
    if k % 9 == 5 && k > 6 {
        // A list: a trace with scores, a retention trace, a plain one, and one that is not there.
        ops.push(Op::DeleteTraces(DeleteTraces::TraceIds(vec![format!("c{}", 4 * (k - 4) + 2), format!("r{}", k - 1), format!("t{}", (k - 1) * 200), "nope".into()])));
    }
    if k % 8 == 7 && k > 8 {
        // A filter tree: the failed traces that started in group k - 4, or one trace by id, or the traces with a
        // span of one user; but no trace with 7 spans or more (the trace named by id has 7).
        let from = 1_700_000_000_000 + 4 * (k as i64 - 4) * 1000;
        let failed = TraceFilter { has_error: Some(true), from: Some(from), to: Some(from + 4000), ..Default::default() };
        let one = TraceFilter { trace_id: Some(format!("c{}", 4 * (k - 2) + 3)), ..Default::default() };
        let of_user = TraceFilter { any_span: vec![Filter { user_id: Some(format!("user{}", 4 * (k - 5) % 100)), ..Default::default() }], ..Default::default() };
        let big = TraceFilter { span_count: Some(NumRange { min: Some(7), max: None }), ..Default::default() };
        ops.push(Op::DeleteTraces(DeleteTraces::Filter(TraceFilter { or: Some(vec![failed, one, of_user]), not: Some(Box::new(big)), ..Default::default() })));
    }
    if k % 9 == 4 {
        ops.push(Op::Write(vec![wide_span(k)]));
    }
    if k % 3 == 2 && k > 4 {
        // D322: the wide trace of group 4 (or a later one) is in the store, accepted or committed: the delete is
        // refused, at the call or at its turn.
        ops.push(Op::Refused(too_wide()));
    }
    if k % 10 == 9 {
        ops.push(Op::Purge);
    }
    for op in &mut ops {
        if let Op::Write(v) | Op::Upsert(v) = op {
            v.iter_mut().for_each(with_json);
        }
    }
    ops
}

/// The two keys that `serde_json` reads in its own way when a feature of it is on in the build (`raw_value`,
/// `arbitrary_precision`). This tool is built with `raw_value` on (Cargo.toml), as `magpie-server` is.
const RESERVED: [&str; 2] = ["$serde_json::private::RawValue", "$serde_json::private::Number"];

/// Attributes and events for a span of the crash test, made from its ids alone (the child that writes and the
/// parent that keeps the model make the same): nested objects and lists, whole numbers at the ends of 64 bits,
/// floats that need an exact round trip, texts with escapes, `null`, and a reserved key of `serde_json` under a
/// plain key, at the top, and in an event. One span in four keeps none, as all spans did before. The model holds
/// the spans as they are made here, and `verify` compares each stored span with it, every field: so a store that
/// reads a value in another way after a kill (a replay of the write log) fails the test. Before, the spans of this
/// test had no attributes and no events, and a change of the JSON reader passed it.
fn with_json(s: &mut Span) {
    let h = s.trace_id.bytes().chain(s.span_id.bytes()).chain([s.ended_at.is_some() as u8]).fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    if h % 4 == 0 {
        return;
    }
    let under = [json!("1"), json!("{\"a\":[1,2.5]}"), json!("not JSON {"), json!(5), json!({"deep": [1.5, null]}), json!("12.50")][(h / 4 % 6) as usize].clone();
    let key = RESERVED[(h / 32 % 2) as usize];
    let one = |v: Value| Value::Object([(key.to_string(), v)].into_iter().collect());
    let mut attributes = json!({
        "n": h % 1000,
        "neg": -((h % 1000) as i64) - 1,
        "big": u64::MAX - h % 1000,
        "small": i64::MIN + (h % 1000) as i64,
        "f": (h % 1000) as f64 / 3.0 + 0.1,
        "tiny": 5e-324,
        "text": format!("quote \" back \\ line \n tab \t sep \u{2028} nul \u{0} é 日本 🙂 {}", h % 97),
        "list": [1, [2, [3, {"k": [true, false, null]}]], "x", []],
        "nested": {"a": {"b": {"c": h % 7, "none": null, "empty": {}}}},
        "wrapped": one(under.clone()),
    });
    if h % 4 == 1 {
        attributes[key] = under.clone(); // at the top: it sorts before every other key here, so it is the first key
    }
    s.attributes = Some(attributes);
    if h % 4 >= 2 {
        s.events = Some(json!([{"name": "log", "at": h % 1000, "data": one(under.clone())}, one(under), {"name": "exception", "attributes": {"message": "boom \u{0} end", "n": 1.5, "big": u64::MAX}}, [1, [2]], "text", null]));
    }
}

/// The trace meets the filter: the fields that `crash_ops` uses, by their plain meaning.
fn trace_matches(tf: &TraceFilter, id: &str, sp: &[Span]) -> bool {
    let start = sp.iter().map(|s| s.started_at).min().unwrap_or(0);
    let within = |r: Option<NumRange>, v: u64| r.is_none_or(|r| r.min.is_none_or(|m| v >= m) && r.max.is_none_or(|m| v <= m));
    tf.trace_id.as_deref().is_none_or(|t| t == id)
        && tf.has_error.is_none_or(|e| sp.iter().any(Span::has_error) == e)
        && tf.from.is_none_or(|f| start >= f)
        && tf.to.is_none_or(|t| start < t)
        && within(tf.span_count, sp.len() as u64)
        && tf.any_span.iter().all(|c| sp.iter().any(|s| c.user_id.is_none() || c.user_id == s.user_id))
        && tf.and.iter().all(|c| trace_matches(c, id, sp))
        && tf.or.as_ref().is_none_or(|v| v.iter().any(|c| trace_matches(c, id, sp)))
        && tf.not.as_ref().is_none_or(|n| !trace_matches(n, id, sp))
}

#[derive(Default, Clone)]
struct Model {
    traces: std::collections::HashMap<String, Vec<Span>>,
    scores: std::collections::HashMap<String, Vec<Score>>,
    /// The scores on each session (`Score::session_id`).
    session_scores: std::collections::HashMap<String, Vec<Score>>,
    /// Scores on a session: written (also the ones that replace); removed by a delete that names their session; by
    /// a delete that took the last trace of their session; by a drop that did.
    on_sessions: [u64; 4],
    /// Sessions that lost the scores on them: they must have none (until one is written again).
    cleared: HashSet<String>,
    gone: HashSet<String>,
    /// What the drops did: calls, spans dropped, traces dropped, traces cut.
    drops: [u64; 4],
    /// What the deletes did, by kind (user, session, id list, filter): calls, traces, spans.
    deletes: [[u64; 3]; 4],
    purges: u64,
    /// The deletes that the word limit refused (`Op::Refused`).
    refused: u64,
}
impl Model {
    fn apply_op(&mut self, op: &Op) {
        {
            match op.clone() {
                Op::Write(v) => v.into_iter().for_each(|s| self.traces.entry(s.trace_id.clone()).or_default().push(s)),
                Op::Upsert(v) => {
                    for s in v {
                        self.gone.remove(&s.trace_id);
                        let t = self.traces.entry(s.trace_id.clone()).or_default();
                        t.retain(|x| x.span_id != s.span_id);
                        t.push(s);
                    }
                }
                Op::Scores(v) => {
                    for mut s in v {
                        // the store's rule: a label and no value is a category with the value 0
                        if s.value.is_nan() {
                            (s.value, s.score_type) = (0.0, Some(ScoreType::Category));
                        }
                        let t = match &s.session_id {
                            Some(id) => {
                                self.on_sessions[0] += 1;
                                self.session_scores.entry(id.clone()).or_default()
                            }
                            None => self.scores.entry(s.trace_id.clone()).or_default(),
                        };
                        // one score per target, name, source, author and eval id
                        let key = |x: &Score| (x.span_id.clone(), x.name.clone(), x.source.clone(), x.author_id.clone(), x.eval_id.clone());
                        t.retain(|x| key(x) != key(&s));
                        t.push(s);
                    }
                }
                Op::Delete(id) => {
                    self.traces.remove(&id);
                    self.scores.remove(&id);
                    self.gone.insert(id);
                }
                Op::Drop(cutoff) => {
                    // the cutoff goes down to a whole hour; a trace with no span left loses its scores
                    let cutoff = cutoff - cutoff.rem_euclid(HOUR);
                    self.drops[0] += 1;
                    let had = self.sessions();
                    let mut emptied = vec![];
                    for (id, sp) in self.traces.iter_mut() {
                        let n = sp.len();
                        sp.retain(|s| s.started_at >= cutoff);
                        self.drops[1] += (n - sp.len()) as u64;
                        if sp.is_empty() {
                            emptied.push(id.clone());
                        } else if sp.len() < n {
                            self.drops[3] += 1;
                        }
                    }
                    self.drops[2] += emptied.len() as u64;
                    for id in emptied {
                        self.traces.remove(&id);
                        self.scores.remove(&id);
                        self.gone.insert(id);
                    }
                    self.on_sessions[3] += self.empty_sessions(&had, None);
                }
                Op::DeleteTraces(what) => {
                    // Whole traces: every span, and the scores. The scores of a listed trace go also when it has no span.
                    let hit: Vec<String> = self
                        .traces
                        .iter()
                        .filter(|(id, sp)| match &what {
                            DeleteTraces::UserId(u) => sp.iter().any(|s| s.user_id.as_ref() == Some(u)),
                            DeleteTraces::SessionId(x) => sp.iter().any(|s| s.session_id.as_ref() == Some(x)),
                            DeleteTraces::TraceIds(list) => list.contains(id),
                            DeleteTraces::Filter(tf) => trace_matches(tf, id, sp),
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    let had = self.sessions();
                    let named = match &what {
                        DeleteTraces::SessionId(x) => Some(x.clone()),
                        _ => None,
                    };
                    let (kind, listed) = match what {
                        DeleteTraces::UserId(_) => (0, vec![]),
                        DeleteTraces::SessionId(_) => (1, vec![]),
                        DeleteTraces::TraceIds(list) => (2, list),
                        DeleteTraces::Filter(_) => (3, vec![]),
                    };
                    self.deletes[kind][0] += 1;
                    self.deletes[kind][1] += hit.len() as u64;
                    for id in hit.into_iter().chain(listed) {
                        self.deletes[kind][2] += self.traces.remove(&id).map_or(0, |sp| sp.len() as u64);
                        self.scores.remove(&id);
                        self.gone.insert(id);
                    }
                    // The scores on a session go when the delete names it, and when it took its last trace.
                    self.on_sessions[1] += named.as_ref().and_then(|id| self.session_scores.remove(id)).map_or(0, |v| v.len() as u64);
                    self.cleared.extend(named.clone());
                    self.on_sessions[2] += self.empty_sessions(&had, named.as_deref());
                }
                Op::Purge => self.purges += 1,
                Op::Refused(_) => self.refused += 1, // nothing goes
            }
        }
    }
    /// The sessions that have a trace: the session of a trace is the one of its summary.
    fn sessions(&self) -> HashSet<String> {
        self.traces.iter().filter_map(|(id, sp)| expect_ref(id, sp).session_id).collect()
    }
    /// Removes the scores on the sessions of `had` that have no trace now. Returns how many scores went.
    fn empty_sessions(&mut self, had: &HashSet<String>, named: Option<&str>) -> u64 {
        let left = self.sessions();
        let mut n = 0;
        let cleared = &mut self.cleared;
        self.session_scores.retain(|id, v| {
            let stays = named == Some(id.as_str()) || !had.contains(id) || left.contains(id);
            if !stays {
                n += v.len() as u64;
                cleared.insert(id.clone());
            }
            stays
        });
        n
    }
    /// The scores on sessions, and three sums of scores (ANU-45), against what the operations must have left.
    fn verify_scores(&self, st: &Store) -> Vec<String> {
        let mut f = vec![];
        // Every session that ever had a score: the list on it now (empty when its scores went with it).
        let mut k = 0u64;
        let mut ever: HashSet<String> = self.session_scores.keys().cloned().collect();
        ever.extend(self.traces.values().flatten().filter_map(|s| s.session_id.clone()));
        ever.extend(self.cleared.iter().cloned());
        for id in &ever {
            let mut want = self.session_scores.get(id).cloned().unwrap_or_default();
            sort_scores(&mut want);
            match st.get_session_scores(id) {
                Ok(v) if v == want => {}
                x if k < 5 => {
                    k += 1;
                    f.push(format!("scores on session {id}: {x:?}, expected {want:?}"));
                }
                _ => {}
            }
        }
        let rows = |q: Value| st.aggregate_scores(&serde_json::from_value(q).unwrap());
        // 1. The yes/no scores (all on sessions): the count and the share of yes.
        let on: Vec<&Score> = self.session_scores.values().flatten().collect();
        let yes = on.iter().filter(|s| s.value == 1.0).count();
        let want = (!on.is_empty()).then(|| (on.len() as u64, Some(yes as f64 / on.len() as f64)));
        match rows(json!({"score": {"name": "resolved"}})) {
            Ok(r) if r.len() <= 1 && r.first().map(|r| (r.count, r.avg)) == want => {}
            x => f.push(format!("aggregate_scores(resolved) = {x:?}, expected (count, share of yes) {want:?}")),
        }
        // 2. The categories, per user of their trace (a join with the summaries): the count per label.
        let mut want: std::collections::BTreeMap<GroupKey, (u64, std::collections::BTreeMap<String, u64>)> = Default::default();
        for (id, sc) in &self.scores {
            let user = self.traces.get(id).and_then(|sp| expect_ref(id, sp).user_id).map_or(GroupKey::Missing, GroupKey::Str);
            for s in sc.iter().filter(|s| s.name == "verdict") {
                let e = want.entry(user.clone()).or_default();
                e.0 += 1;
                *e.1.entry(s.label.clone().unwrap_or_default()).or_default() += 1;
            }
        }
        match rows(json!({"score": {"name": "verdict"}, "groupBy": {"traceField": "userId"}})) {
            Ok(r) if r.iter().all(|r| r.avg.is_none()) && r.iter().map(|r| (r.key.clone(), (r.count, r.labels.clone()))).collect::<std::collections::BTreeMap<_, _>>() == want => {}
            Ok(r) => f.push(format!("aggregate_scores(verdict per user): {} rows, expected {}; first difference: {:?}", r.len(), want.len(), r.iter().find(|r| want.get(&r.key) != Some(&(r.count, r.labels.clone()))))),
            Err(e) => f.push(format!("aggregate_scores(verdict per user): {e}")),
        }
        // 3. The numbers: the count, and the average within 1e-9 (their values are not exact in binary).
        let quality: Vec<f64> = self.scores.values().flatten().filter(|s| s.name == "quality").map(|s| s.value).collect();
        let mean = quality.iter().sum::<f64>() / quality.len().max(1) as f64;
        match rows(json!({"score": {"name": "quality"}, "percentiles": [0, 100]})) {
            Ok(r) if quality.is_empty() && r.is_empty() => {}
            Ok(r) if r.len() == 1 && r[0].count == quality.len() as u64 && r[0].avg.is_some_and(|a| (a - mean).abs() <= 1e-9)
                && r[0].percentiles == [quality.iter().copied().reduce(f64::min), quality.iter().copied().reduce(f64::max)] => {}
            x => f.push(format!("aggregate_scores(quality) = {x:?}, expected {} scores with the average {mean}", quality.len())),
        }
        f
    }
    fn verify(&self, st: &Store) -> Vec<String> {
        let mut ids: Vec<String> = self.traces.keys().cloned().collect();
        ids.sort();
        let total: u64 = self.traces.values().map(|v| v.len() as u64).sum();
        let exp = |i: usize| {
            let mut spans = self.traces[&ids[i]].clone();
            spans.sort_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)));
            let mut scores = self.scores.get(&ids[i]).cloned().unwrap_or_default();
            sort_scores(&mut scores);
            Exp { spans, scores }
        };
        let gone: Vec<String> = self.gone.iter().filter(|g| !self.traces.contains_key(*g)).cloned().collect();
        let mut f = verify(st, &ids, &exp, total, &gone, 3000);
        f.extend(check_sessions(st, &self.traces));
        f.extend(self.verify_scores(st));
        // the text index and the columns agree with the spans
        let markers = self.traces.values().flatten().filter(|s| s.input.contains("marker ")).count() as u64; // in a history it is after the earlier texts
        match st.count(&words("marker")) {
            Ok(c) if c == markers => {}
            x => f.push(format!("count(marker) = {x:?}, expected {markers}")),
        }
        let tokens: u64 = self.traces.values().flatten().map(|s| s.input_tokens).sum();
        match st.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens]) {
            Ok(g) if g.first().map(|r| (r.count, r.sums[0])) == Some((total, tokens)) || (total == 0 && g.is_empty()) => {}
            x => f.push(format!("aggregate(All) = {x:?}, expected ({total}, {tokens})")),
        }
        // the saved sums of each hour: spans, input tokens and the six usage sums
        let mut hours: std::collections::BTreeMap<i64, (u64, u64, [u64; 6])> = Default::default();
        for s in self.traces.values().flatten() {
            let e = hours.entry(s.started_at.div_euclid(HOUR) * HOUR).or_default();
            (e.0, e.1) = (e.0 + 1, e.1 + s.input_tokens);
            e.2.iter_mut().zip(usage(s)).for_each(|(a, b)| *a += b);
        }
        let metrics: Vec<Metric> = [Metric::InputTokens].into_iter().chain(USAGE).collect();
        match st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: HOUR }, &metrics) {
            Ok(g) => {
                let row = |r: &GroupRow| (r.count, r.sums[0], std::array::from_fn(|i| r.sums[i + 1]));
                let got: std::collections::BTreeMap<i64, (u64, u64, [u64; 6])> = g.iter().filter_map(|r| if let GroupKey::Time(t) = r.key { Some((t, row(r))) } else { None }).collect();
                if got != hours {
                    let d = hours.iter().find(|(h, v)| got.get(h) != Some(v)).map(|(h, v)| (*h, *v, got.get(h).copied()));
                    f.push(format!("sums per hour: {} rows, expected {}; first difference (hour, expected, got): {d:?}", got.len(), hours.len()));
                }
            }
            Err(e) => f.push(format!("aggregate(per hour): {e}")),
        }
        f
    }
}

fn crash(a: &[String]) -> R<()> {
    let (n, seed) = (flag(a, "--n", 30), flag(a, "--seed", 1));
    let cluster = has(a, "--cluster");
    let none = base_opts().durability == Durability::None;
    // `upgrade-crash` (ANU-118 gate R): after each kill of the writer, a child rebuilds the whole store in place
    // (`upgrade::rebuild_same`) and is killed at a random time, or ends. The store must then open with every
    // acknowledged write, as after the kill of the writer alone.
    let upgrade = a.get(1).map(String::as_str) == Some("upgrade-crash");
    // Rebuilds that ended; rebuilds that were killed; of those, kills after the record named the new generation.
    let mut upgrades = [0u32; 3];
    let name = format!("{}crash{}", if upgrade { "upgrade-" } else { "" }, sflag(a, "--tag").map(|t| format!("-{t}")).unwrap_or_else(|| format!("-{}", dur_name())));
    let dir = fresh("crash")?;
    // Upgrades from the format of the older build that ended; undos back to it; opens of the older build on the
    // upgraded store that were refused with no byte changed.
    let mut two = [0u32; 3];
    match old_bin() {
        // The store of the older build: its first writer makes it.
        Some(old) => {
            if !upgrade || sink() || cluster {
                return Err("--old-bin is for `upgrade-crash`, without --sink and --cluster".into());
            }
            if !old.is_file() {
                return Err(format!("--old-bin: no file {}", old.display()).into());
            }
        }
        None => Store::open(&dir, Options { cluster_by_trace: cluster, ..base_opts() })?.close()?,
    }
    if sink() {
        if none {
            return Err("--sink needs a write log: --durability os or disk".into());
        }
        fs::create_dir(sink_dir(&dir))?;
        copy_store_folder(&dir, &dir.join(".base"))?; // the first backup: the store with no write
    }
    // `--sink`: records of the store's log compared with the copy, files of the copy put in place of the log, kills
    // where the in-flight write was in the copy.
    // Then: kills opened the normal way with the same copy, kills where the local log had records that the copy did
    // not have, restores from the backup and the copy that held the state of the store, kills whose child's sink had a
    // rate limit (`ready_at`, H7).
    let mut sunk = [0u64; 7];
    let mut r = rng(seed);
    let (mut fails, mut iters) = (vec![], vec![]);
    let (mut max_open_ms, mut max_verify_ms, mut inflight_landed, mut acked_total, mut lost_total, mut lost_kills) = (0f64, 0f64, 0u32, 0u64, 0u64, 0u32);
    let mut between = 0u32;
    // Kills while a `delete_traces` call was not yet acknowledged, and those of them between its two commits.
    let (mut in_delete, mut between_in_delete) = (0u32, 0u32);
    // Kills while a delete that the word limit refuses was not yet acknowledged (D322).
    let mut in_refused = 0u32;
    let mut model = Model::default();
    // With `--pieces`: the texts of the operations applied to the model that a store cuts, and their pieces.
    let (mut cut_texts, mut cut_pieces, mut cutter) = (0u64, 0u64, internals::Cutter::new(internals::TARGET));
    // Spans applied to the model with attributes, with events, and with a reserved key of `serde_json` in them.
    let mut with_values = [0u64; 3];
    let mut pos = (1u64, 0usize); // the next operation: operation j of group k
    let mut cur: (u64, Vec<Op>) = (1, crash_ops(1));
    let mut step = |model: &mut Model, pos: &mut (u64, usize)| {
        if cur.0 != pos.0 {
            cur = (pos.0, crash_ops(pos.0));
        }
        model.apply_op(&cur.1[pos.1]);
        if let Op::Write(v) | Op::Upsert(v) = &cur.1[pos.1] {
            for s in v {
                let reserved = |v: &Option<Value>| v.as_ref().is_some_and(|v| v.to_string().contains(RESERVED[0]) || v.to_string().contains(RESERVED[1]));
                with_values[0] += s.attributes.is_some() as u64;
                with_values[1] += s.events.is_some() as u64;
                with_values[2] += (reserved(&s.attributes) || reserved(&s.events)) as u64;
            }
        }
        if let (true, Op::Write(v) | Op::Upsert(v)) = (pieces(), &cur.1[pos.1]) {
            for t in v.iter().flat_map(|s| [&s.input, &s.output]).filter(|t| t.len() >= internals::CUT_FROM) {
                (cut_texts, cut_pieces) = (cut_texts + 1, cut_pieces + cutter.cut(t).pieces.len() as u64);
            }
        }
        *pos = if pos.1 + 1 == cur.1.len() { (pos.0 + 1, 0) } else { (pos.0, pos.1 + 1) };
    };
    let mut ops_done = 0u64; // operations applied to the model
    // `--rebuild`: two kills in three are kill points inside a rebuild: the child stops itself (an abort) after
    // the delete of its n-th rebuild (place 0), or between two adds of one rebuild for the n-th time (place 1).
    // A child that does not come to its place in time is killed as in every other iteration.
    let rebuild = std::env::var("STRESS_REBUILD").ok();
    let mut in_rebuild = [0u32; 2];
    // Every second child, and every second store that the parent opens after a kill (the replay of the log), takes its
    // writes as a bulk load with groups. The groups of the children, and the kills while groups were in no commit.
    let mut bulk = [0u64; 2];
    // `STRESS_PUSH_OUT`: the tables that the children pushed out, and the loads that brought them back.
    let mut pushed = [0u64; 2];
    for i in 0..n {
        let mut cmd = Command::new(old_bin().unwrap_or_else(exe));
        cmd.args(["child-crash", dir.to_str().unwrap(), &s(pos.0), &s(pos.1)]).stdout(Stdio::piped());
        cmd.args(child_flags()); // `--pieces` and the workload: the child makes the same texts and opens the same way
        let normal_reopen = sink() && i % 2 == 0;
        if normal_reopen {
            cmd.env("STRESS_SINK_SLOW_MS", "20");
        }
        // H7: kills 0 and 1 of every 4 (one of each way to reopen) have a sink with a rate limit of 30 ms.
        if sink() && i % 4 < 2 {
            cmd.env("STRESS_SINK_LINGER_MS", "30");
            sunk[6] += 1;
        }
        if r.range(0, 2) == 0 {
            cmd.env("STRESS_GROUPS", s(r.next() | 1));
        }
        let place = (rebuild.is_some() && i % 3 > 0).then(|| (i % 3 - 1) as usize);
        if let Some(place) = place {
            cmd.env("STRESS_ABORT_REBUILD", format!("{place}:{}", r.range(1, 8)));
        }
        // One kill in four is between the two commits of a commit: the child stops itself there (an abort) at its
        // first commit after the delay. By chance a kill hardly ever falls there since D549 (ANU-136).
        let halfway = place.is_none() && i % 4 == 3;
        // Tables that go and come back need commits in between: those children live longer.
        let delay = r.range(120, if push_out() > 0 { 4000 } else { 1000 });
        if halfway {
            cmd.env("STRESS_STOP_BETWEEN_COMMITS_MS", s(delay));
        }
        let mut ch = cmd.spawn()?;
        let ack = std::sync::Arc::new(Mutex::new((pos, 0u64)));
        let in_groups = std::sync::Arc::new(Mutex::new([0u64; 2]));
        let in_groups2 = in_groups.clone();
        let tables = std::sync::Arc::new(Mutex::new([0u64; 2]));
        let tables2 = tables.clone();
        let (ack2, out) = (ack.clone(), ch.stdout.take().unwrap());
        let rd = thread::spawn(move || {
            let mut r = BufReader::new(out);
            let mut line = Vec::new();
            loop {
                line.clear();
                if r.read_until(b'\n', &mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.last() != Some(&b'\n') {
                    break; // a line that was not fully received does not count
                }
                let l = String::from_utf8_lossy(&line);
                if let Some(n) = l.trim().strip_prefix("groups ") {
                    let mut n = n.split(' ').filter_map(|x| x.parse().ok());
                    *in_groups2.lock().unwrap() = [n.next().unwrap_or(0), n.next().unwrap_or(0)];
                    continue;
                }
                if let Some(n) = l.trim().strip_prefix("tables ") {
                    let mut n = n.split(' ').filter_map(|x| x.parse().ok());
                    *tables2.lock().unwrap() = [n.next().unwrap_or(0), n.next().unwrap_or(0)];
                    continue;
                }
                let p: Vec<u64> = l.trim().strip_prefix("ack ").unwrap_or("").split(' ').filter_map(|x| x.parse().ok()).collect();
                if p.len() == 3 {
                    let mut g = ack2.lock().unwrap();
                    g.0 = if p[2] == 1 { (p[0], 0) } else { (p[0], p[1] as usize + 1) };
                    if p[2] == 1 {
                        g.0 .0 += 1;
                    }
                    g.1 += 1;
                }
            }
        });
        let itself = place.is_some() || halfway; // the child stops itself; killed as the others if it does not in time
        let until = Instant::now() + Duration::from_millis(if itself { 4000.max(delay + 3000) } else { delay });
        let mut stopped_itself = None;
        while Instant::now() < until && stopped_itself.is_none() {
            thread::sleep(Duration::from_millis(if itself { 5 } else { delay }));
            stopped_itself = ch.try_wait()?;
        }
        // Two builds: the first writer makes the store (this build cannot: it has another format). Its kill waits
        // for its first acknowledged write, so that there is a store to upgrade. (On a busy machine a kill after
        // 120 ms came before the store was made: "no store at".)
        if old_bin().is_some() && acked_total == 0 {
            let end = Instant::now() + Duration::from_secs(60);
            while ack.lock().unwrap().1 == 0 && Instant::now() < end && stopped_itself.is_none() {
                thread::sleep(Duration::from_millis(5));
                stopped_itself = ch.try_wait()?;
            }
        }
        match (stopped_itself, place) {
            // The abort of the kill point: the kill of this iteration.
            (Some(st), Some(place)) if std::os::unix::process::ExitStatusExt::signal(&st) == Some(libc::SIGABRT) => in_rebuild[place] += 1,
            (Some(st), None) if halfway && std::os::unix::process::ExitStatusExt::signal(&st) == Some(libc::SIGABRT) => {}
            (Some(st), _) => {
                fails.push(format!("iter {i}: child exited by itself before the kill ({st}); the writer could not open or died"));
                let _ = rd.join();
                break;
            }
            (None, _) => unsafe {
                libc::kill(ch.id() as i32, libc::SIGKILL);
            },
        }
        ch.wait()?;
        rd.join().ok();
        let (ack_pos, acked_n) = *ack.lock().unwrap();
        let [made, waited] = *in_groups.lock().unwrap();
        bulk = [bulk[0] + made, bulk[1] + waited];
        let [out, back] = *tables.lock().unwrap();
        pushed = [pushed[0] + out, pushed[1] + back];
        acked_total += acked_n;
        // before the writer opens and replays the log: do the spans in the last commit agree with the summaries?
        // A kill between the two commits leaves the traces index a commit ahead. A read-only store does not open
        // two indexes at different commits (it waits for the writer, ANU-27), so that case is read from meta.json.
        let apart = commit_seqs(&dir).is_some_and(|(s, t)| s != t);
        between += apart as u32;
        if matches!(crash_ops(ack_pos.0).get(ack_pos.1), Some(Op::DeleteTraces(_))) {
            in_delete += 1;
            between_in_delete += apart as u32;
        }
        in_refused += matches!(crash_ops(ack_pos.0).get(ack_pos.1), Some(Op::Refused(_))) as u32;
        let pre = if apart { None } else { Store::open(&dir, Options { read_only: true, ..base_opts() }).ok() }.map(|ro| {
            let sum: u64 = ro.find_traces(&TraceQuery { limit: ro.trace_count() as usize + 10, ..Default::default() }).map(|l| l.traces.iter().map(|t| t.span_count).sum()).unwrap_or(0);
            (ro.span_count(), sum)
        });
        if sink() {
            // Every record of the store's log is the copy's, byte for byte, when the copy has it (the copy has every
            // record whose call returned; the store's log can have one more, and none that a commit removed).
            let copy: std::collections::BTreeMap<u64, Vec<u8>> = log_records_of(&sink_dir(&dir)).into_iter().collect();
            let mut lacked = false;
            for (seq, bytes) in log_records_of(&wal_of(&dir)) {
                match copy.get(&seq) {
                    Some(b) if *b == bytes => sunk[0] += 1,
                    Some(_) => fails.push(format!("iter {i}: record {seq} of the log is not the bytes of the copy of the log sink")),
                    None => lacked = true,
                }
            }
            sunk[4] += (normal_reopen && lacked) as u64;
        }
        if sink() && !normal_reopen {
            // The copy in place of the store's log: the local records that the copy does not have were never
            // acknowledged, and they go.
            let wal = wal_of(&dir);
            for e in fs::read_dir(&wal)?.flatten() {
                if e.path().extension().is_some_and(|x| x == "log") {
                    fs::remove_file(e.path())?;
                }
            }
            for e in fs::read_dir(sink_dir(&dir))?.flatten() {
                if e.path().extension().is_some_and(|x| x == "log") {
                    fs::copy(e.path(), wal.join(e.file_name()))?;
                    sunk[1] += 1;
                }
            }
        }
        let mut upgrade_note = Value::Null;
        if upgrade {
            let record = |d: &Path| fs::read(d.join("store.json")).unwrap_or_default();
            let before = record(&dir);
            let mut up = Command::new(exe()).args(["child-upgrade", dir.to_str().unwrap()]).args(child_flags()).stdout(Stdio::null()).spawn()?;
            let kill_after = r.range(5, 700);
            let until = Instant::now() + Duration::from_millis(kill_after);
            let mut ended = None;
            while Instant::now() < until && ended.is_none() {
                thread::sleep(Duration::from_millis(2));
                ended = up.try_wait()?;
            }
            match ended {
                Some(st) if st.success() => upgrades[0] += 1,
                Some(st) => {
                    fails.push(format!("iter {i}: the rebuild of the whole store failed by itself ({st})"));
                    break;
                }
                None => {
                    unsafe {
                        libc::kill(up.id() as i32, libc::SIGKILL);
                    }
                    up.wait()?;
                    upgrades[1] += 1;
                    upgrades[2] += (record(&dir) != before) as u32;
                }
            }
            upgrade_note = json!({"kill_after_ms": kill_after, "ended_before_the_kill": ended.is_some(), "record_changed": record(&dir) != before});
            if let Some(old) = old_bin() {
                // The upgrade that the kill stopped is run to its end (a published one: nothing to do).
                let report = magpiedb::upgrade::run(&dir, &base_opts())?;
                two[0] += (report.kind != "none" || record(&dir) != before) as u32;
                // The door of the OLDER build on the upgraded store: its writer is refused, and no byte changes.
                let files = folder_hash(&dir)?;
                let out = Command::new(&old).args(["child-crash", dir.to_str().unwrap(), &s(pos.0), &s(pos.1)]).args(child_flags()).output()?;
                if out.status.success() || folder_hash(&dir)? != files {
                    fails.push(format!("iter {i}: THE OLDER BUILD OPENED OR CHANGED THE UPGRADED STORE (exit {}, files changed: {})", out.status, folder_hash(&dir)? != files));
                    break;
                }
                two[2] += 1;
            }
        }
        let t = Instant::now();
        testing::BULK.set((r.range(0, 2) == 0).then(|| groups(r.next() | 1)));
        let opened = if sink() {
            // With a sink on the same copy. Even kills: the normal open, the local log as the kill left it. Odd kills:
            // the restore (the strict log). It gets the sink too (D700): the open decides a delete that was in flight
            // at the kill and writes its outcome, and with no sink the copy lacked that record, so the child's open
            // with the sink was refused ("no longer has record", kill 7 of F181).
            sunk[3] += normal_reopen as u64;
            let log_sink = std::sync::Arc::new(DirSink::new(sink_dir(&dir), Duration::ZERO, Duration::ZERO)) as std::sync::Arc<dyn LogSink>;
            Store::open(&dir, Options { log_sink: Some(log_sink), strict_log: !normal_reopen, ..base_opts() })
        } else {
            Store::open(&dir, base_opts())
        };
        testing::BULK.set(None);
        let st = match opened {
            Ok(s) => s,
            Err(e) => {
                fails.push(format!("iter {i}: reopen with writer failed after kill -9: {e}"));
                break;
            }
        };
        let open_ms = t.elapsed().as_secs_f64() * 1000.0;
        max_open_ms = max_open_ms.max(open_ms);
        // The store must hold every acknowledged write (state `ack_pos`) and may also hold the write that was in
        // flight (the next operation): whole or not at all. With Durability::None it holds the last commit instead,
        // which is some earlier position; we look for it, starting from where the last iteration ended.
        let t = Instant::now();
        let st_fp = (st.trace_count(), st.span_count());
        let min_pos = if none { pos } else { ack_pos };
        let (mut found, mut at_ack, mut first_msgs) = (None, None, vec![]);
        let mut p = pos;
        let mut steps = 0u64;
        loop {
            let past_ack = at_ack.is_some();
            if p >= min_pos {
                let fp = (model.traces.len() as u64, model.traces.values().map(|v| v.len() as u64).sum::<u64>());
                if fp == st_fp {
                    let f = model.verify(&st);
                    if f.is_empty() {
                        found = Some((p, steps));
                        break;
                    }
                    if p == ack_pos {
                        first_msgs = f;
                    } else if past_ack {
                        first_msgs.extend(f.into_iter().take(5));
                    }
                } else if p == ack_pos {
                    first_msgs = vec![format!("store holds {} traces / {} spans, the {acked_n} acknowledged writes give {} / {}", st_fp.0, st_fp.1, fp.0, fp.1)];
                    first_msgs.extend(model.verify(&st).into_iter().take(5));
                } else if past_ack {
                    first_msgs.push(format!("at the next position: store {st_fp:?}, model {fp:?}"));
                    first_msgs.extend(model.verify(&st).into_iter().take(5));
                }
            }
            if p == ack_pos {
                at_ack = Some(p);
            }
            if past_ack {
                break; // one step beyond the acknowledged position is the most the store may hold
            }
            step(&mut model, &mut p);
            steps += 1;
            ops_done += 1;
        }
        max_verify_ms = max_verify_ms.max(t.elapsed().as_secs_f64() * 1000.0);
        let segs = st.segment_count();
        let mut lost = 0;
        match found {
            Some((fpos, fsteps)) => {
                if fpos > ack_pos {
                    inflight_landed += 1;
                    sunk[2] += sink() as u64;
                }
                lost = acked_n.saturating_sub(fsteps);
                if lost > 0 {
                    lost_kills += 1;
                    lost_total += lost;
                }
                if lost > 0 && !none {
                    fails.push(format!("iter {i}: {lost} acknowledged operations are missing from the store"));
                }
                pos = fpos;
            }
            None => {
                fails.push(format!("iter {i}: the store is not the state of any allowed position (acknowledged {acked_n} writes, position {ack_pos:?})"));
                fails.extend(first_msgs.into_iter().take(6).map(|x| format!("iter {i}: {x}")));
            }
        }
        iters.push(json!({"i": i, "kill_after_ms": delay, "acked_writes": acked_n, "in_flight_write_landed": found.map(|f| f.0 > ack_pos),
            "acked_ops_lost": lost, "between_the_two_commits": apart, "kill_point_in_a_rebuild": place.filter(|_| stopped_itself.is_some()).map(|p| ["after the delete", "between two adds"][p]), "before_replay_spans_vs_summed_summaries": pre, "rebuild_of_the_whole_store": upgrade_note, "traces": st.trace_count(), "spans": st.span_count(), "open_ms": open_ms, "segments": segs}));
        if found.is_some() {
            st.commit()?;
            if let Ok(ro) = Store::open(&dir, Options { read_only: true, ..base_opts() }) {
                let f = model.verify(&ro);
                if !f.is_empty() {
                    fails.push(format!("iter {i}: after commit() (before close) the committed files differ from the verified state: {}", f.iter().take(4).map(|x| x.chars().take(500).collect::<String>()).collect::<Vec<_>>().join(" | ")));
                    break;
                }
            }
        }
        st.close()?;
        if found.is_none() {
            break;
        }
        if old_bin().is_some() {
            // Back to the store of the older build, for its next writer: nothing was written after the upgrade,
            // so the undo loses nothing, and the next kill checks that against the reference.
            let report = magpiedb::upgrade::undo(&dir, false)?;
            if report.writes_lost != 0 {
                fails.push(format!("iter {i}: the undo lost {} writes", report.writes_lost));
                break;
            }
            two[1] += 1;
            continue;
        }
        if sink() {
            // A restore from the first backup and the copy alone: the state of the store, also after a normal open
            // (the copy then got the records that only the local log had).
            match restore_from_copy(&dir) {
                Err(e) => {
                    fails.push(format!("iter {i}: a restore from the first backup and the copy of the log does not open: {e}"));
                    break;
                }
                Ok(r) => {
                    let f = model.verify(&r);
                    r.close()?;
                    let _ = fs::remove_dir_all(dir.join(".restore"));
                    if !f.is_empty() {
                        fails.push(format!("iter {i}: a restore from the first backup and the copy of the log is not the state of the store: {}", f.iter().take(4).map(|x| x.chars().take(500).collect::<String>()).collect::<Vec<_>>().join(" | ")));
                        break;
                    }
                    sunk[5] += 1;
                }
            }
        }
        // right after a clean close the files must still hold exactly this state (nothing is waiting in the log)
        if let Ok(ro) = Store::open(&dir, Options { read_only: true, ..base_opts() }) {
            let f = model.verify(&ro);
            if !f.is_empty() {
                fails.push(format!("iter {i}: after a clean close the committed files differ from the verified state: {}", f.iter().take(4).map(|x| x.chars().take(500).collect::<String>()).collect::<Vec<_>>().join(" | ")));
                break;
            }
        }
        // the child starts again where the store is, which is not further than the model (the model may be one step ahead)
        if fs::read_dir(magpiedb::internals::live_folder(&dir)?)?.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>() > DISK_LIMIT {
            fails.push("stopped early: store over disk limit".into());
            break;
        }
    }
    let deletes: serde_json::Map<String, Value> = ["by_user", "by_session", "by_id_list", "by_filter"]
        .iter()
        .zip(model.deletes)
        .map(|(k, d)| (k.to_string(), json!({"calls": d[0], "traces_deleted": d[1], "spans_deleted": d[2]})))
        .collect();
    // With `--rebuild` a run of 9 kills or more must have stopped a child at each of the two places.
    let places_hit = rebuild.is_none() || n < 9 || in_rebuild.iter().all(|k| *k > 0);
    if !places_hit {
        fails.push(format!("no child stopped at a kill point inside a rebuild: {in_rebuild:?} (after the delete, between two adds)"));
    }
    if n >= 9 && between == 0 {
        fails.push("no kill between the two commits of a commit: the repair at the open was not tested".into());
    }
    // A run of 9 kills or more must have both: a rebuild that ended and a rebuild that was killed.
    if upgrade && n >= 9 && (upgrades[0] == 0 || upgrades[1] == 0) {
        fails.push(format!("the rebuilds of the whole store did not both end and get killed: {upgrades:?} (ended, killed, killed after the record changed)"));
    }
    let rebuilt = testing::REBUILD_DONE.each_ref().map(|c| c.load(Relaxed));
    let replayed: [u64; 5] = std::array::from_fn(|i| testing::BULK_DONE[i].load(Relaxed));
    // With no write log nothing is applied again, and before an upgrade its child applies the log, not the parent.
    if n >= 9 && (bulk[0] == 0 || (!none && !upgrade && replayed[0] == 0)) {
        fails.push(format!("no groups of a bulk load: {} in the children, {} in the replays", bulk[0], replayed[0]));
    }
    let v = json!({"pass": fails.is_empty() && iters.len() as u64 == n && (!none || true), "kills": iters.len(), "cluster_by_trace": cluster,
        "forced_rebuilds": match &rebuild {
            None => json!({"on": false}),
            Some(how) => json!({"on": true, "testing_DIRTY": how, "kills_at_a_kill_point_in_a_rebuild": {"after_the_delete": in_rebuild[0], "between_two_adds": in_rebuild[1]},
                "what": "the counts are of the stores that the parent opened after each kill (the replay of the write log and its commit), not of the children",
                "counts_of_the_parent": testing::REBUILD_NAMES.iter().zip(rebuilt).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>()}),
        },
        "bulk_loads_with_groups": {"what": "ANU-131: every second child, and every second open of the parent after a kill, makes whole segments side by side from the first write on (small random limits). groups_of_the_children: groups given to the workers. of_them_not_in_a_commit_at_the_kill: from the last count that the child wrote.",
            "groups_of_the_children": bulk[0], "of_them_not_in_a_commit_at_the_kill": bulk[1], "of_the_replays_by_the_parent": {"groups": replayed[0], "segments": replayed[1], "documents_taken_out_by_a_delete": replayed[2], "deletes_that_waited_for_a_group": replayed[3], "loads": replayed[4]}},
        // `cut_texts`: the name of the result files of `--cut` (the test switch before `Options::pieces`), kept so
        // that old and new files compare: the texts that a store with pieces cuts, and their pieces.
        "two_builds": match old_bin() {
            Some(_) => json!({"on": true, "store_format_of_this_build": magpiedb::internals::SCHEMA_VERSION, "upgrades_from_the_older_format": two[0], "undos_back_to_it": two[1], "opens_of_the_older_build_refused_with_no_byte_changed": two[2]}),
            None => json!({"on": false}),
        },
        "rebuilds_of_the_whole_store": if upgrade { json!({"on": true, "ended": upgrades[0], "killed": upgrades[1], "killed_after_the_record_named_the_new_generation": upgrades[2]}) } else { json!({"on": false}) },
        "pieces": pieces(),
        "tables_of_the_children": {"pushed_out_after_so_many_batches": push_out(), "pushed_out": pushed[0], "loaded": pushed[1]},
        "cut_texts": if pieces() { json!({"on": true, "texts_cut": cut_texts, "pieces": cut_pieces}) } else { json!({"on": false}) },
        "spans_written_with": {"attributes": with_values[0], "events": with_values[1], "a_reserved_key_of_serde_json": with_values[2], "build_reads_the_key_its_own_way": serde_json::from_str::<Value>("{\"$serde_json::private::RawValue\":\"1\"}").is_ok_and(|v| v == json!(1))},
        "acknowledged_writes_total": acked_total, "model_operations": ops_done, "final_traces": model.traces.len(),
        "final_spans": model.traces.values().map(|v| v.len()).sum::<usize>(), "kills_where_the_in_flight_write_was_in_the_store": inflight_landed,
        "kills_between_the_two_commits": between,
        "kills_with_a_delete_in_flight": in_delete, "kills_between_the_two_commits_with_a_delete_in_flight": between_in_delete,
        "drops": {"calls": model.drops[0], "spans_dropped": model.drops[1], "traces_dropped": model.drops[2], "traces_cut": model.drops[3]},
        "deletes": deletes, "purges": model.purges,
        "deletes_refused_by_the_word_limit": {"calls": model.refused, "kills_with_one_in_flight": in_refused, "wide_traces_in_the_model": model.traces.keys().filter(|id| id.starts_with('w')).count()},
        "scores_on_sessions": {"written": model.on_sessions[0], "final": model.session_scores.values().map(|v| v.len()).sum::<usize>(),
            "removed_by_a_delete_of_their_session": model.on_sessions[1], "removed_by_a_delete_of_the_last_trace_of_their_session": model.on_sessions[2],
            "removed_by_a_drop_of_the_last_trace_of_their_session": model.on_sessions[3]},
        "kills_that_lost_acknowledged_writes": lost_kills, "acknowledged_writes_lost": lost_total,
        "log_sink": if sink() { json!({"on": true, "what": "odd kills: the store's log replaced by the copy of the log sink, opened with the strict log and the same sink; even kills (a slow keep in the child): the normal open with a sink on the same copy; after every kill a restore from the first backup and the copy alone must be the state of the store", "records_of_the_log_equal_to_the_copy": sunk[0], "files_of_the_copy_put_in_place_of_the_log": sunk[1], "kills_where_the_in_flight_write_was_in_the_store": sunk[2], "kills_opened_the_normal_way_with_the_same_copy": sunk[3], "of_them_with_records_in_the_local_log_that_the_copy_lacked": sunk[4], "restores_from_the_backup_and_the_copy_equal_to_the_store": sunk[5], "kills_whose_child_sink_had_a_rate_limit_of_30_ms": sunk[6]}) } else { json!({"on": false}) },
        "max_reopen_ms": max_open_ms, "max_verify_ms": max_verify_ms, "failures": fails, "iterations": iters});
    finish(&name, v, &dir)
}

/// The write-log numbers in the commit payloads of the span index and of the traces index (their `meta.json`).
fn commit_seqs(dir: &Path) -> Option<(u64, u64)> {
    let seq = |p: PathBuf| -> Option<u64> {
        let m: Value = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
        let payload: Value = serde_json::from_str(m["payload"].as_str()?).ok()?;
        payload["wal_seq"].as_u64()
    };
    // The store folder, or its generation; also of the older build of `--old-bin` (`live_folder` refuses its store, and
    // then no kill of a run with two builds was counted as one between the two commits).
    let live = magpiedb::internals::live_folder_of_any(dir).ok()?;
    Some((seq(live.join("meta.json"))?, seq(live.join("traces/meta.json"))?))
}

/// Every file of a store folder with its bytes hashed, but the writer lock (an open that is refused may make the
/// empty lock file).
fn folder_hash(dir: &Path) -> R<Vec<(PathBuf, u64)>> {
    fn walk(d: &Path, out: &mut Vec<(PathBuf, u64)>) -> R<()> {
        for e in fs::read_dir(d)? {
            let p = e?.path();
            if p.is_dir() {
                walk(&p, out)?;
            } else if p.file_name().is_some_and(|n| n != ".magpie-writer.lock") {
                use std::hash::Hasher;
                let mut h = std::collections::hash_map::DefaultHasher::new();
                h.write(&fs::read(&p)?);
                out.push((p, h.finish()));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// The child of `upgrade-crash`: the old copy of an earlier rebuild goes, then the whole store is rebuilt in place.
/// With `--old-bin`: the upgrade of the store of the older build (`upgrade::run`).
fn child_upgrade(a: &[String]) -> R<()> {
    if old_bin().is_some() {
        magpiedb::upgrade::run(&a[2], &base_opts())?;
        return Ok(());
    }
    magpiedb::upgrade::finalize(&a[2])?;
    // With `--sink`: the sink of the store, on the same copy. The rebuild gives it the records that it lacks.
    let log_sink = sink().then(|| std::sync::Arc::new(DirSink::new(sink_dir(Path::new(&a[2])), Duration::ZERO, Duration::ZERO)) as std::sync::Arc<dyn LogSink>);
    magpiedb::upgrade::rebuild_same(&a[2], &Options { log_sink, ..base_opts() })?;
    Ok(())
}

fn child_crash(a: &[String]) -> R<()> {
    let (dir, mut k, mut j): (&str, u64, usize) = (&a[2], a[3].parse()?, a[4].parse()?);
    let slow = Duration::from_millis(std::env::var("STRESS_SINK_SLOW_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    let linger = Duration::from_millis(std::env::var("STRESS_SINK_LINGER_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    let log_sink = sink().then(|| std::sync::Arc::new(DirSink::new(sink_dir(Path::new(dir)), slow, linger)) as std::sync::Arc<dyn LogSink>);
    let in_groups: Option<u64> = std::env::var("STRESS_GROUPS").ok().and_then(|v| v.parse().ok());
    testing::BULK.set(in_groups.map(groups));
    let st = Store::open(dir, Options { commit_interval: Some(Duration::from_millis(200)), log_sink, ..base_opts() })?;
    let mut out = std::io::stdout();
    // The groups at the last commit that this child saw (by the count of spans that a commit holds).
    let (mut at_commit, mut committed) = (0, st.span_count());
    let mut groups = 0;
    while groups < 150 {
        let ops = crash_ops(k);
        let len = ops.len();
        for (jj, op) in ops.into_iter().enumerate().skip(j) {
            match op {
                Op::Write(v) => st.write(v)?,
                Op::Upsert(v) => st.upsert(v)?,
                Op::Scores(v) => st.write_scores(v)?,
                Op::Delete(id) => {
                    st.delete_trace(&id)?;
                    0
                }
                Op::Drop(cutoff) => {
                    st.drop_before(cutoff)?;
                    0
                }
                Op::DeleteTraces(what) => {
                    st.delete_traces(&what)?;
                    0
                }
                Op::Purge => {
                    st.purge_deleted()?;
                    0
                }
                Op::Refused(what) => match st.delete_traces(&what) {
                    Err(magpiedb::Error::InvalidQuery(_)) => 0,
                    other => return Err(format!("group {k}: a delete over the word limit must be refused, got {other:?}").into()),
                },
            };
            // the write call has returned: it is acknowledged
            writeln!(out, "ack {k} {jj} {}", (jj + 1 == len) as u8)?;
            if in_groups.is_some() {
                let made = testing::bulk_counts(&st)[0];
                if st.span_count() != committed {
                    (at_commit, committed) = (made, st.span_count());
                }
                writeln!(out, "groups {made} {}", made - at_commit)?;
            }
            if push_out() > 0 {
                writeln!(out, "tables {} {}", testing::PUSHED_OUT.load(Relaxed), testing::piece_counts(&st)[24])?;
            }
            out.flush()?;
            if base_opts().durability == Durability::None {
                // With no write log only committed data survives. The commit timer only fires when the writer thread has
                // nothing queued (see report), so this child pauses to let it commit.
                thread::sleep(Duration::from_millis(3));
            }
        }
        k += 1;
        j = 0;
        groups += 1;
        thread::sleep(Duration::from_millis(5));
    }
    loop {
        thread::sleep(Duration::from_secs(3600)); // nothing more to write; wait for the kill
    }
}

// ---------- 2. concurrent ----------
fn child_ro(a: &[String]) -> R<()> {
    let st = Store::open(&a[2], Options { read_only: true, ..base_opts() })?;
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let st2 = stop.clone();
    thread::spawn(move || {
        let _ = std::io::stdin().lock().read_line(&mut String::new()); // returns at EOF or on a line
        let mut b = String::new();
        while std::io::stdin().lock().read_line(&mut b).unwrap_or(0) > 0 {}
        st2.store(true, Relaxed);
    });
    let (mut last, mut errs, mut nonmono, mut first_err, mut tick) = (0u64, 0u64, 0u64, String::new(), 0u64);
    let mut out = std::io::stdout();
    while !stop.load(Relaxed) {
        let n = st.span_count();
        if n < last {
            nonmono += 1;
        }
        if n != last {
            let _ = writeln!(out, "seen {n} {}", now_us());
            let _ = out.flush();
            last = n;
        }
        tick += 1;
        if tick % 20 == 0 {
            if let Err(e) = st.count(&words("marker")) {
                errs += 1;
                first_err = e.to_string();
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    println!("{}", json!({"final": last, "errors": errs, "nonmono": nonmono, "first_error": first_err}));
    Ok(())
}

fn concurrent(a: &[String]) -> R<()> {
    let secs = flag(a, "--secs", 60);
    let dir = fresh("concurrent")?;
    let st = Store::open(&dir, base_opts())?;
    st.write(vec![span(0, 500, ""), span(1, 500, ""), span(2, 500, ""), span(3, 500, ""), span(4, 500, "")])?;
    st.commit()?;
    let mut ros = vec![];
    for _ in 0..2 {
        ros.push(Command::new(exe()).args(["child-ro", dir.to_str().unwrap()]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?);
    }
    let seen: Vec<_> = ros.iter_mut().map(|c| {
        let out = c.stdout.take().unwrap();
        thread::spawn(move || {
            let mut ev = vec![];
            let mut fin = Value::Null;
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let p: Vec<&str> = l.split(' ').collect();
                if p[0] == "seen" {
                    ev.push((p[1].parse::<u64>().unwrap(), p[2].parse::<u64>().unwrap()));
                } else {
                    fin = serde_json::from_str(&l).unwrap_or(Value::Null);
                }
            }
            (ev, fin)
        })
    }).collect();
    let sh = Shared::default();
    let stop = AtomicBool::new(false);
    let commits: Mutex<Vec<(u64, u64, u64, u64)>> = Mutex::new(vec![]); // first write, commit start, commit end, cumulative spans
    let werr = AtomicU64::new(0);
    let (mut seq, ticks) = (5u64, secs * 5);
    thread::scope(|sc| {
        for k in 0..4 {
            let (st, stop, sh) = (&st, &stop, &sh);
            sc.spawn(move || reader_loop(st, stop, sh, 10 + k));
        }
        let start = Instant::now();
        for k in 0..ticks {
            sleep_until(start + Duration::from_millis(200 * k));
            let first = now_us();
            for j in 0..10u64 {
                sleep_until(start + Duration::from_millis(200 * k + 18 * j));
                if let Err(e) = st.write((seq..seq + 10).map(|i| span(i, 1000, ""))) {
                    werr.fetch_add(1, Relaxed);
                    sh.err(format!("write: {e}"));
                }
                seq += 10;
            }
            let c0 = now_us();
            if let Err(e) = st.commit() {
                werr.fetch_add(1, Relaxed);
                sh.err(format!("commit: {e}"));
            }
            commits.lock().unwrap().push((first, c0, now_us(), seq));
        }
        thread::sleep(Duration::from_secs(2)); // readers and read-only processes catch up
        stop.store(true, Relaxed);
    });
    let mut ro_json = vec![];
    let mut ro_lag = vec![];
    let mut ro_total = vec![];
    let cm = commits.into_inner().unwrap();
    let mut pass = sh.errs.load(Relaxed) == 0;
    let mut fails = vec![];
    for (mut c, h) in ros.into_iter().zip(seen) {
        drop(c.stdin.take());
        c.wait()?;
        let (ev, fin) = h.join().unwrap();
        for &(first, _, end, cum) in &cm {
            if let Some(&(_, t)) = ev.iter().find(|e| e.0 >= cum) {
                ro_lag.push(t.saturating_sub(end));
                ro_total.push(t.saturating_sub(first));
            } else {
                fails.push(format!("a read-only process never saw count {cum}"));
                break;
            }
        }
        if fin["final"] != seq || fin["errors"] != 0 || fin["nonmono"] != 0 {
            fails.push(format!("read-only process final state: {fin} (writer wrote {seq})"));
        }
        ro_json.push(fin);
    }
    let mut inproc: Vec<u64> = cm.iter().map(|c| c.2 - c.0).collect();
    let mut commit_t: Vec<u64> = cm.iter().map(|c| c.2 - c.1).collect();
    let overruns = cm.windows(2).filter(|w| w[1].0 > w[0].2 + 40_000).count();
    let _ = overruns;
    let late = cm.iter().enumerate().filter(|(k, c)| c.2 > cm[0].0 + 200_000 * (*k as u64 + 1) + 20_000).count();
    let mut by: Vec<Vec<u64>> = vec![vec![]; 5];
    for (k, us) in sh.lat.lock().unwrap().iter() {
        by[*k as usize].push(*us);
    }
    let names = ["count_words", "find_traces", "aggregate", "get_trace", "search"];
    let mut q = serde_json::Map::new();
    let mut all = vec![];
    for (i, v) in by.iter_mut().enumerate() {
        all.extend(v.iter().copied());
        q.insert(names[i].into(), stats(v));
    }
    q.insert("all".into(), stats(&mut all));
    let lag_max = ro_lag.iter().copied().max().unwrap_or(0);
    if lag_max > 3_000_000 {
        fails.push(format!("a read-only process lagged {} ms behind a commit", lag_max / 1000));
    }
    let (f, _) = consistency(&st, &mut rng(5));
    fails.extend(f);
    pass &= fails.is_empty() && werr.load(Relaxed) == 0;
    if sh.errs.load(Relaxed) > 0 {
        fails.push(format!("{} errors, first: {}", sh.errs.load(Relaxed), sh.first_err.lock().unwrap()));
    }
    let v = json!({"pass": pass, "secs": secs, "commits": cm.len(), "final_spans": seq, "commits_late_over_20ms": late,
        "errors": sh.errs.load(Relaxed), "count_went_down": sh.nonmono.load(Relaxed), "failures": fails,
        "commit_ms": stats(&mut commit_t), "in_process_write_to_searchable_of_first_span_in_window": stats(&mut inproc),
        "readonly_commit_to_visible": stats(&mut ro_lag), "readonly_write_to_visible_of_first_span_in_window": stats(&mut ro_total),
        "query_latency": q, "readonly_processes": ro_json, "segments_end": st.segment_count()});
    drop(st);
    finish("concurrent", v, &dir)
}

// ---------- 3. bigspan ----------
fn bigspan(_a: &[String]) -> R<()> {
    let dir = fresh("bigspan")?;
    let ram = avail_ram();
    let mut res = vec![];
    let mut pass = true;
    for (size, n) in [(1u64, 10u64), (10, 10), (50, 10), (200, 1)] {
        if size == 200 && ram < 4 << 30 {
            res.push(json!({"size_mb": 200, "skipped": format!("only {} MB available RAM (free+inactive), need 4096", ram >> 20)}));
            continue;
        }
        let d = dir.join(format!("s{size}"));
        let (v, code) = run_child(&["child-big".into(), d.to_str().unwrap().into(), s(size), s(n)]);
        pass &= code == 0 && v["pass"] == true;
        let _ = fs::remove_dir_all(&d);
        res.push(if v.is_null() { json!({"size_mb": size, "pass": false, "exit_code": code}) } else { v });
    }
    finish("bigspan", json!({"pass": pass, "available_ram_mb": ram >> 20, "sizes": res}), &dir)
}

fn child_big(a: &[String]) -> R<()> {
    let (dir, size, n): (&str, usize, u64) = (&a[2], a[3].parse()?, a[4].parse()?);
    let tail = " omega needle zeta";
    let len = size << 20;
    let st = Store::open(dir, base_opts())?;
    let t = Instant::now();
    for i in 0..n {
        st.write(vec![span(i, len, tail)])?;
    }
    st.commit()?;
    let index_s = t.elapsed().as_secs_f64();
    let peak_index = peak_rss();
    let mut f = vec![];
    let c = |fl: Filter| st.count(&fl).map_err(|e| e.to_string());
    let ph = |t: &str| Filter { text: Some(Text::phrase(t)), ..Default::default() };
    for (what, got, want) in [
        ("word at the very end", c(words("zeta")), n),
        ("phrase at the end", c(ph("omega needle zeta")), n),
        ("reversed phrase", c(ph("zeta needle omega")), 0),
        ("unique token of span 0", c(words("u0")), 1),
    ] {
        if got != Ok(want) {
            f.push(format!("{what}: got {got:?}, want {want}"));
        }
    }
    let t = Instant::now();
    let mut got = 0u64;
    for tid in 0..=((n - 1) / 5) {
        for sp in st.get_trace(&format!("t{tid}"))? {
            let seq: u64 = sp.span_id[1..].parse()?;
            if sp.input != text(len, seq, tail) {
                f.push(format!("span s{seq}: stored input differs ({} bytes, expected about {len})", sp.input.len()));
            }
            got += 1;
        }
    }
    if got != n {
        f.push(format!("get_trace returned {got} spans, expected {n}"));
    }
    let get_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("{}", json!({"size_mb": size, "spans": n, "pass": f.is_empty(), "failures": f, "index_and_commit_s": index_s,
        "get_trace_all_ms": get_ms, "peak_rss_mb_after_commit": mb(peak_index), "peak_footprint_mb": mb(peak_foot()), "peak_rss_mb_end": mb(peak_rss()), "disk_mb": mb(st.disk_bytes()?)}));
    drop(st);
    Ok(())
}

// ---------- 3b. bigtrace: one trace of 30,000 spans, one of 100,000, one span of 30 MB ----------
/// Spans of the big trace in one batch, batches between two commits, and the page size of the list walk.
const BIG_BATCH: u64 = 100;
const BIG_COMMIT_EVERY: u64 = 5;
const BIG_PAGE: usize = 1_000;
const BIG_BASE: i64 = 1_700_000_500_000;

/// Bytes of the input of each span of the big trace (a prompt; the same when the span starts and when it ends).
const BIG_INPUT: usize = 2048;

/// Span `i` of the trace of `n` spans (`big<n>`): a tree (the parent of span i is span (i - 1) / 4), two spans
/// per millisecond (so ties go by span id), ids that sort like `i`. So the trace in order is i = 0, 1, 2, ...
fn big_span(n: u64, i: u64, ended: bool) -> Span {
    let mut s = gen_span("big", n, i as u32, ended);
    let old = s.started_at;
    s.input = text(BIG_INPUT, i, "");
    if workload() == Workload::RepeatedHistory && i > 0 {
        // The message of its parent again (each span has up to 4 children), then its own.
        let mut h = history_msg(BIG_INPUT, (i - 1) / 4);
        h.push_str(&s.input);
        s.input = h;
    }
    s.span_id = format!("s{i:06}");
    s.parent_span_id = (i > 0).then(|| format!("s{:06}", (i - 1) / 4));
    s.started_at = BIG_BASE + (i / 2) as i64;
    s.ended_at = s.ended_at.map(|e| s.started_at + (e - old));
    s
}
/// The small trace written next to batch `b` of the big trace: 4 spans.
fn other_trace(b: u64) -> Vec<Span> {
    (0..4).map(|i| gen_span("o", b, i, true)).collect()
}
/// The row of the light list that a span must give.
fn light(s: &Span) -> TraceSpan {
    TraceSpan {
        span_id: s.span_id.clone(),
        parent_span_id: s.parent_span_id.clone(),
        name: s.name.clone(),
        kind: s.kind.clone(),
        model: s.model.clone(),
        started_at: s.started_at,
        ended_at: s.ended_at,
        has_error: s.has_error(),
        input_tokens: s.input_tokens,
        output_tokens: s.output_tokens,
        cost: s.cost,
        cache_read_tokens: s.cache_read_tokens,
        cache_write_tokens: s.cache_write_tokens,
        reasoning_tokens: s.reasoning_tokens,
        time_to_first_token_ms: s.time_to_first_token_ms,
        input_cost: s.input_cost,
        output_cost: s.output_cost,
    }
}
/// Bytes of a value as JSON, without building the text.
fn json_bytes(v: &impl serde::Serialize) -> u64 {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len() as u64;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    serde_json::to_writer(&mut c, v).unwrap();
    c.0
}
/// "AC Power" or "Battery Power" (macOS `pmset`); "unknown" elsewhere.
fn power() -> String {
    let o = Command::new("pmset").args(["-g", "batt"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    o.split('\'').nth(1).unwrap_or("unknown").to_string()
}

/// Each step runs in a process of its own, so its peak memory (the kernel's highest `phys_footprint` of the process)
/// is the cost of that step alone, on a store that was closed and opened again.
fn bigtrace(a: &[String]) -> R<()> {
    // `--sizes 30000,100000` and `--span-mb 30` (the defaults, F35): smaller only for a dry run of a harness, never a
    // result (the result says which sizes ran).
    let sizes: Vec<u64> = sflag(a, "--sizes").unwrap_or("30000,100000").split(',').map(|x| x.parse().expect("--sizes: numbers")).collect();
    let span_mb: u64 = flag(a, "--span-mb", 30);
    let dir = fresh("bigtrace")?;
    let ac = power() == "AC Power";
    let mut pass = true;
    let mut run = |step: &str, d: &Path, n: u64| -> Value {
        // The child gets `--pieces` and the workload of this run (gate 6): it opens its store and makes its texts the same way.
        let mut args: Vec<String> = vec!["child-bigtrace".into(), step.into(), d.to_str().unwrap().into(), s(n), "--span-mb".into(), s(span_mb)];
        args.extend(child_flags());
        let (mut v, code) = run_child(&args);
        pass &= code == 0 && v["pass"] == true;
        eprintln!("bigtrace {n} {step}: {} ms (a time on this machine now, not a result){}", v["ms"], if v["pass"] == true { "" } else { "  FAILED" });
        match v.as_object_mut() {
            None => json!({"pass": false, "exit_code": code}),
            Some(o) => {
                if !ac {
                    o.remove("ms"); // on battery a time is not a result (AGENTS.md rule 2)
                }
                v
            }
        }
    };
    let mut traces = vec![];
    let mut pointer_fail = false;
    for &n in &sizes {
        let d = dir.join(format!("t{n}"));
        let mut r = json!({"spans": n});
        for step in ["write", "open", "list", "pages", "get_span", "get_trace", "summary", "export", "delete"] {
            r[step] = run(step, &d, n);
        }
        let _ = fs::remove_dir_all(&d);
        // Gate 6: the repeated-history texts with pieces must make pointers, or the case measures nothing of pieces.
        if pieces() && workload() == Workload::RepeatedHistory && r["write"]["writer_counts"]["pieces"]["texts with a pointer"].as_u64().unwrap_or(0) == 0 {
            eprintln!("bigtrace {n}: --pieces with --workload repeated-history made no text with a pointer");
            r["no_pointer_with_pieces"] = true.into();
            pointer_fail = true;
        }
        traces.push(r);
    }
    let d = dir.join("span");
    let mut one = json!({"span_mb": span_mb});
    for step in ["span-write", "open", "span-find", "span-get", "span-list", "span-export"] {
        one[step] = run(step, &d, 0);
    }
    pass &= !pointer_fail;
    let v = json!({"pass": pass, "power": power(), "times_in_file": ac, "batch_spans": BIG_BATCH, "batches_per_commit": BIG_COMMIT_EVERY, "page_rows": BIG_PAGE,
        "pieces": pieces(), "workload": workload().name(), "writer_bytes": writer_bytes(), "sizes": sizes, "default_sizes": sizes == [30_000, 100_000] && span_mb == 30,
        "span_input_bytes": BIG_INPUT,
        "footprint": "footprint_peak_mb: the highest phys_footprint of the step's process (it opens the store, runs the step, checks every answer). The step 'open' is the store opened and nothing more. footprint_peak_of_the_call_mb, footprint_peak_of_the_export_mb: the same counter read right after the call (or after an export whose chunks are only counted), before the checker makes its own copy of the answer: the store's own cost. footprint_after_the_call_mb: with the answer still held, and with what the allocator has not yet given back.",
        "traces": traces, "span_30mb": one});
    finish("bigtrace", v, &dir)
}

// ---------- 3c. bigtrace-work: what one batch of a growing trace costs the writer, in counts (ANU-64) ----------
/// Span `i` of the work trace: as `big_span`, with a short input (the text plays no part in the counts).
fn work_span(n: u64, i: u64, ended: bool) -> Span {
    let mut s = gen_span("big", n, i as u32, ended);
    let old = s.started_at;
    s.span_id = format!("s{i:06}");
    s.parent_span_id = (i > 0).then(|| format!("s{:06}", (i - 1) / 4));
    s.started_at = BIG_BASE + (i / 2) as i64;
    s.ended_at = s.ended_at.map(|e| s.started_at + (e - old));
    s
}

/// One trace of 10,000, 30,000 and 100,000 spans, alone in a store, written in batches of `BIG_BATCH` with a commit
/// per batch and per 10 batches. Counts the writer's work (`magpiedb::testing::WORK`) in the first, the middle and
/// the last commit, and what the cache of span facts holds at the end. No times. Each run is a process of its own.
fn bigtrace_work(a: &[String]) -> R<()> {
    let tag = sflag(a, "--tag").ok_or("bigtrace-work needs --tag <name>: the file is results/bigtrace-work-<name>.json")?;
    let dir = fresh("bigtrace-work")?;
    if has(a, "--rebuild") {
        return bigtrace_rebuild(tag, &dir);
    }
    // (spans, how they are written, batches per commit, Options::trace_cache_spans or 0 for the default)
    let mut cases: Vec<(u64, &str, u64, u64)> = vec![];
    for n in [10_000, 30_000, 100_000] {
        for mode in ["write", "upsert", "upsert-twice"] {
            for every in [1, 10] {
                cases.push((n, mode, every, 0));
            }
        }
    }
    for n in [10_000, 30_000] {
        cases.push((n, "upsert", 1, 1_000)); // the trace does not fit the cache
        cases.push((n, "upsert-root-moves", 1, 0));
    }
    let (mut runs, mut pass) = (vec![], true);
    for (n, mode, every, cache) in cases {
        let d = dir.join("store");
        let (v, code) = run_child(&["child-bigwork".into(), d.to_str().unwrap().into(), s(n), mode.into(), s(every), s(cache)]);
        let _ = fs::remove_dir_all(&d);
        let ok = code == 0 && v["pass"] == true;
        pass &= ok;
        eprintln!("bigtrace-work {n} {mode}, commit per {every} batches, cache {cache}: last commit {}{}", v["last_commit"], if ok { "" } else { "  FAILED" });
        runs.push(if v.is_object() { v } else { json!({"pass": false, "exit_code": code, "spans": n, "mode": mode}) });
    }
    let _ = fs::remove_dir_all(&dir);
    let v = json!({"name": format!("bigtrace-work-{tag}"), "pass": pass, "batch_spans": BIG_BATCH, "times_in_file": false,
        "what": "One trace alone in a store, written in batches with a commit every `batches_per_commit` batches. first_commit, middle_commit, last_commit: the work of the writer for the batches of that commit and the commit itself, by the counters of magpiedb::testing::WORK. total: the whole run. After the run the trace summary was checked against one computed from the spans.",
        "modes": {"write": "each span once, by write", "upsert": "each span once, by upsert",
            "upsert-twice": "as the big-trace test (F35): every 4th span by upsert when it starts and again in the next batch when it ends",
            "upsert-root-moves": "each span once by upsert; from the second batch on, each batch also has the root span again with a later start"},
        "counters": testing::WORK_NAMES,
        "cache": "cache_spans, cache_bytes: what the cache of span facts held after the last commit (structs, strings and tables by capacity; not what the allocator adds per block). The lists are counted with the room they have, not with what they use: an upper bound (the test cache_memory of magpiedb gives the memory in use). footprint_mb: phys_footprint of the process then, one reading with the index writers and their merges in it: the same run gave 53 to 79 MB in three tries, so it is not a number to compare runs with.",
        "runs": runs});
    fs::write(out_file().unwrap_or_else(|| root().join("../results").join(format!("bigtrace-work-{tag}.json"))), serde_json::to_string_pretty(&v)?)?;
    println!("{}", json!({"name": v["name"], "pass": pass, "runs": v["runs"].as_array().map_or(0, Vec::len)}));
    std::process::exit(if pass { 0 } else { 1 });
}

/// `bigtrace-work --rebuild`: `a_trace_of_100000_spans_work_count` of docs/DESIGN-PIECES.md 12.2, in its form for
/// gate 3a (no pointer). One trace of 10,000 and of 100,000 spans in one hour, alone in a store, committed with no
/// rebuild; then one more span of the trace is written to that hour with the hook `testing::DIRTY` on, and the
/// commit rebuilds the hour: one delete, and every document of it again. Counted: what the rebuild did
/// (`testing::REBUILD_NAMES`) and the work of the writer in that commit (`testing::WORK`). The column visits and
/// the stored documents read must be the documents of the hour, each once. The last three cases open their store
/// with `Options::pieces` (the child gets `--pieces`), so the hour has pointers (change 3b-2), with the rebuild's
/// cache of pieces at 32 MB (the design), at 64 KB and at 1 GB (`testing::REBUILD_CACHE`): the counts of 5.1 and
/// its rules (column visits are the documents of the hour; cache misses at most the owner documents asked for, and
/// with a cache that holds the text of the hour at most the documents of the hour; nothing asked with no pointer).
fn bigtrace_rebuild(tag: &str, dir: &Path) -> R<()> {
    let (mut runs, mut pass) = (vec![], true);
    for (n, with_pieces, cache) in [(10_000u64, false, 0usize), (100_000, false, 0), (100_000, true, 0), (100_000, true, 64 << 10), (100_000, true, 1 << 30)] {
        let d = dir.join("store");
        let mut cmd = Command::new(exe());
        cmd.args(["child-bigrebuild", d.to_str().unwrap(), &s(n), &cache.to_string()]).stderr(Stdio::inherit());
        if with_pieces {
            cmd.arg("--pieces");
        }
        let o = cmd.output()?;
        let _ = fs::remove_dir_all(&d);
        let line = String::from_utf8_lossy(&o.stdout).lines().rev().find(|l| l.starts_with('{')).map(str::to_owned).unwrap_or_default();
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let ok = o.status.code() == Some(0) && v["pass"] == true;
        pass &= ok;
        eprintln!("bigtrace-work --rebuild {n} spans, pieces {with_pieces}, rebuild cache {cache}: {} {}{}", v["rebuild"], v["owners_in_the_rebuild"], if ok { "" } else { "  FAILED" });
        runs.push(if v.is_object() { v } else { json!({"pass": false, "exit_code": o.status.code(), "spans": n, "cut_texts": with_pieces, "pieces": with_pieces}) });
    }
    let _ = fs::remove_dir_all(dir);
    let v = json!({"name": format!("bigtrace-work-{tag}"), "pass": pass, "batch_spans": BIG_BATCH, "power": power(),
        "what": "a_trace_of_100000_spans_work_count (docs/DESIGN-PIECES.md 12.2; gate 3a: no pointer; gate 3b, change 3b-2: with pieces, pointers). One trace in one hour, alone in a store, written with no rebuild. Then one more span of the trace, with the test hook testing::DIRTY on: the commit rebuilds the hour. rebuild: the counts of that one rebuild (magpiedb::testing::REBUILD_NAMES). pieces_of_the_load: magpiedb::testing::PIECE_NAMES of the store after the load. owners_in_the_rebuild: magpiedb::testing::OWNER_NAMES of the rebuild commit (5.1), with the cache of pieces of the rebuild at rebuild_cache_bytes (0: the design's 32 MB). writer_work_in_the_rebuild_commit: magpiedb::testing::WORK for that commit. After it the trace summary and the session row were checked, and every span was read.",
        "rough_clock": "rebuild_commit_rough_ms is one reading of a wall clock around the commit that rebuilds, on a machine that was not kept quiet: for the direction only, never a result to compare.",
        "runs": runs});
    fs::write(out_file().unwrap_or_else(|| root().join("../results").join(format!("bigtrace-work-{tag}.json"))), serde_json::to_string_pretty(&v)?)?;
    println!("{}", json!({"name": v["name"], "pass": pass, "runs": v["runs"].as_array().map_or(0, Vec::len)}));
    std::process::exit(if pass { 0 } else { 1 });
}

fn child_bigrebuild(a: &[String]) -> R<()> {
    let (dir, n, cache): (&str, u64, usize) = (&a[2], a[3].parse()?, a[4].parse()?);
    testing::REBUILD_CACHE.store(cache, std::sync::atomic::Ordering::Relaxed);
    // The store keeps references (the hook is on at the open); the hook is turned off for the load.
    testing::DIRTY.set(1);
    let st = Store::open(dir, Options { commit_interval: None, durability: Durability::None, pieces: pieces(), ..Options::default() })?;
    testing::dirty(&st, 0);
    let mut live: Vec<Span> = (0..n).map(|i| work_span(n, i, true)).collect();
    let hours: HashSet<i64> = live.iter().map(|s| s.started_at.div_euclid(HOUR)).collect();
    for (b, batch) in live.chunks(BIG_BATCH as usize).enumerate() {
        st.write(batch.to_vec())?;
        if b % 10 == 9 {
            st.commit()?;
        }
    }
    st.commit()?;
    let before = (testing::rebuild_counts(&st), testing::work_now(), st.segments()?.iter().filter(|x| x.index == "spans").count());
    let (load, owners_before) = (testing::piece_counts(&st), testing::owner_counts(&st));
    // The rebuild: one new span of the trace in the hour.
    testing::dirty(&st, 1);
    let mut new = work_span(n, n, true);
    new.started_at = live[0].started_at + 1;
    new.ended_at = Some(new.started_at + 1);
    live.push(new.clone());
    st.write(vec![new])?;
    let t = Instant::now();
    st.commit()?;
    let rough_ms = t.elapsed().as_secs_f64() * 1000.0;
    let (rebuilt, work) = (testing::rebuild_counts(&st), testing::work_now());
    let count = |i: usize| rebuilt[i] - before.0[i];
    let owners: Vec<u64> = testing::owner_counts(&st).iter().zip(owners_before).map(|(a, b)| a - b).collect();
    let mut f: Vec<String> = vec![];
    // The rules of 5.1. (Column visits: the documents of the hour, checked below with the counts of the rebuild.)
    if owners[3] > owners[2] {
        f.push(format!("cache misses {} above the owner documents asked for {}", owners[3], owners[2]));
    }
    if load[1] == 0 && owners[2] > 0 {
        f.push(format!("no text has a pointer, and {} owner documents were asked for", owners[2]));
    }
    if pieces() && load[1] == 0 {
        f.push("the store with pieces made no pointer: the case has nothing to count".to_string());
    }
    if cache >= 1 << 30 && owners[3] > n + 1 {
        f.push(format!("with a cache of 1 GB: {} cache misses, above the {} documents of the hour", owners[3], n + 1));
    }
    if hours.len() != 1 {
        f.push(format!("the spans of the trace start in {} hours, the case is one hour", hours.len()));
    }
    // trace hours rebuilt, copies, pending spans, column visits, stored documents read
    let (got, want) = ([count(1), count(2), count(3), count(6), count(7)], [1, n, 1, n, n]);
    if got != want {
        f.push(format!("the counts of the rebuild (trace hours rebuilt, copies of committed documents, pending spans, column visits, stored documents read): {got:?}, expected {want:?}"));
    }
    let text_bytes: u64 = live.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum();
    if count(8) != text_bytes {
        f.push(format!("bytes put together: {}, the texts of the spans have {text_bytes}", count(8)));
    }
    let found = st.find_traces(&TraceQuery { limit: 5, ..Default::default() })?;
    let want = expect_ref(&format!("big{n}"), &live);
    if found.count != 1 || found.traces.first() != Some(&want) {
        f.push(format!("the trace summary: {:?} (count {}), expected {want:?}", found.traces.first(), found.count));
    }
    let row = st.get_session(want.session_id.as_deref().unwrap_or(""))?.map(|s| (s.session.trace_count, s.session.span_count, s.session.cost_nanos));
    if row != Some((1, n + 1, want.cost_nanos)) {
        f.push(format!("the session row: {row:?}, expected 1 trace, {} spans, {} nano-dollars", n + 1, want.cost_nanos));
    }
    // Every span, as it was written: the export of the store against the spans.
    let mut exported: Vec<Span> = Vec::with_capacity(live.len());
    for chunk in st.export(&ExportQuery::default())? {
        for line in chunk?.lines() {
            exported.push(serde_json::from_str(line)?);
        }
    }
    let key = |s: &Span| (s.started_at, s.span_id.clone());
    exported.sort_by_key(key);
    live.sort_by_key(key);
    if exported != live {
        let at = exported.iter().zip(&live).position(|(a, b)| a != b);
        f.push(format!("the export has {} spans, written {}; the first that differs: {:?}", exported.len(), live.len(), at.map(|i| &live[i].span_id)));
    }
    let named = |names: &[&str], v: Vec<u64>| -> Value { names.iter().zip(v).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>().into() };
    println!("{}", json!({"pass": f.is_empty(), "failures": f, "spans": n, "cut_texts": pieces(), "pieces": pieces(), "text_bytes_of_the_hour": text_bytes,
        "span_segments_before_the_rebuild": before.2, "span_segments_after": st.segments()?.iter().filter(|x| x.index == "spans").count(),
        "rebuild": named(&testing::REBUILD_NAMES, (0..rebuilt.len()).map(count).collect()),
        "rebuild_cache_bytes": cache,
        "pieces_of_the_load": named(&testing::PIECE_NAMES, load.to_vec()),
        "owners_in_the_rebuild": named(&testing::OWNER_NAMES, owners),
        "writer_work_in_the_rebuild_commit": named(&testing::WORK_NAMES, (0..8).map(|i| work[i] - before.1[i]).collect()),
        "rebuild_commit_rough_ms": rough_ms}));
    st.close()?;
    Ok(())
}

fn child_bigwork(a: &[String]) -> R<()> {
    let (dir, n, mode, every, cache): (&str, u64, &str, u64, usize) = (&a[2], a[3].parse()?, &a[4], a[5].parse()?, a[6].parse()?);
    let mut opts = Options { commit_interval: None, durability: Durability::None, pieces: pieces(), ..Options::default() };
    if cache > 0 {
        opts.trace_cache_spans = cache;
    }
    let st = Store::open(dir, opts)?;
    let batches = n.div_ceil(BIG_BATCH);
    let named = |w: [u64; 8]| -> Value { testing::WORK_NAMES.iter().zip(w).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>().into() };
    let (start, mut at, mut commits) = (testing::work_now(), testing::work_now(), Vec::<[u64; 8]>::new());
    // What the trace must hold at the end: the last version of each span.
    let mut live: Vec<Span> = (0..n).map(|i| work_span(n, i, true)).collect();
    let mut open = Vec::<u64>::new();
    let mut versions = 0u64;
    for b in 0..batches {
        let mut spans: Vec<Span> = open.drain(..).map(|i| work_span(n, i, true)).collect();
        for i in b * BIG_BATCH..((b + 1) * BIG_BATCH).min(n) {
            let twice = mode == "upsert-twice" && i % 4 == 0;
            spans.push(work_span(n, i, !twice));
            if twice {
                open.push(i);
            }
        }
        if mode == "upsert-root-moves" && b > 0 {
            live[0].started_at = BIG_BASE + b as i64;
            spans.push(live[0].clone());
        }
        versions += spans.len() as u64;
        match mode {
            "write" => st.write(spans)?,
            _ => st.upsert(spans)?,
        };
        if b % every == every - 1 {
            if b + every >= batches {
                testing::MEASURE_CACHE.store(true, Relaxed);
            }
            st.commit()?;
            let now = testing::work_now();
            commits.push(std::array::from_fn(|i| now[i] - at[i]));
            at = now;
        }
    }
    // The spans that are still open (upsert-twice), and the batches after the last full commit.
    versions += open.len() as u64;
    st.upsert(open.drain(..).map(|i| work_span(n, i, true)))?;
    st.commit()?;
    let end = testing::work_now();
    let footprint = mb(rss_now());
    let [cache_spans, cache_bytes] = [0, 1].map(|i| testing::CACHE_HELD[i].load(Relaxed));
    // The counts are of a store with the right answer only.
    let mut f: Vec<String> = vec![];
    let got = st.find_traces(&TraceQuery { limit: 5, ..Default::default() })?;
    let want = expect_ref(&format!("big{n}"), &live);
    if got.count != 1 || got.traces.first() != Some(&want) {
        f.push(format!("the trace summary: {:?} (count {}), expected {want:?}", got.traces.first(), got.count));
    }
    if st.span_count() != n {
        f.push(format!("{} spans in the store, expected {n}", st.span_count()));
    }
    let row = st.get_session(want.session_id.as_deref().unwrap_or(""))?.map(|s| (s.session.trace_count, s.session.span_count, s.session.cost_nanos));
    if row != Some((1, n, want.cost_nanos)) {
        f.push(format!("the session row: {row:?}, expected 1 trace, {n} spans, {} nano-dollars", want.cost_nanos));
    }
    let w = commits.len();
    println!("{}", json!({"pass": f.is_empty(), "failures": f, "spans": n, "mode": mode, "batches": batches, "batches_per_commit": every, "commits_counted": w,
        "trace_cache_spans": if cache > 0 { json!(cache) } else { json!("default") }, "span_versions_written": versions,
        "first_commit": named(commits[0]), "middle_commit": named(commits[w / 2]), "last_commit": named(commits[w - 1]),
        "total": named(std::array::from_fn(|i| end[i] - start[i])),
        "cache_spans": cache_spans, "cache_bytes": cache_bytes, "cache_bytes_per_span": if cache_spans > 0 { json!(cache_bytes / cache_spans) } else { Value::Null },
        "footprint_mb": footprint, "summary_checked": true}));
    st.close()?;
    Ok(())
}

/// What the store must hold after the write step for the trace of `n` spans: every trace with its spans (as
/// `get_trace` returns them) and its scores.
fn big_expect(n: u64) -> std::collections::HashMap<String, Exp> {
    let mut m = std::collections::HashMap::new();
    let mut score = gen_score(n, "big", 0.5);
    score.span_id = Some("s000007".into());
    m.insert(format!("big{n}"), Exp { spans: (0..n).map(|i| big_span(n, i, true)).collect(), scores: vec![gen_score(n, "big", 1.0), score] });
    for b in 0..n.div_ceil(BIG_BATCH) {
        let mut spans = other_trace(b);
        spans.sort_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)));
        m.insert(format!("o{b}"), Exp { spans, scores: if b % 10 == 0 { vec![gen_score(b, "o", 0.25)] } else { vec![] } });
    }
    for e in m.values_mut() {
        sort_scores(&mut e.scores);
    }
    m
}

fn child_bigtrace(a: &[String]) -> R<()> {
    let (step, dir, n): (&str, &str, u64) = (&a[2], &a[3], a[4].parse()?);
    let big = format!("big{n}");
    let batches = n.div_ceil(BIG_BATCH);
    let read_only = Options { read_only: true, ..base_opts() };
    // No commit timer: the step commits where it says, so every run makes the same commits.
    let writer = Options { commit_interval: None, ..base_opts() };
    let mut f: Vec<String> = vec![];
    let mut out = json!({});
    let t = Instant::now();
    let mut bad = |m: String| {
        if f.len() < 6 {
            f.push(m);
        }
    };
    let tail = " omega needle zeta";
    let big_len = (flag(a, "--span-mb", 30) as usize) << 20;
    match step {
        // As a live agent writes it: batches by `upsert`, every 4th span first when it starts and again in the next
        // batch when it ends, a small trace of another agent with each batch, a commit every few batches.
        "write" => {
            let st = Store::open(dir, writer)?;
            let (mut open, mut calls, mut commits, mut text) = (Vec::<u64>::new(), 0u64, 0u64, 0u64);
            for b in 0..batches {
                let mut spans: Vec<Span> = open.drain(..).map(|i| big_span(n, i, true)).collect();
                for i in b * BIG_BATCH..((b + 1) * BIG_BATCH).min(n) {
                    spans.push(big_span(n, i, i % 4 != 0));
                    if i % 4 == 0 {
                        open.push(i);
                    }
                }
                calls += spans.len() as u64;
                st.upsert(spans)?;
                st.write(other_trace(b))?;
                if b % 10 == 0 {
                    st.write_scores(vec![gen_score(b, "o", 0.25)])?;
                }
                if b % BIG_COMMIT_EVERY == BIG_COMMIT_EVERY - 1 {
                    st.commit()?;
                    commits += 1;
                }
            }
            calls += open.len() as u64;
            st.upsert(open.drain(..).map(|i| big_span(n, i, true)))?;
            let mut on_span = gen_score(n, "big", 0.5);
            on_span.span_id = Some("s000007".into());
            st.write_scores(vec![gen_score(n, "big", 1.0), on_span])?;
            st.commit()?;
            commits += 1;
            for i in 0..n {
                let s = big_span(n, i, true);
                text += (s.input.len() + s.output.len()) as u64;
            }
            // The texts of the small traces too (row F4: the store's bytes per raw text byte of all it holds).
            let other_text: u64 = (0..batches).flat_map(other_trace).map(|s| (s.input.len() + s.output.len()) as u64).sum();
            if (st.span_count(), st.trace_count()) != (n + batches * 4, batches + 1) {
                bad(format!("after the load: {} spans, {} traces; expected {} and {}", st.span_count(), st.trace_count(), n + batches * 4, batches + 1));
            }
            out = json!({"spans_in_trace": n, "span_versions_written": calls, "batches": batches, "commits": commits, "other_traces": batches, "other_spans": batches * 4,
                "text_bytes_of_trace": text, "text_bytes_written": text + other_text, "segments_before_close": st.segment_count(), "pieces": pieces(), "workload": workload().name(),
                "writer_bytes": writer_bytes(), "writer_counts": writer_counts(&st), "budget": testing::ledger(&st)});
            st.close()?;
            let st = Store::open(dir, read_only)?;
            out["segments"] = st.segment_count().into();
            let disk = st.disk_bytes()?;
            out["disk_mb"] = mb(disk).into();
            out["disk_bytes"] = disk.into();
        }
        "open" => {
            let st = Store::open(dir, read_only)?;
            out = json!({"spans_in_store": st.span_count(), "segments": st.segment_count()});
        }
        // The whole light list in one call.
        "list" => {
            let st = Store::open(dir, read_only)?;
            let open_mb = mb(rss_now());
            let p = st.trace_spans(&TraceSpansQuery { trace_id: big.clone(), limit: n as usize + 10, cursor: None })?;
            let (held_mb, call_mb) = (mb(rss_now()), mb(peak_foot()));
            if p.count != n || p.spans.len() as u64 != n || p.next_cursor.is_some() {
                bad(format!("count {}, {} rows, cursor {:?}; expected {n} rows and no cursor", p.count, p.spans.len(), p.next_cursor));
            }
            for (i, row) in p.spans.iter().enumerate() {
                let want = light(&big_span(n, i as u64, true));
                if *row != want {
                    bad(format!("row {i}: {row:?}, expected {want:?}"));
                }
            }
            let with_parent = p.spans.iter().filter(|r| r.parent_span_id.is_some()).count();
            out = json!({"rows": p.spans.len(), "rows_checked": p.spans.len(), "stored_spans_read_for_the_parent_id": with_parent, "json_bytes": json_bytes(&p),
                "footprint_after_open_mb": open_mb, "footprint_after_the_call_mb": held_mb, "footprint_peak_of_the_call_mb": call_mb});
        }
        // The list as a screen reads it: pages of 1,000 by cursor. Every row of every page is checked.
        "pages" => {
            let st = Store::open(dir, read_only)?;
            let mut q = TraceSpansQuery { trace_id: big.clone(), limit: BIG_PAGE, cursor: None };
            let (mut i, mut pages, mut largest) = (0u64, 0u64, 0u64);
            loop {
                let p = st.trace_spans(&q)?;
                pages += 1;
                largest = largest.max(json_bytes(&p));
                if p.count != n || (p.spans.len() != BIG_PAGE && p.next_cursor.is_some()) || p.spans.is_empty() {
                    bad(format!("page {pages}: count {}, {} rows, cursor {}", p.count, p.spans.len(), p.next_cursor.is_some()));
                }
                for row in &p.spans {
                    let want = light(&big_span(n, i, true));
                    if *row != want {
                        bad(format!("page {pages}, row {i}: {row:?}, expected {want:?}"));
                    }
                    i += 1;
                }
                match p.next_cursor {
                    Some(c) if pages <= n => q.cursor = Some(c),
                    Some(_) => {
                        bad("the pages do not end".into());
                        break;
                    }
                    None => break,
                }
            }
            if i != n || pages != n.div_ceil(BIG_PAGE as u64) {
                bad(format!("{i} rows in {pages} pages; expected {n} rows in {} pages", n.div_ceil(BIG_PAGE as u64)));
            }
            out = json!({"pages": pages, "rows_checked": i, "largest_page_json_bytes": largest});
        }
        // The text of single steps, without the trace.
        "get_span" => {
            let st = Store::open(dir, read_only)?;
            let ids = [0, 1, n / 2, n - 1];
            for i in ids {
                let want = big_span(n, i, true);
                match st.get_span(&big, &want.span_id)? {
                    Some(got) if got == want => {}
                    got => bad(format!("get_span({i}): {got:?}, expected {want:?}")),
                }
            }
            if st.get_span(&big, "nope")?.is_some() || st.get_span("nope", "s000001")?.is_some() {
                bad("get_span of a span that is not there gave a span".into());
            }
            out = json!({"spans_fetched": ids.len()});
        }
        // What the light list is for: the whole trace in one answer.
        "get_trace" => {
            let st = Store::open(dir, read_only)?;
            let open_mb = mb(rss_now());
            let spans = st.get_trace(&big)?;
            let (held_mb, call_mb) = (mb(rss_now()), mb(peak_foot()));
            if spans.len() as u64 != n {
                bad(format!("get_trace: {} spans, expected {n}", spans.len()));
            }
            let mut text = 0u64;
            for (i, sp) in spans.iter().enumerate() {
                text += (sp.input.len() + sp.output.len()) as u64;
                let want = big_span(n, i as u64, true);
                if *sp != want {
                    bad(format!("span {i}: {sp:?}, expected {want:?}"));
                }
            }
            out = json!({"spans": spans.len(), "spans_checked": spans.len(), "text_bytes": text, "json_bytes": json_bytes(&spans),
                "footprint_after_open_mb": open_mb, "footprint_after_the_call_mb": held_mb, "footprint_peak_of_the_call_mb": call_mb});
        }
        // Every trace summary (one list query and one by id), every span and score, every session row, and the
        // row of the big trace in a list with previews. The step holds the expected store: its memory is not a result.
        "summary" => {
            let st = Store::open(dir, read_only)?;
            let exp = big_expect(n);
            let ids: Vec<String> = exp.keys().cloned().collect();
            let total: u64 = exp.values().map(|e| e.spans.len() as u64).sum();
            let ex = |i: usize| Exp { spans: exp[&ids[i]].spans.clone(), scores: exp[&ids[i]].scores.clone() };
            for m in verify(&st, &ids, &ex, total, &["nope".to_string()], ids.len()) {
                bad(m);
            }
            let traces: std::collections::HashMap<String, Vec<Span>> = exp.iter().map(|(k, e)| (k.clone(), e.spans.clone())).collect();
            if let Some(m) = check_sessions(&st, &traces) {
                bad(m);
            }
            // The list of the traces of the big trace's session, with previews: the big trace's row.
            let session = exp[&big].spans[0].session_id.clone();
            let l = st.find_traces(&TraceQuery { filter: TraceFilter { session_id: session.clone(), ..Default::default() }, sort: Sort::Oldest, limit: 50, preview_chars: Some(40), ..Default::default() })?;
            let root = &exp[&big].spans[0];
            let cut = |t: &str| t.chars().take(40).collect::<String>();
            let want = TraceRef { input_preview: Some(cut(&root.input)), output_preview: Some(cut(&root.output)), ..expect_ref(&big, &exp[&big].spans) };
            let in_session = traces.values().filter(|sp| expect_ref("", sp).session_id == session).count() as u64;
            match l.traces.iter().find(|r| r.trace_id == big) {
                Some(got) if *got == want && l.count == in_session => {}
                got => bad(format!("list row of {big} in session {session:?}: {got:?} (count {}), expected {want:?} (count {in_session})", l.count)),
            }
            let srow = st.get_session(session.as_deref().unwrap_or(""))?.map(|s| s.session);
            out = json!({"traces_checked": ids.len(), "spans_checked": total, "sessions_checked": expect_sessions(&traces).len(),
                "big_trace": {"span_count": want.span_count, "error_count": want.error_count, "input_tokens": want.input_tokens, "output_tokens": want.output_tokens, "cost_nanos": want.cost_nanos},
                "its_session": srow.map(|s| json!({"session_id": s.session_id, "trace_count": s.trace_count, "span_count": s.span_count, "cost_nanos": s.cost_nanos})),
                "footprint_peak_is_of_the_checker": true});
        }
        // The whole store as JSON lines, read chunk by chunk and dropped. Every line is checked.
        "export" => {
            let st = Store::open(dir, read_only)?;
            let open_mb = mb(rss_now());
            // First the export alone, each chunk dropped when the next is asked for: its memory. Then again, checked.
            let (mut bytes, mut chunks, mut largest) = (0u64, 0u64, 0usize);
            for chunk in st.export(&ExportQuery::default())? {
                let chunk = chunk?;
                (chunks, bytes, largest) = (chunks + 1, bytes + chunk.len() as u64, largest.max(chunk.len()));
            }
            let export_mb = mb(peak_foot());
            let (mut lines, mut last, mut of_big) = (0u64, i64::MIN, 0u64);
            for chunk in st.export(&ExportQuery::default())? {
                let chunk = chunk?;
                for line in chunk.split_terminator('\n') {
                    lines += 1;
                    let sp: Span = serde_json::from_str(line)?;
                    if sp.started_at < last {
                        bad(format!("line {lines}: start {} after start {last}", sp.started_at));
                    }
                    last = sp.started_at;
                    let i: u64 = sp.span_id.trim_start_matches('s').parse().unwrap_or(0);
                    let want = if sp.trace_id == big {
                        of_big += 1;
                        big_span(n, i, true)
                    } else {
                        gen_span("o", sp.trace_id[1..].parse()?, i as u32, true)
                    };
                    if sp != want {
                        bad(format!("line {lines}: {sp:?}, expected {want:?}"));
                    }
                }
            }
            if lines != st.span_count() || of_big != n {
                bad(format!("{lines} lines, {of_big} of the big trace; the store has {} spans, the trace {n}", st.span_count()));
            }
            let scores: usize = st.export_scores(&ScoreExportQuery::default())?.map(|c| c.map(|c| c.lines().count())).sum::<Result<usize, _>>()?;
            if scores as u64 != 2 + batches.div_ceil(10) {
                bad(format!("{scores} score lines, expected {}", 2 + batches.div_ceil(10)));
            }
            let (span_segments, most_open) = segments_at_one_moment(&st)?;
            out = json!({"lines": lines, "lines_checked": lines, "bytes": bytes, "chunks": chunks, "largest_chunk_bytes": largest, "score_lines": scores,
                "span_segments": span_segments, "most_span_segments_at_one_moment": most_open,
                "footprint_after_open_mb": open_mb, "footprint_peak_of_the_export_mb": export_mb});
        }
        // Delete the big trace: nothing of it is left, the other traces are as before.
        "delete" => {
            let st = Store::open(dir, writer)?;
            st.delete_trace(&big)?;
            st.commit()?;
            let mut exp = big_expect(n);
            let session = exp[&big].spans[0].session_id.clone();
            exp.remove(&big);
            let ids: Vec<String> = exp.keys().cloned().collect();
            let total: u64 = exp.values().map(|e| e.spans.len() as u64).sum();
            let ex = |i: usize| Exp { spans: exp[&ids[i]].spans.clone(), scores: exp[&ids[i]].scores.clone() };
            for m in verify(&st, &ids, &ex, total, std::slice::from_ref(&big), ids.len()) {
                bad(m);
            }
            let traces: std::collections::HashMap<String, Vec<Span>> = exp.iter().map(|(k, e)| (k.clone(), e.spans.clone())).collect();
            if let Some(m) = check_sessions(&st, &traces) {
                bad(m);
            }
            let of_trace = Filter { trace_id: Some(big.clone()), ..Default::default() };
            let list = st.trace_spans(&TraceSpansQuery { trace_id: big.clone(), limit: 10, cursor: None })?;
            let left = (st.count(&of_trace)?, list.count, list.spans.len(), st.get_span(&big, "s000000")?.is_some(), st.get_span(&big, "s000007")?.is_some());
            if left != (0, 0, 0, false, false) {
                bad(format!("after the delete: (count, list count, list rows, root, span 7) = {left:?}"));
            }
            let exported: usize = st.export(&ExportQuery { filter: of_trace })?.map(|c| c.map(|c| c.lines().count())).sum::<Result<usize, _>>()?;
            let all: usize = st.export(&ExportQuery::default())?.map(|c| c.map(|c| c.lines().count())).sum::<Result<usize, _>>()?;
            let score_lines: usize = st.export_scores(&ScoreExportQuery::default())?.map(|c| c.map(|c| c.lines().count())).sum::<Result<usize, _>>()?;
            if (exported, all as u64, score_lines as u64) != (0, total, batches.div_ceil(10)) {
                bad(format!("export after the delete: {exported} lines of the trace, {all} lines in all (expected {total}), {score_lines} scores (expected {})", batches.div_ceil(10)));
            }
            let srow = st.get_session(session.as_deref().unwrap_or(""))?.map(|s| s.session);
            out = json!({"spans_left_of_the_trace": left.0, "spans_in_store": st.span_count(), "traces_in_store": st.trace_count(), "traces_checked": ids.len(),
                "its_session_after": srow.map(|s| json!({"session_id": s.session_id, "trace_count": s.trace_count, "span_count": s.span_count}))});
            st.close()?;
            out["disk_mb_after_close"] = mb(Store::open(dir, read_only)?.disk_bytes()?).into();
        }
        // One span of 30 MB (s7 of trace t1, a child of s5) between spans of 1 KB.
        "span-write" => {
            let st = Store::open(dir, writer)?;
            for seq in 0..10u64 {
                st.upsert(vec![if seq == 7 { span(seq, big_len, tail) } else { span(seq, 1024, "") }])?;
            }
            st.commit()?;
            out = json!({"spans": 10, "big_span_bytes": span(7, big_len, tail).input.len(), "segments": st.segment_count(), "budget": testing::ledger(&st)});
            st.close()?;
            out["disk_mb"] = mb(Store::open(dir, read_only)?.disk_bytes()?).into();
        }
        // Found by words at its very end.
        "span-find" => {
            let st = Store::open(dir, read_only)?;
            let phrase = |t: &str| Filter { text: Some(Text::phrase(t)), ..Default::default() };
            for (what, got, want) in [
                ("the last word", st.count(&words("zeta"))?, 1),
                ("the phrase at the end", st.count(&phrase("omega needle zeta"))?, 1),
                ("the phrase the other way round", st.count(&phrase("zeta needle omega"))?, 0),
                ("the word of span 7", st.count(&words("u7"))?, 1),
            ] {
                if got != want {
                    bad(format!("{what}: {got}, expected {want}"));
                }
            }
            let hits = st.search(&words("needle zeta"), Sort::Newest, 5)?;
            if hits.len() != 1 || (hits[0].trace_id.as_str(), hits[0].span_id.as_str()) != ("t1", "s7") {
                bad(format!("search for the end of the span: {hits:?}"));
            }
            out = json!({"queries": 5});
        }
        "span-get" => {
            let st = Store::open(dir, read_only)?;
            let open_mb = mb(rss_now());
            let got = st.get_span("t1", "s7")?;
            let (held_mb, call_mb) = (mb(rss_now()), mb(peak_foot()));
            let want = span(7, big_len, tail);
            match &got {
                Some(g) if *g == want => {}
                g => bad(format!("get_span of the 30 MB span: input of {:?} bytes, expected {}", g.as_ref().map(|s| s.input.len()), want.input.len())),
            }
            if st.get_span("t1", "s6")? != Some(span(6, 1024, "")) {
                bad("get_span of its neighbour s6 differs".into());
            }
            out = json!({"span_bytes": want.input.len() + want.output.len(), "json_bytes": json_bytes(&got),
                "footprint_after_open_mb": open_mb, "footprint_after_the_call_mb": held_mb, "footprint_peak_of_the_call_mb": call_mb});
        }
        // The light list of its trace: the row has no text, but the parent id comes from the stored span.
        "span-list" => {
            let st = Store::open(dir, read_only)?;
            let p = st.trace_spans(&TraceSpansQuery { trace_id: "t1".into(), limit: 50, cursor: None })?;
            let call_mb = mb(peak_foot());
            let want: Vec<TraceSpan> = (5..10).map(|seq| light(&if seq == 7 { span(seq, big_len, tail) } else { span(seq, 1024, "") })).collect();
            if p.count != 5 || p.spans != want {
                bad(format!("list of t1: {:?}, expected {want:?}", p.spans));
            }
            out = json!({"rows": p.spans.len(), "json_bytes": json_bytes(&p), "stored_spans_read_for_the_parent_id": p.spans.iter().filter(|r| r.parent_span_id.is_some()).count(),
                "footprint_peak_of_the_call_mb": call_mb});
        }
        "span-export" => {
            let st = Store::open(dir, read_only)?;
            let (mut lines, mut bytes, mut chunks, mut largest) = (0u64, 0u64, 0u64, 0usize);
            for chunk in st.export(&ExportQuery::default())? {
                let chunk = chunk?;
                (chunks, bytes, largest) = (chunks + 1, bytes + chunk.len() as u64, largest.max(chunk.len()));
            }
            let export_mb = mb(peak_foot());
            for chunk in st.export(&ExportQuery::default())? {
                let chunk = chunk?;
                for line in chunk.split_terminator('\n') {
                    let sp: Span = serde_json::from_str(line)?;
                    let seq: u64 = sp.span_id[1..].parse()?;
                    if seq != lines || sp != if seq == 7 { span(seq, big_len, tail) } else { span(seq, 1024, "") } {
                        bad(format!("line {lines}: span {} with an input of {} bytes", sp.span_id, sp.input.len()));
                    }
                    lines += 1;
                }
            }
            if lines != 10 {
                bad(format!("{lines} lines, expected 10"));
            }
            out = json!({"lines": lines, "bytes": bytes, "chunks": chunks, "largest_chunk_bytes": largest, "footprint_peak_of_the_export_mb": export_mb});
        }
        other => return Err(format!("child-bigtrace: unknown step {other}").into()),
    }
    out["ms"] = ((t.elapsed().as_secs_f64() * 1000.0).round()).into();
    out["pass"] = f.is_empty().into();
    out["failures"] = json!(f);
    out["footprint_peak_mb"] = mb(peak_foot()).into();
    println!("{out}");
    Ok(())
}

// ---------- 3c. export: the memory of an export of a store that is there already ----------
/// `magpie-stress export --store DIR --name NAME`: reads the whole export of a store (made by another tool, opened
/// read-only), twice: once with every chunk only counted and dropped (the memory of the export alone), once with
/// every line checked. Writes counts, bytes and peak `phys_footprint` to `results/stress-export-NAME.json`.
fn export_mem(a: &[String]) -> R<()> {
    let store = sflag(a, "--store").ok_or("usage: export --store DIR --name NAME")?;
    let name = sflag(a, "--name").ok_or("usage: export --store DIR --name NAME")?;
    let work = fresh("export")?; // nothing is written: `finish` removes it
    let ac = power() == "AC Power";
    let (mut v, code) = run_child(&["child-export".into(), store.into()]);
    eprintln!("export of {name}: {} ms (a time on this machine now, not a result)", v["ms"]);
    if v.is_null() {
        v = json!({"pass": false, "exit_code": code});
    }
    if !ac {
        v.as_object_mut().unwrap().remove("ms"); // on battery a time is not a result (AGENTS.md rule 2)
    }
    v["pass"] = (code == 0 && v["pass"] == true).into();
    v["power"] = power().into();
    v["store"] = name.into();
    finish(&format!("export-{name}"), v, &work)
}

/// The span segments of a store, and the most of them that hold one moment: an export has that many open at a
/// time (their rows, 16 bytes per span, and one block each).
fn segments_at_one_moment(st: &Store) -> R<(usize, i32)> {
    let segs: Vec<SegmentInfo> = st.segments()?.into_iter().filter(|s| s.index == "spans").collect();
    let mut ends: Vec<(i64, i32)> = segs.iter().filter_map(|s| Some([(s.from?, 1), (s.to?, -1)])).flatten().collect();
    ends.sort_by_key(|&(at, d)| (at, -d)); // a segment that starts where another ends holds that moment too
    let (mut open, mut most_open) = (0, 0);
    for (_, d) in ends {
        open += d;
        most_open = most_open.max(open);
    }
    Ok((segs.len(), most_open))
}

fn child_export(a: &[String]) -> R<()> {
    let st = Store::open(&a[2], Options { read_only: true, ..base_opts() })?;
    let open_mb = mb(rss_now());
    let t = Instant::now();
    let mut f: Vec<String> = vec![];
    let (span_segments, most_open) = segments_at_one_moment(&st)?;
    let (mut bytes, mut chunks, mut largest) = (0u64, 0u64, 0usize);
    for chunk in st.export(&ExportQuery::default())? {
        let chunk = chunk?;
        (chunks, bytes, largest) = (chunks + 1, bytes + chunk.len() as u64, largest.max(chunk.len()));
    }
    let export_mb = mb(peak_foot());
    // Again, checked: every line is one span, oldest first, as many lines as spans.
    let (mut lines, mut last, mut text) = (0u64, i64::MIN, 0u64);
    for chunk in st.export(&ExportQuery::default())? {
        for line in chunk?.split_terminator('\n') {
            let sp: Span = serde_json::from_str(line)?;
            if sp.started_at < last && f.len() < 5 {
                f.push(format!("line {lines}: start {} after start {last}", sp.started_at));
            }
            (last, lines, text) = (sp.started_at, lines + 1, text + (sp.input.len() + sp.output.len()) as u64);
        }
    }
    if lines != st.span_count() {
        f.push(format!("{lines} lines, the store has {} spans", st.span_count()));
    }
    let scores: usize = st.export_scores(&ScoreExportQuery::default())?.map(|c| c.map(|c| c.lines().count())).sum::<Result<usize, _>>()?;
    println!("{}", json!({"pass": f.is_empty(), "failures": f, "spans": st.span_count(), "traces": st.trace_count(), "span_segments": span_segments, "most_span_segments_at_one_moment": most_open,
        "disk_mb": mb(st.disk_bytes()?), "lines": lines, "lines_checked": lines, "export_bytes": bytes, "text_bytes": text, "chunks": chunks, "largest_chunk_bytes": largest, "score_lines": scores,
        "footprint_after_open_mb": open_mb, "footprint_peak_of_the_export_mb": export_mb, "footprint_peak_mb": mb(peak_foot()),
        "ms": (t.elapsed().as_secs_f64() * 1000.0).round()}));
    Ok(())
}

// ---------- 4. soak ----------
fn soak(a: &[String]) -> R<()> {
    let secs = flag(a, "--secs", 600);
    let every = flag(a, "--sample-secs", 10);
    let dir = fresh("soak")?;
    let st = Store::open(&dir, base_opts())?;
    let (sh, stop) = (Shared::default(), AtomicBool::new(false));
    let (spans, bytes) = (AtomicU64::new(0), AtomicU64::new(0));
    let commit_us: Mutex<Vec<u64>> = Mutex::new(vec![]);
    let werr = Mutex::new(String::new());
    let mut samples = vec![];
    let mut over_disk = false;
    thread::scope(|sc| {
        for k in 0..2 {
            let (st, stop, sh) = (&st, &stop, &sh);
            sc.spawn(move || reader_loop(st, stop, sh, 20 + k));
        }
        sc.spawn(|| {
            let (mut r, mut seq, start) = (rng(7), 0u64, Instant::now());
            let mut k = 0u64;
            while !stop.load(Relaxed) {
                // 400 small spans (about 1 KB) + 5 large (20 to 500 KB); every 120th tick one of them is 10 MB
                let mut b = Vec::with_capacity(405);
                for j in 0..405u64 {
                    let len = if j < 400 { r.range(600, 1500) } else if j == 404 && k % 120 == 119 { 10 << 20 } else { r.range(20_000, 500_000) };
                    b.push(span(seq + j, len as usize, ""));
                }
                seq += 405;
                let by: u64 = b.iter().map(|x| x.input.len() as u64).sum();
                let t = Instant::now();
                let res = st.write(b).and_then(|_| st.commit().map(|_| ()));
                commit_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
                if let Err(e) = res {
                    *werr.lock().unwrap() = e.to_string();
                    break;
                }
                spans.fetch_add(405, Relaxed);
                bytes.fetch_add(by, Relaxed);
                k += 1;
                sleep_until(start + Duration::from_millis(500 * k));
            }
        });
        let start = Instant::now();
        let (mut ps, mut pb, mut pt) = (0, 0, Instant::now());
        while start.elapsed().as_secs() < secs {
            thread::sleep(Duration::from_secs(every));
            let dt = pt.elapsed().as_secs_f64();
            pt = Instant::now();
            let (s_, b_) = (spans.load(Relaxed), bytes.load(Relaxed));
            let mut q: Vec<u64> = std::mem::take(&mut *sh.lat.lock().unwrap()).into_iter().map(|x| x.1).collect();
            let mut c: Vec<u64> = std::mem::take(&mut *commit_us.lock().unwrap());
            let disk = st.disk_bytes().unwrap_or(0);
            let (qs, cs) = (stats(&mut q), stats(&mut c));
            samples.push(json!({"t_s": start.elapsed().as_secs(), "rss_mb": mb(rss_now()), "segments": st.segment_count(), "disk_mb": mb(disk),
                "spans": st.span_count(), "write_spans_per_s": ((s_ - ps) as f64 / dt).round(), "write_mb_per_s": mb(((b_ - pb) as f64 / dt) as u64),
                "query_p99_ms": qs["p99_ms"], "query_max_ms": qs["max_ms"], "commit_p99_ms": cs["p99_ms"], "commit_max_ms": cs["max_ms"]}));
            eprintln!("{}", samples.last().unwrap());
            (ps, pb) = (s_, b_);
            if disk > DISK_LIMIT || !werr.lock().unwrap().is_empty() {
                over_disk = disk > DISK_LIMIT;
                break;
            }
        }
        stop.store(true, Relaxed);
    });
    let col = |k: &str| -> Vec<f64> { samples.iter().map(|x| x[k].as_f64().unwrap_or(0.0)).collect() };
    let (rss, seg) = (col("rss_mb"), col("segments"));
    let third = |v: &Vec<f64>, i: usize| v[v.len() * i / 3..v.len() * (i + 1) / 3].iter().cloned().fold(0.0, f64::max);
    let (mut bounded, mut why) = (true, vec![]);
    if samples.len() >= 6 {
        if third(&rss, 2) > third(&rss, 0) * 1.5 + 200.0 {
            bounded = false;
            why.push(format!("RSS last third max {} MB vs first third {} MB", third(&rss, 2), third(&rss, 0)));
        }
        if third(&seg, 2) > third(&seg, 0) * 1.5 + 10.0 {
            bounded = false;
            why.push(format!("segments last third max {} vs first third {}", third(&seg, 2), third(&seg, 0)));
        }
    }
    let (f, notes) = consistency(&st, &mut rng(3));
    let mut fails = f;
    if sh.errs.load(Relaxed) > 0 {
        fails.push(format!("{} reader errors, first: {}", sh.errs.load(Relaxed), sh.first_err.lock().unwrap()));
    }
    if !werr.lock().unwrap().is_empty() {
        fails.push(format!("writer: {}", werr.lock().unwrap()));
    }
    if over_disk {
        fails.push("stopped: store over disk limit".into());
    }
    let max_rss = rss.iter().cloned().fold(0.0, f64::max);
    let v = json!({"pass": fails.is_empty() && bounded && max_rss < 3000.0, "secs": secs, "bounded": bounded, "unbounded_reasons": why,
        "max_rss_mb": max_rss, "max_segments": seg.iter().cloned().fold(0.0, f64::max), "final_disk_mb": mb(st.disk_bytes()?),
        "final_spans": st.span_count(), "failures": fails, "notes": notes, "samples": samples, "pieces": pieces(), "writer_counts": writer_counts(&st),
        "budget": testing::ledger(&st)});
    drop(st);
    finish("soak", v, &dir)
}

// ---------- 5. ingest-max ----------
fn ingest_max(a: &[String]) -> R<()> {
    let secs = flag(a, "--secs", 20);
    let dir = fresh("ingest")?;
    let mut res = vec![];
    let mut pass = true;
    for (name, bytes) in [("small_1KB", 1000u64), ("large_50KB", 50_000)] {
        let d = dir.join(name);
        let (v, code) = run_child(&["child-ingest".into(), d.to_str().unwrap().into(), s(bytes), s(secs)]);
        pass &= code == 0 && v["pass"] == true;
        let _ = fs::remove_dir_all(&d);
        res.push(json!({"case": name, "result": if v.is_null() { json!({"exit_code": code}) } else { v }}));
    }
    finish("ingest-max", json!({"pass": pass, "commit_every_ms": 500, "cases": res}), &dir)
}

fn child_ingest(a: &[String]) -> R<()> {
    let (dir, bytes, secs): (&str, usize, u64) = (&a[2], a[3].parse()?, a[4].parse()?);
    let st = Store::open(dir, base_opts())?;
    let (start, mut seq, mut total, mut last, mut commits) = (Instant::now(), 0u64, 0u64, Instant::now(), vec![]);
    let per = if bytes > 10_000 { 20 } else { 500 };
    while start.elapsed().as_secs() < secs {
        let b: Vec<Span> = (seq..seq + per).map(|i| span(i, bytes, "")).collect();
        st.write(b)?;
        seq += per;
        total += per * bytes as u64;
        if last.elapsed() >= Duration::from_millis(500) {
            let t = Instant::now();
            st.commit()?;
            commits.push(t.elapsed().as_micros() as u64);
            last = Instant::now();
            if st.disk_bytes()? > DISK_LIMIT {
                break;
            }
        }
    }
    let t = Instant::now();
    st.commit()?;
    let elapsed = start.elapsed().as_secs_f64();
    let (f, _) = consistency(&st, &mut rng(2));
    println!("{}", json!({"pass": f.is_empty(), "failures": f, "spans": seq, "elapsed_s": elapsed, "spans_per_s": (seq as f64 / elapsed).round(),
        "input_mb_per_s": mb((total as f64 / elapsed) as u64), "final_commit_ms": t.elapsed().as_millis() as u64,
        "commit_ms": stats(&mut commits), "segments": st.segment_count(), "disk_mb": mb(st.disk_bytes()?), "peak_rss_mb": mb(peak_rss()), "peak_footprint_mb": mb(peak_foot())}));
    drop(st);
    Ok(())
}

// ---------- 6. updates: live agents ----------
fn upd_nchild(t: u64) -> u32 {
    5 + (mix(t, 999) % 36) as u32
}
/// One trace in flight in one agent slot. Events are (due ms after the trace start, span index, is_end).
struct Slot {
    t: u64,
    evs: Vec<(u32, u16, bool)>,
    cur: usize,
    base: u64,
}
impl Slot {
    fn new(t: u64, base: u64, r: &mut Rng) -> Slot {
        let n = upd_nchild(t);
        let d = r.range(2000, 30001) as u32; // the trace is open for 2 to 30 s
        let mut evs = vec![(0u32, 0u16, false), (d, 0, true)];
        for i in 1..=n {
            let s = r.range(1, (d as u64 * 8 / 10).max(2)) as u32;
            let e = s + r.range(10, (d - s) as u64) as u32;
            evs.push((s, i as u16, false));
            evs.push((e, i as u16, true));
        }
        evs.sort_by_key(|&(t, i, end)| (t, end, i));
        Slot { t, evs, cur: 0, base }
    }
    fn due(&self) -> u64 {
        self.base + self.evs[self.cur].0 as u64
    }
}

fn upd_reader(st: &Store, stop: &AtomicBool, sh: &Shared, started: &AtomicU64, agents: u64, seed: u64) {
    let mut r = rng(seed);
    let (mut last_n, mut i) = (0u64, 0u32);
    while !stop.load(Relaxed) {
        let n = started.load(Relaxed);
        let lo = n.saturating_sub(agents);
        let t = r.range(lo, n.max(lo + 1));
        let id = format!("u{t}");
        let kind = (i % 5) as u8;
        i += 1;
        let t0 = Instant::now();
        let res: Result<(), String> = match kind {
            0 => one_ref(st, &id).and_then(|(c, tr)| match tr {
                Some(x) if c == 1 && x.span_count <= upd_nchild(t) as u64 + 1 => Ok(()),
                None if c == 0 => Ok(()),
                x => Err(format!("find_traces({id}) = {c} {x:?}")),
            }),
            1 => match st.get_trace(&id) {
                Ok(v) => {
                    let ids: HashSet<&str> = v.iter().map(|s| s.span_id.as_str()).collect();
                    if ids.len() != v.len() || v.len() > upd_nchild(t) as usize + 1 {
                        Err(format!("get_trace({id}): {} spans, {} distinct (duplicate versions visible)", v.len(), ids.len()))
                    } else {
                        Ok(())
                    }
                }
                Err(e) => Err(e.to_string()),
            },
            2 => st.count(&Filter { trace_id: Some(id.clone()), ..Default::default() }).map(|_| ()).map_err(|e| e.to_string()),
            3 => st.find_traces(&TraceQuery { filter: TraceFilter { has_error: Some(true), ..Default::default() }, limit: 20, ..Default::default() })
                .map(|_| ()).map_err(|e| e.to_string()),
            _ => st.find_traces(&TraceQuery { limit: 20, ..Default::default() }).map(|_| ()).map_err(|e| e.to_string()),
        };
        let us = t0.elapsed().as_micros() as u64;
        match res {
            Ok(()) => sh.lat.lock().unwrap().push((kind, us)),
            Err(e) => sh.err(e),
        }
        if i % 5 == 0 {
            let n0 = st.span_count();
            if n0 < last_n {
                sh.nonmono.fetch_add(1, Relaxed);
                sh.err(format!("span_count went down {last_n} -> {n0}"));
            }
            last_n = n0;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn updates(a: &[String]) -> R<()> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let secs = flag(a, "--secs", 60);
    let agents = flag(a, "--agents", 500) as usize;
    let commit_ms = flag(a, "--commit-ms", 500);
    let max_mode = sflag(a, "--rate") == Some("max");
    let rate = if max_mode { 0 } else { flag(a, "--rate", 2000) };
    let cluster = has(a, "--cluster");
    let name = sflag(a, "--tag").map(str::to_owned).unwrap_or_else(|| "updates".into());
    // default: the store's own commit timer commits; with --explicit-commit this loop calls commit() every --commit-ms
    let explicit = has(a, "--explicit-commit");
    let dir = fresh("updates")?;
    let st = Store::open(&dir, Options { cluster_by_trace: cluster, commit_interval: (!explicit).then(|| Duration::from_millis(commit_ms)), ..base_opts() })?;

    let mut r = rng(42);
    let mut model: Vec<Vec<u8>> = vec![]; // per trace, per span: 0 not written, 1 start version, 2 end version
    let mut final_score: std::collections::HashMap<u64, f64> = Default::default();
    let mut slots: Vec<Slot> = vec![];
    let mut heap: BinaryHeap<Reverse<(u64, usize)>> = BinaryHeap::new();
    for sl in 0..agents {
        let t = model.len() as u64;
        model.push(vec![0; upd_nchild(t) as usize + 1]);
        slots.push(Slot::new(t, 0, &mut r));
        heap.push(Reverse((slots[sl].due(), sl)));
    }
    let started = AtomicU64::new(agents as u64);
    let mut score_q: BinaryHeap<Reverse<(u64, u64, u8)>> = BinaryHeap::new();
    let score_value = |t: u64, which: u8| (mix(t, 77 + which as u64) % 1000) as f64 / 1000.0;

    let (sh, stop) = (Shared::default(), AtomicBool::new(false));
    let (mut upserts, mut score_writes, mut finished, mut commits_n) = (0u64, 0u64, 0u64, 0u64);
    let (mut commit_us, mut lat_us): (Vec<u64>, Vec<u64>) = (vec![], vec![]);
    let (mut win_commit, mut win_upserts, mut win_lat): (Vec<u64>, u64, Vec<u64>) = (vec![], 0, vec![]);
    let mut windows = vec![];
    let mut pending: Vec<(Instant, usize)> = vec![];
    let (mut call_us, mut win_call): (Vec<u64>, Vec<u64>) = (vec![], vec![]);
    let (probe_tx, probe_rx) = std::sync::mpsc::channel::<(u64, u16, bool, Instant)>();
    let (probe_lat, probe_unseen): (Mutex<Vec<u64>>, AtomicU64) = (Mutex::new(vec![]), AtomicU64::new(0));
    let mut sent_batches = 0u64;
    let mut recent: Vec<(u64, u16, bool)> = vec![];
    let (mut probe_fail, mut probes, mut max_lag, mut werr) = (0u64, 0u64, 0u64, String::new());
    let (mut max_rss, mut max_seg, mut max_disk) = (0u64, 0usize, 0u64);
    let mut over_disk = false;

    let start = Instant::now();
    let prober_done = AtomicBool::new(false);
    thread::scope(|sc| {
        for k in 0..2 {
            let (st, stop, sh, started) = (&st, &stop, &sh, &started);
            sc.spawn(move || upd_reader(st, stop, sh, started, agents as u64, 30 + k));
        }
        // write-to-searchable: polls the traces of sampled upserts until their version (or a later one) is visible
        let (st_r, pl, pu, pd) = (&st, &probe_lat, &probe_unseen, &prober_done);
        sc.spawn(move || {
            let mut out: Vec<(u64, u16, bool, Instant)> = vec![];
            loop {
                while let Ok(x) = probe_rx.try_recv() {
                    out.push(x);
                }
                out.retain(|&(t, i, end, t0)| {
                    let want = if i == 0 { "root".to_string() } else { format!("s{i}") };
                    let seen = st_r.get_trace(&format!("u{t}")).map(|v| v.iter().any(|s| s.span_id == want && (s.ended_at.is_some() || !end))).unwrap_or(false);
                    if seen {
                        pl.lock().unwrap().push(t0.elapsed().as_micros() as u64);
                    } else if t0.elapsed() > Duration::from_secs(20) {
                        pu.fetch_add(1, Relaxed);
                        return false;
                    }
                    !seen && t0.elapsed() <= Duration::from_secs(20)
                });
                if pd.load(Relaxed) && out.is_empty() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        });
        let (mut tokens, mut last, mut next_commit, mut win_end, mut win_start) = (0f64, Instant::now(), commit_ms, 10_000u64, Instant::now());
        'run: loop {
            let now = start.elapsed().as_millis() as u64;
            if now >= secs * 1000 {
                break;
            }
            let dt = last.elapsed().as_secs_f64();
            last = Instant::now();
            if !max_mode {
                tokens = (tokens + rate as f64 * dt).min(rate as f64);
            }
            let cap = if max_mode { 1000 } else { tokens as usize };
            let mut batch: Vec<Span> = Vec::with_capacity(cap.min(2000));
            while batch.len() < cap {
                let Some(&Reverse((due, sl))) = heap.peek() else { break };
                if !max_mode && due > now {
                    break;
                }
                heap.pop();
                let slot = &mut slots[sl];
                let (_, i, end) = slot.evs[slot.cur];
                model[slot.t as usize][i as usize] = if end { 2 } else { 1 };
                batch.push(gen_span("u", slot.t, i as u32, end));
                recent.push((slot.t, i, end));
                slot.cur += 1;
                if slot.cur == slot.evs.len() {
                    finished += 1;
                    let t = slot.t;
                    if mix(t, 3) % 10 == 0 {
                        // 10% of finished traces get a score a few seconds later; half of those are overwritten
                        let d = now + r.range(2000, 6000);
                        score_q.push(Reverse((d, t, 0)));
                        if mix(t, 5) % 2 == 0 {
                            score_q.push(Reverse((d + r.range(2000, 4000), t, 1)));
                        }
                    }
                    let nt = model.len() as u64;
                    model.push(vec![0; upd_nchild(nt) as usize + 1]);
                    *slot = Slot::new(nt, now, &mut r);
                    started.store(nt + 1, Relaxed);
                }
                heap.push(Reverse((slots[sl].due(), sl)));
            }
            if !max_mode {
                tokens -= batch.len() as f64;
            }
            if let Some(&Reverse((due, _))) = heap.peek() {
                max_lag = max_lag.max(now.saturating_sub(due));
            }
            let n = batch.len();
            let mut scores = vec![];
            while let Some(&Reverse((due, t, which))) = score_q.peek() {
                if due > now {
                    break;
                }
                score_q.pop();
                let v = score_value(t, which);
                final_score.insert(t, v);
                scores.push(gen_score(t, "u", v));
            }
            let t0 = Instant::now();
            if n > 0 {
                let last = (batch[n - 1].trace_id[1..].parse::<u64>().unwrap_or(0), batch[n - 1].span_id.trim_start_matches('s').parse::<u16>().unwrap_or(0), batch[n - 1].ended_at.is_some());
                if let Err(e) = st.upsert(batch) {
                    werr = format!("upsert: {e}");
                    break 'run;
                }
                let us = t0.elapsed().as_micros() as u64;
                call_us.push(us);
                win_call.push(us);
                sent_batches += 1;
                if !explicit && sent_batches % 8 == 0 {
                    let _ = probe_tx.send((last.0, last.1, last.2, Instant::now()));
                }
                pending.push((t0, n));
                upserts += n as u64;
                win_upserts += n as u64;
            }
            if !scores.is_empty() {
                score_writes += scores.len() as u64;
                if let Err(e) = st.write_scores(scores) {
                    werr = format!("write_scores: {e}");
                    break 'run;
                }
            }
            if explicit && now >= next_commit {
                let c0 = Instant::now();
                if let Err(e) = st.commit() {
                    werr = format!("commit: {e}");
                    break 'run;
                }
                let c1 = Instant::now();
                let us = (c1 - c0).as_micros() as u64;
                commit_us.push(us);
                win_commit.push(us);
                commits_n += 1;
                for (t0, n) in pending.drain(..) {
                    let l = (c1 - t0).as_micros() as u64;
                    lat_us.extend(std::iter::repeat(l).take(n));
                    win_lat.extend(std::iter::repeat(l).take(n));
                }
                // the last writes of this interval must be searchable now, in their last version
                let mut seen = HashSet::new();
                for &(t, i, end) in recent.iter().rev().take(6) {
                    if !seen.insert((t, i)) {
                        continue;
                    }
                    probes += 1;
                    let ok = st.get_trace(&format!("u{t}")).map(|v| {
                        let want = if i == 0 { "root".to_string() } else { format!("s{i}") };
                        v.iter().any(|s| s.span_id == want && s.ended_at.is_some() == end)
                    });
                    if !matches!(ok, Ok(true)) {
                        probe_fail += 1;
                    }
                }
                recent.clear();
                next_commit = (now + commit_ms).max(start.elapsed().as_millis() as u64 + commit_ms / 5);
            }
            if now >= win_end {
                let dt = win_start.elapsed().as_secs_f64();
                win_start = Instant::now();
                let (rss, disk, seg) = (rss_now(), st.disk_bytes().unwrap_or(0), st.segment_count());
                max_rss = max_rss.max(rss);
                max_seg = max_seg.max(seg);
                max_disk = max_disk.max(disk);
                let (cs, ls) = (stats(&mut win_commit), stats(&mut win_lat));
                let ws = stats(&mut win_call);
                windows.push(json!({"t_s": win_end / 1000, "upserts_per_s": (win_upserts as f64 / dt).round(), "commits": cs["n"], "commit_p50_ms": cs["p50_ms"],
                    "commit_p99_ms": cs["p99_ms"], "commit_max_ms": cs["max_ms"], "upsert_call_p50_ms": ws["p50_ms"], "upsert_call_p99_ms": ws["p99_ms"], "upsert_call_max_ms": ws["max_ms"], "write_to_searchable_p50_ms": ls["p50_ms"], "write_to_searchable_p99_ms": ls["p99_ms"],
                    "segments": seg, "rss_mb": mb(rss), "disk_mb": mb(disk), "traces_started": model.len(), "lag_ms": max_lag}));
                eprintln!("{}", windows.last().unwrap());
                win_commit.clear();
                win_lat.clear();
                win_call.clear();
                win_upserts = 0;
                win_end += 10_000;
                if disk > DISK_LIMIT {
                    over_disk = true;
                    break 'run;
                }
            }
            if !max_mode || n == 0 {
                thread::sleep(Duration::from_millis(if max_mode { 1 } else { 5 }));
            }
        }
        stop.store(true, Relaxed);
        // the final commit makes the last probes visible; then the prober can end
        let c0 = Instant::now();
        let _ = st.commit();
        let _ = c0;
        prober_done.store(true, Relaxed);
    });
    let run_s = start.elapsed().as_secs_f64();
    let c0 = Instant::now();
    let final_commit = st.commit().map(|_| c0.elapsed().as_millis() as u64);
    let (segs_end, disk_end) = (st.segment_count(), st.disk_bytes()?);
    let counts = writer_counts(&st);
    let budget = testing::ledger(&st); // gate 6 (G6-BUDGET): the byte budgets of the writer, before its close
    let c0 = Instant::now();
    st.close()?;
    let close_ms = c0.elapsed().as_millis() as u64;
    let c0 = Instant::now();
    let st = Store::open(&dir, base_opts())?;
    let reopen_ms = c0.elapsed().as_millis() as u64;
    let (segs_reopen, disk_reopen) = (st.segment_count(), st.disk_bytes()?);

    // exact verification after close and reopen
    let c0 = Instant::now();
    let ids: Vec<u64> = (0..model.len() as u64).filter(|&t| model[t as usize].iter().any(|&x| x > 0)).collect();
    let id_s: Vec<String> = ids.iter().map(|t| format!("u{t}")).collect();
    let total: u64 = ids.iter().map(|&t| model[t as usize].iter().filter(|&&x| x > 0).count() as u64).sum();
    let ended: u64 = ids.iter().map(|&t| model[t as usize].iter().filter(|&&x| x == 2).count() as u64).sum();
    let exp = |i: usize| {
        let t = ids[i];
        let spans = model[t as usize].iter().enumerate().filter(|(_, &x)| x > 0).map(|(k, &x)| gen_span("u", t, k as u32, x == 2)).collect();
        Exp { spans, scores: final_score.get(&t).map(|&v| vec![gen_score(t, "u", v)]).unwrap_or_default() }
    };
    let mut fails = verify(&st, &ids.iter().map(|t| format!("u{t}")).collect::<Vec<_>>(), &exp, total, &[], 60_000);
    let _ = id_s;
    // every written span is its END version when its end was written: count them without get_trace. Not with
    // long texts or a history (`--pieces` before gate 6, `--workload`): they are made of `VOCAB`, which has the word
    // `result`, also in the inputs of start versions (`verify` above compares every span of every trace).
    match st.count(&Filter { text: Some(Text::words("result")), ..Default::default() }) {
        _ if workload() != Workload::Plain => {}
        Ok(c) if c == ended => {}
        x => fails.push(format!("count(output 'result') = {x:?}, spans whose end version was written: {ended}")),
    }
    let verify_s = c0.elapsed().as_secs_f64();
    if sh.errs.load(Relaxed) > 0 {
        fails.push(format!("{} reader errors, first: {}", sh.errs.load(Relaxed), sh.first_err.lock().unwrap()));
    }
    if probe_unseen.load(Relaxed) > 0 {
        fails.push(format!("{} sampled writes were not searchable 20 s after the call returned", probe_unseen.load(Relaxed)));
    }
    if !explicit {
        lat_us = std::mem::take(&mut *probe_lat.lock().unwrap());
    }
    if probe_fail > 0 {
        fails.push(format!("{probe_fail} of {probes} spans were not searchable in their last version right after commit returned"));
    }
    if !werr.is_empty() {
        fails.push(format!("writer: {werr}"));
    }
    if let Err(e) = &final_commit {
        fails.push(format!("final commit: {e}"));
    }
    if over_disk {
        fails.push("stopped: store over disk limit".into());
    }
    // does the commit get slower while the store grows?
    let p50s: Vec<f64> = windows.iter().filter_map(|w| w["commit_p50_ms"].as_f64()).collect();
    let (first, lastv) = if p50s.len() >= 4 {
        let k = p50s.len() / 3;
        (p50s[..k].iter().sum::<f64>() / k as f64, p50s[p50s.len() - k..].iter().sum::<f64>() / k as f64)
    } else {
        (0.0, 0.0)
    };
    let mut by: Vec<Vec<u64>> = vec![vec![]; 5];
    for (k, us) in sh.lat.lock().unwrap().iter() {
        by[*k as usize].push(*us);
    }
    let names = ["find_traces_by_id", "get_trace", "count_by_trace", "find_traces_has_error_top20", "find_traces_recent_top20"];
    let mut q = serde_json::Map::new();
    let mut all = vec![];
    for (i, v) in by.iter_mut().enumerate() {
        all.extend(v.iter().copied());
        q.insert(names[i].into(), stats(v));
    }
    q.insert("all".into(), stats(&mut all));
    let demand = agents as f64 * (2.0 * (5.0 + 40.0) / 2.0 + 2.0) / 16.0;
    let v = json!({"pass": fails.is_empty(), "agents": agents, "rate_target": if max_mode { json!("max") } else { json!(rate) }, "cluster_by_trace": cluster,
        "commit_every_ms": commit_ms, "secs": run_s, "achieved_upserts_per_s": (upserts as f64 / run_s).round(), "upserts": upserts,
        "natural_demand_upserts_per_s_estimate": demand.round(), "score_writes": score_writes, "traces_finished": finished,
        "traces_written": ids.len(), "spans_stored": total, "failures": fails,
        "commit_ms": stats(&mut commit_us), "commit_p50_ms_first_third_of_run": first, "commit_p50_ms_last_third_of_run": lastv,
        "commit_time_grows": lastv > first * 1.5 + 20.0, "commits": commits_n,
        "upsert_call_ms": stats(&mut call_us), "write_to_searchable_ms": stats(&mut lat_us), "explicit_commit": explicit, "commit_interval_ms": commit_ms, "max_writer_lag_ms(events_due_but_not_yet_written)": max_lag, "windows_10s": windows,
        "query_latency": q, "reader_errors": sh.errs.load(Relaxed), "probes": probes,
        "max_segments": max_seg, "segments_end": segs_end, "segments_after_reopen": segs_reopen, "max_rss_mb_sampled": mb(max_rss),
        "disk_mb_end": mb(disk_end), "disk_mb_after_reopen": mb(disk_reopen), "max_disk_mb": mb(max_disk),
        "final_commit_ms": final_commit.ok(), "close_ms": close_ms, "reopen_ms": reopen_ms, "verify_s": verify_s,
        "note": "other processes ran on the same machine: timings are noisy"});
    let mut v = v;
    (v["pieces"], v["writer_counts"], v["budget"]) = (pieces().into(), counts, budget);
    drop(st);
    finish(&name, v, &dir)
}


// ---------- 7. profile: where does a commit spend its time? ----------
fn profile(a: &[String]) -> R<()> {
    let dir = fresh("profile")?;
    let st = Store::open(&dir, Options { cluster_by_trace: has(a, "--cluster"), ..base_opts() })?;
    let ntr = flag(a, "--traces", 2000);
    for t in 0..ntr {
        st.write((0..=upd_nchild(t)).map(|i| gen_span("u", t, i, false)))?;
    }
    st.commit()?;
    let timed = |st: &Store| {
        let t = Instant::now();
        st.commit().unwrap();
        (t.elapsed().as_secs_f64() * 1000.0).round()
    };
    let mut res = serde_json::Map::new();
    res.insert("preloaded_spans".into(), st.span_count().into());
    res.insert("empty_commit_ms".into(), timed(&st).into());
    let mut next = ntr;
    for (label, n) in [("750", 750u64), ("75", 75), ("3000", 3000)] {
        // plain write of new spans, new traces
        st.write((0..n).map(|i| gen_span("w", next + i / 25, (i % 25) as u32, false)))?;
        res.insert(format!("write_{label}_new_spans_ms"), timed(&st).into());
        // upsert of new spans (nothing to replace), new traces
        st.upsert((0..n).map(|i| gen_span("n", next + i / 25, (i % 25) as u32, false)))?;
        res.insert(format!("upsert_{label}_new_spans_ms"), timed(&st).into());
        // upsert that replaces existing spans spread over many traces (about n distinct traces)
        let mut r = rng(n);
        st.upsert((0..n).map(|_| { let t = r.range(0, ntr); gen_span("u", t, r.range(0, upd_nchild(t) as u64 + 1) as u32, true) }))?;
        res.insert(format!("upsert_{label}_replacing_spread_over_traces_ms"), timed(&st).into());
        // the same count of replacements, all inside 30 traces
        st.upsert((0..n).map(|i| { let t = (i % 30) + 100; gen_span("u", t, (i / 30 % 6) as u32, true) }))?;
        res.insert(format!("upsert_{label}_replacing_in_30_traces_ms"), timed(&st).into());
        // one score
        st.write_scores(vec![gen_score(next, "u", 0.5)])?;
        res.insert(format!("one_score_{label}_ms"), timed(&st).into());
        next += 1000;
    }
    res.insert("segments".into(), st.segment_count().into());
    let v = json!({"pass": true, "results_ms": res, "cluster_by_trace": has(a, "--cluster")});
    drop(st);
    finish(&format!("profile{}", if has(a, "--cluster") { "-cluster" } else { "" }), v, &dir)
}

// ---------- 8. latency: how long does a write call take, and when is the write searchable? ----------
fn lat_stats(v: &mut Vec<u64>) -> Value {
    v.sort_unstable();
    let p = |q: f64| v.get(((v.len() as f64 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0) as f64 / 1000.0;
    json!({"n": v.len(), "min_ms": p(0.0), "p50_ms": p(0.5), "p99_ms": p(0.99), "p999_ms": p(0.999), "max_ms": p(1.0)})
}

/// (name, callers, spans per call, bytes per span, spans/s for all callers: 0 = as fast as possible)
const LAT_CASES: [(&str, u64, u64, usize, u64); 5] = [
    ("a_2000_spans_per_s_small", 1, 20, 1000, 2000),
    ("b_20MB_per_s_50KB_spans", 1, 20, 50_000, 400),
    ("c_max_small", 1, 20, 1000, 0),
    ("c_max_50KB", 1, 20, 50_000, 0),
    ("d_8_callers_max_small", 8, 20, 1000, 0),
];

fn latency(a: &[String]) -> R<()> {
    let secs = flag(a, "--secs", 30);
    let only = sflag(a, "--case");
    let tag = sflag(a, "--tag").unwrap_or("run1").to_string();
    let dir = fresh("latency")?;
    let mut res = vec![];
    let mut pass = true;
    for dur in ["none", "os", "disk"] {
        for (name, callers, batch, bytes, rate) in LAT_CASES {
            if only.is_some_and(|o| !name.starts_with(o)) {
                continue;
            }
            let d = dir.join(format!("{name}-{dur}"));
            let _ = fs::remove_dir_all(&d);
            let o = Command::new(exe())
                .args(["child-latency", d.to_str().unwrap(), &s(callers), &s(batch), &s(bytes), &s(rate), &s(secs), "--durability", dur])
                .stderr(Stdio::inherit()).output()?;
            let line = String::from_utf8_lossy(&o.stdout).lines().rev().find(|l| l.starts_with('{')).map(str::to_owned).unwrap_or_default();
            let mut v: Value = serde_json::from_str(&line).unwrap_or(json!({"pass": false, "exit_code": o.status.code()}));
            v["case"] = name.into();
            v["durability"] = dur.into();
            pass &= v["pass"] == true;
            eprintln!("{name} {dur}: {}", serde_json::to_string(&json!({"spans_per_s": v["spans_per_s"], "call": v["write_call_ms"], "w2s": v["write_to_searchable_ms"], "peak_mb": v["peak_footprint_mb"]})).unwrap());
            let _ = fs::remove_dir_all(&d);
            res.push(v);
        }
    }
    finish(&format!("latency-{tag}"), json!({"pass": pass, "secs_per_case": secs, "commit_interval_ms": 500,
        "note": "another agent ran on the same machine: numbers are noisy", "cases": res}), &dir)
}

fn child_latency(a: &[String]) -> R<()> {
    let dir = a[2].as_str();
    let (callers, batch, bytes, rate, secs): (u64, u64, usize, u64, u64) = (a[3].parse()?, a[4].parse()?, a[5].parse()?, a[6].parse()?, a[7].parse()?);
    let st = Store::open(dir, Options { commit_interval: Some(Duration::from_millis(500)), ..base_opts() })?;
    let base_foot = rss_now();
    let (stop, done) = (AtomicBool::new(false), AtomicBool::new(false));
    let (written, input_bytes, errs) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let first_err = Mutex::new(String::new());
    let (lat, probe_lat): (Mutex<Vec<u64>>, Mutex<Vec<u64>>) = (Mutex::new(vec![]), Mutex::new(vec![]));
    let unseen = AtomicU64::new(0);
    let curve: Mutex<Vec<(f64, f64, f64)>> = Mutex::new(vec![]); // second, footprint MB, disk MB
    let late_us = AtomicU64::new(0);
    let traces_exp = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::channel::<(u64, Instant)>();
    let start = Instant::now();
    let mut run_s = 0.0;
    thread::scope(|sc| {
        let (st, stop, done, curve, lat, probe_lat, unseen) = (&st, &stop, &done, &curve, &lat, &probe_lat, &unseen);
        // memory and disk curve
        sc.spawn(move || {
            let mut i = 0u64;
            while !done.load(Relaxed) {
                if i % 10 == 0 {
                    let disk = st.disk_bytes().unwrap_or(0);
                    curve.lock().unwrap().push((start.elapsed().as_secs_f64(), mb(rss_now()), mb(disk)));
                    if disk > DISK_LIMIT {
                        stop.store(true, Relaxed);
                    }
                }
                i += 1;
                thread::sleep(Duration::from_millis(100));
            }
        });
        // write to searchable: poll for the token of a sampled span until a search finds it
        sc.spawn(move || {
            let mut out: Vec<(u64, Instant)> = vec![];
            loop {
                while let Ok(x) = rx.try_recv() {
                    out.push(x);
                }
                out.retain(|&(seq, t0)| {
                    let r = st.count(&words(&format!("u{seq}")));
                    if let Err(e) = &r {
                        eprintln!("probe count error: {e}");
                    }
                    if r.map(|c| c > 0).unwrap_or(false) {
                        probe_lat.lock().unwrap().push(t0.elapsed().as_micros() as u64);
                        return false;
                    }
                    if t0.elapsed() > Duration::from_secs(30) {
                        unseen.fetch_add(1, Relaxed);
                        return false;
                    }
                    true
                });
                if done.load(Relaxed) && out.is_empty() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        });
        let handles: Vec<_> = (0..callers).map(|c| {
            let tx = tx.clone();
            let (written, input_bytes, errs, first_err, late_us, traces_exp) = (&written, &input_bytes, &errs, &first_err, &late_us, &traces_exp);
            sc.spawn(move || {
                let mut seq = c * 1_000_000_000_000;
                let mut mine = Vec::<u64>::new();
                let interval = if rate > 0 { Duration::from_secs_f64(batch as f64 * callers as f64 / rate as f64) } else { Duration::ZERO };
                let t_start = Instant::now();
                let mut n = 0u32;
                while t_start.elapsed().as_secs() < secs && !stop.load(Relaxed) {
                    if rate > 0 {
                        let due = t_start + interval * n;
                        if Instant::now() > due {
                            late_us.fetch_max((Instant::now() - due).as_micros() as u64, Relaxed);
                        }
                        sleep_until(due);
                    }
                    let b: Vec<Span> = (seq..seq + batch).map(|i| span(i, bytes, "")).collect();
                    let by: u64 = b.iter().map(|x| (x.input.len() + x.output.len()) as u64).sum();
                    let t0 = Instant::now();
                    let r = st.write(b);
                    let us = t0.elapsed().as_micros() as u64;
                    mine.push(us);
                    if let Err(e) = r {
                        if errs.fetch_add(1, Relaxed) == 0 {
                            *first_err.lock().unwrap() = e.to_string();
                        }
                        break;
                    }
                    written.fetch_add(batch, Relaxed);
                    input_bytes.fetch_add(by, Relaxed);
                    if n % 10 == 0 {
                        let _ = tx.send((seq, Instant::now()));
                    }
                    seq += batch;
                    n += 1;
                }
                traces_exp.fetch_add(((seq - c * 1_000_000_000_000).div_ceil(5)) as u64, Relaxed);
                lat.lock().unwrap().extend(mine);
            })
        }).collect();
        for h in handles {
            h.join().unwrap();
        }
        run_s = start.elapsed().as_secs_f64();
        let c0 = Instant::now();
        let _ = c0;
        done.store(false, Relaxed);
        // everything written so far must become searchable; the prober ends when its list is empty
        let _ = st.commit();
        done.store(true, Relaxed);
    });
    drop(tx);
    let t = Instant::now();
    let c = st.commit();
    let final_commit_ms = t.elapsed().as_secs_f64() * 1000.0;
    let total = written.load(Relaxed);
    // exact: every span written is in the store once. Callers write consecutive seqs from c << 40, so traces are 5 spans each
    // except where a caller's last trace is cut short.
    let traces = traces_exp.load(Relaxed);
    let mut fails = vec![];
    if st.span_count() != total {
        fails.push(format!("span_count {} != {total} spans written", st.span_count()));
    }
    if st.trace_count() != traces {
        fails.push(format!("trace_count {} != {traces}", st.trace_count()));
    }
    for t in 0..callers {
        if let Some(m) = check_summary(&st, &format!("t{}", t * 200_000_000_000)) {
            fails.push(m);
        }
    }
    if let Err(e) = c {
        fails.push(format!("commit: {e}"));
    }
    if errs.load(Relaxed) > 0 {
        fails.push(format!("{} write errors, first: {}", errs.load(Relaxed), first_err.lock().unwrap()));
    }
    if unseen.load(Relaxed) > 0 {
        fails.push(format!("{} sampled writes were not searchable after 30 s", unseen.load(Relaxed)));
    }
    let mut l = std::mem::take(&mut *lat.lock().unwrap());
    let over = |ms: u64| l.iter().filter(|&&x| x >= ms * 1000).count();
    let (o100, o250, o500, o1000) = (over(100), over(250), over(500), over(1000));
    let curve = curve.into_inner().unwrap();
    let max_foot = curve.iter().map(|c| c.1).fold(0.0, f64::max);
    let ib = input_bytes.load(Relaxed);
    println!("{}", json!({"pass": fails.is_empty(), "failures": fails, "callers": callers, "spans_per_call": batch, "span_bytes": bytes,
        "target_spans_per_s": rate, "secs": run_s, "spans": total, "spans_per_s": (total as f64 / run_s).round(), "input_mb_per_s": mb((ib as f64 / run_s) as u64),
        "write_call_ms": lat_stats(&mut l), "write_calls_over_100ms": o100, "write_calls_over_250ms": o250, "write_calls_over_500ms": o500, "write_calls_over_1s": o1000,
        "fixed_rate_max_schedule_lateness_ms": late_us.load(Relaxed) as f64 / 1000.0,
        "write_to_searchable_ms": lat_stats(&mut probe_lat.lock().unwrap()), "final_commit_ms": final_commit_ms,
        "baseline_footprint_mb": mb(base_foot), "peak_footprint_mb": mb(peak_foot()), "peak_footprint_mb_sampled_100ms": max_foot,
        "memory_and_disk_curve_s_footprintMB_diskMB_every_1s": curve.iter().map(|c| json!([(c.0 * 10.0).round() / 10.0, c.1, c.2])).collect::<Vec<_>>(),
        "disk_mb_end": mb(st.disk_bytes()?), "segments": st.segment_count(), "peak_rss_mb_ps_style": mb(peak_rss())}));
    drop(st);
    Ok(())
}

/// Memory held by the process at maximum write speed, for two queue limits.
fn memory(a: &[String]) -> R<()> {
    let secs = flag(a, "--secs", 20);
    let dir = fresh("memory")?;
    let mut res = vec![];
    let mut pass = true;
    for (name, bytes, batch) in [("50MB_spans", 50usize << 20, 1u64), ("50KB_spans", 50_000, 20)] {
        for maxq in [64u64, 256] {
            let d = dir.join(format!("{name}-{maxq}"));
            let _ = fs::remove_dir_all(&d);
            let o = Command::new(exe())
                .args(["child-latency", d.to_str().unwrap(), "1", &s(batch), &s(bytes), "0", &s(secs), "--maxq-mb", &s(maxq)])
                .stderr(Stdio::inherit()).output()?;
            let line = String::from_utf8_lossy(&o.stdout).lines().rev().find(|l| l.starts_with('{')).map(str::to_owned).unwrap_or_default();
            let mut v: Value = serde_json::from_str(&line).unwrap_or(json!({"pass": false, "exit_code": o.status.code()}));
            v["case"] = name.into();
            v["max_queued_mb"] = maxq.into();
            v["writer_heap_mb"] = 256.into();
            pass &= v["pass"] == true;
            let _ = fs::remove_dir_all(&d);
            res.push(v);
        }
    }
    finish(&format!("memory-{}", dur_name()), json!({"pass": pass, "secs_per_case": secs, "cases": res}), &dir)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if has(&a, "--ugly-scores") {
        std::env::set_var("STRESS_UGLY", "1");
    }
    // `--cut` was the test switch before `Options::pieces`: refused, so an old command does not run without pieces.
    assert!(!has(&a, "--cut"), "--cut is gone: use --pieces (Options::pieces)");
    if pieces() {
        // Only the crash test knows the long texts (the other runs count words that the long texts also have). Its
        // children, and the child of `bigtrace-work --rebuild` that opens its store with pieces, get the flag too.
        // `updates` (its count of the word `result` is left out with pieces: `VOCAB` has it) and `soak` (it counts
        // the word `marker`, one in each span with pieces too: `long`) run with pieces for the counts of the writer
        // (docs/DESIGN-PIECES.md 4.3, gate 3c).
        // Gate 6: `bigtrace` and its children too (the same generated bytes with pieces off and on: `--workload`).
        assert!(matches!(a.get(1).map(String::as_str), Some("crash" | "upgrade-crash" | "child-crash" | "child-upgrade" | "child-bigrebuild" | "updates" | "soak" | "bigtrace" | "child-bigtrace")), "--pieces is for `crash`, `updates`, `soak` and `bigtrace` only");
    }
    if has(&a, "--workload") {
        // The texts apart from the engine option (gate 6). Only where the texts are known to every check of the run.
        assert!(matches!(a.get(1).map(String::as_str), Some("crash" | "upgrade-crash" | "child-crash" | "child-upgrade" | "updates" | "soak" | "bigtrace" | "child-bigtrace")), "--workload is for `crash`, `updates`, `soak` and `bigtrace` only");
        let _ = workload(); // an unknown name stops here
    }
    if matches!(a.get(1).map(String::as_str), Some("bigtrace" | "child-bigtrace")) {
        // `span` makes 8 times longer texts with long-texts: a span of 240 MB in place of the 30 MB of F35.
        assert!(workload() != Workload::LongTexts, "bigtrace: --workload plain or repeated-history");
    }
    if has(&a, "--work-dir") || has(&a, "--out") {
        // Children get their folders from the parent: the flags are for the commands that call `fresh` and `finish`.
        assert!(!a.get(1).is_some_and(|c| c.starts_with("child-")), "--work-dir and --out are for the parent command");
        assert!(sflag(&a, "--work-dir").is_none_or(|v| !v.starts_with("--")) && sflag(&a, "--out").is_none_or(|v| !v.starts_with("--")), "--work-dir and --out need a value");
    }
    if has(&a, "--rebuild") && a.get(1).map(String::as_str) == Some("crash") {
        // `crash --rebuild N` (ANU-72 build step 3, change 3a-2): the stores of this process and of its children
        // mark trace hours dirty by themselves (`magpiedb::testing::DIRTY`: 1 with every span, another number is
        // a seed), so their commits, also the commit of a replay, rebuild hours.
        std::env::set_var("STRESS_REBUILD", sflag(&a, "--rebuild").filter(|v| v.parse::<u64>().is_ok()).unwrap_or("1"));
    }
    if let Some(n) = std::env::var("STRESS_REBUILD").ok().and_then(|v| v.parse::<u64>().ok()) {
        testing::DIRTY.set(n);
    }
    // A child of `crash --rebuild` that stops itself inside a rebuild: "<place>:<n>" (`testing::ABORT_IN_REBUILD`).
    if let Some((place, n)) = std::env::var("STRESS_ABORT_REBUILD").ok().and_then(|v| v.split_once(':').and_then(|(p, n)| Some((p.parse::<usize>().ok()?, n.parse::<u64>().ok()?)))) {
        testing::ABORT_IN_REBUILD[place].store(n, Relaxed);
    }
    // A child of `crash` that stops itself between the two commits of its first commit after so many ms.
    if let Some(ms) = std::env::var("STRESS_STOP_BETWEEN_COMMITS_MS").ok().and_then(|v| v.parse().ok()) {
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(ms));
            testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
        });
    }
    if sink() {
        assert!(matches!(a.get(1).map(String::as_str), Some("crash" | "upgrade-crash" | "child-crash" | "child-upgrade")), "--sink is for `crash` and `upgrade-crash` only");
    }
    if has(&a, "--writer-bytes") {
        // Gate 6, row F4 (G6-D26): the hidden W of the writer (`testing::WRITER_BYTES`), never a user option.
        assert!(a.get(1).map(String::as_str) == Some("bigtrace"), "--writer-bytes is for `bigtrace` only");
    }
    for (flag, var) in [("--durability", "STRESS_DURABILITY"), ("--maxq-mb", "STRESS_MAXQ_MB"), ("--big-from", "STRESS_BIG_FROM"), ("--writer-bytes", "STRESS_WRITER_BYTES")] {
        if let Some(v) = sflag(&a, flag) {
            std::env::set_var(var, v);
        }
    }
    // `--big-from N`: the stores that the main thread of this process and of its children opens take a trace with N
    // spans as a big one (256 without it), so that the small traces of a test go the way of big ones (ANU-64).
    if let Some(n) = std::env::var("STRESS_BIG_FROM").ok().and_then(|v| v.parse::<usize>().ok()) {
        testing::BIG_TRACE_SPANS.set(n);
    }
    // `bigtrace --writer-bytes N` (gate 6, row F4): the stores that the main thread of this process and of its
    // children opens get a W of N bytes (the hidden hook of the window, D439).
    if let Some(n) = writer_bytes() {
        testing::WRITER_BYTES.set(n);
    }
    testing::PUSH_OUT.set(push_out());
    testing::CUT_ALL.set(push_out() > 0);
    watchdog();
    let r = match a.get(1).map(String::as_str) {
        Some("crash" | "upgrade-crash") => crash(&a),
        Some("child-upgrade") => child_upgrade(&a),
        Some("concurrent") => concurrent(&a),
        Some("bigspan") => bigspan(&a),
        Some("bigtrace") => bigtrace(&a),
        Some("child-bigtrace") => child_bigtrace(&a),
        Some("bigtrace-work") => bigtrace_work(&a),
        Some("child-bigwork") => child_bigwork(&a),
        Some("child-bigrebuild") => child_bigrebuild(&a),
        Some("export") => export_mem(&a),
        Some("child-export") => child_export(&a),
        Some("soak") => soak(&a),
        Some("ingest-max") => ingest_max(&a),
        Some("updates") => updates(&a),
        Some("profile") => profile(&a),
        Some("latency") => latency(&a),
        Some("memory") => memory(&a),
        Some("child-latency") => child_latency(&a),
        Some("child-crash") => child_crash(&a),
        Some("child-ro") => child_ro(&a),
        Some("child-big") => child_big(&a),
        Some("child-ingest") => child_ingest(&a),
        _ => {
            eprintln!("usage: magpie-stress crash [--n 30 --seed 1 --big-from 256 --pieces --rebuild N] | concurrent [--secs 60] | bigspan | bigtrace | bigtrace-work --tag NAME [--rebuild] | export --store DIR --name NAME | soak [--secs 600] | ingest-max [--secs 20]\n       updates [--secs 60 --agents 500 --rate 2000|max --commit-ms 500 --cluster --tag name]");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
