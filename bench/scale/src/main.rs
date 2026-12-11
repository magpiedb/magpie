//! magpie-scale: ingest and query a Magpie store at industry scale, with data generated in process.
//! `magpie-scale run [flags]`, `magpie-scale gen-only [flags]`. See README.md.

mod delete;
mod gen;
mod pages;
mod prefix;
mod queries;
mod reopen;
mod retention;
mod scores;
mod segments;
mod touch;
mod verify;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gen::{Gen, GenCfg, Truth};
use magpiedb::{Options, Span, Store};
use serde_json::{json, Value};

const MB: u64 = 1 << 20;
const GB: f64 = (1u64 << 30) as f64;
const FLIGHT_BYTES: u64 = 128 * MB;
const BATCH_BYTES: u64 = 4 * MB;
const SPAN_OVERHEAD: u64 = 700; // heap bytes of a Span besides its text, roughly
const VERIFY_MAX_RAW: u64 = 200_000_000;

#[derive(Clone)]
struct Cli {
    spans: u64,
    span_bytes: u64,
    spans_per_trace: u64,
    users: u64,
    store: Option<PathBuf>,
    name: Option<String>,
    threads: usize,
    cluster: bool,
    durability: String,
    heap_mb: u64,
    commit_mb: u64,
    max_rss_gb: f64,
    min_free_gb: f64,
    keep: bool,
    query_only: bool,
    out: Option<PathBuf>,
    interleave: usize,
    seed: u64,
    verify: bool,
    disk_factor: f64,
    conc_secs: u64,
    conc_threads: usize,
    /// `retention`: the share of the time range that stays, the drops it takes to get there, and the rule to measure.
    keep_share: f64,
    steps: u64,
    rewrite_dead: bool,
    /// `delete`: the user whose traces go.
    user: String,
    /// `scores`: how many traces get a score.
    scores: u64,
    /// `run`: how the stored spans are packed (`Options::compression` zstd level, `Options::docstore_block_bytes`).
    zstd_level: i32,
    block_bytes: usize,
    /// `touch`: one trace in this many; with rebuilds forced (the test hook).
    every: u64,
    rebuild: bool,
    /// `prefix`: the log and the process of a running load to follow, and its result file (there when it ended).
    follow: Option<PathBuf>,
    pid: Option<i32>,
    load_out: Option<PathBuf>,
    /// `--pieces` (gate 6): every store this process opens to write (`run`, `delete`, `retention`, `scores`, `touch`,
    /// `reopen`, `prefix`) opens with `Options::pieces`. Default false, written in the result (`flags.pieces`, `pieces`).
    pieces: bool,
    /// `run`: only these queries (`--only Q18,Q14`; all when empty), each `--runs` times (default 8).
    only: Vec<String>,
    runs: usize,
    /// `run`: `Options::merge_threads` of the load (`--merge-threads 4`; ANU-91). None: the engine's default.
    merge_threads: Option<usize>,
}

/// `--pieces` of this process (`Cli::pieces`), for the writer opens of the modules.
static PIECES: AtomicBool = AtomicBool::new(false);
pub fn pieces() -> bool {
    PIECES.load(Relaxed)
}

impl Cli {
    fn parse(args: &[String]) -> Result<Cli, String> {
        let mut c = Cli {
            spans: 100_000, span_bytes: 1000, spans_per_trace: 12, users: 1_000_000, store: None, name: None, threads: 8,
            cluster: false, durability: "none".into(), heap_mb: 1024, commit_mb: 256, max_rss_gb: 6.0, min_free_gb: 25.0, keep: false, query_only: false,
            out: None, interleave: 0, seed: 1, verify: false, disk_factor: 1.5, conc_secs: 20, conc_threads: 8,
            keep_share: 0.5, steps: 1, rewrite_dead: false, user: "user_0".into(), scores: 1_000_000,
            zstd_level: 9, block_bytes: Options::default().docstore_block_bytes, every: 100, rebuild: false, pieces: false,
            follow: None, pid: None, load_out: None, only: vec![], runs: 8, merge_threads: None,
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let val = |it: &mut std::slice::Iter<String>| it.next().cloned().ok_or(format!("{a} needs a value"));
            fn bad<E>(a: &str) -> impl Fn(E) -> String + '_ {
                move |_| format!("bad value for {a}")
            }
            match a.as_str() {
                "--spans" => c.spans = val(&mut it)?.replace('_', "").parse().map_err(bad(a))?,
                "--span-bytes" => c.span_bytes = val(&mut it)?.replace('_', "").parse().map_err(bad(a))?,
                "--spans-per-trace" => c.spans_per_trace = val(&mut it)?.parse().map_err(bad(a))?,
                "--users" => c.users = val(&mut it)?.replace('_', "").parse().map_err(bad(a))?,
                "--store" => c.store = Some(val(&mut it)?.into()),
                "--name" => c.name = Some(val(&mut it)?),
                "--threads" => c.threads = val(&mut it)?.parse().map_err(bad(a))?,
                "--heap-mb" => c.heap_mb = val(&mut it)?.parse().map_err(bad(a))?,
                "--commit-mb" => c.commit_mb = val(&mut it)?.parse().map_err(bad(a))?,
                "--max-rss-gb" => c.max_rss_gb = val(&mut it)?.parse().map_err(bad(a))?,
                "--min-free-disk-gb" => c.min_free_gb = val(&mut it)?.parse().map_err(bad(a))?,
                "--out" => c.out = Some(val(&mut it)?.into()),
                "--interleave" => c.interleave = val(&mut it)?.parse().map_err(bad(a))?,
                "--seed" => c.seed = val(&mut it)?.parse().map_err(bad(a))?,
                "--disk-factor" => c.disk_factor = val(&mut it)?.parse().map_err(bad(a))?,
                "--conc-secs" => c.conc_secs = val(&mut it)?.parse().map_err(bad(a))?,
                "--conc-threads" => c.conc_threads = val(&mut it)?.parse().map_err(bad(a))?,
                "--keep-share" => c.keep_share = val(&mut it)?.parse().map_err(bad(a))?,
                "--steps" => c.steps = val(&mut it)?.parse().map_err(bad(a))?,
                "--rewrite-dead" => c.rewrite_dead = true,
                "--user" => c.user = val(&mut it)?,
                "--scores" => c.scores = val(&mut it)?.replace('_', "").parse().map_err(bad(a))?,
                "--zstd-level" => c.zstd_level = val(&mut it)?.parse().map_err(bad(a))?,
                "--block-bytes" => c.block_bytes = val(&mut it)?.replace('_', "").parse().map_err(bad(a))?,
                "--every" => c.every = val(&mut it)?.parse::<u64>().map_err(bad(a))?.max(1),
                "--rebuild" => c.rebuild = true,
                "--follow" => c.follow = Some(val(&mut it)?.into()),
                "--pid" => c.pid = Some(val(&mut it)?.parse().map_err(bad(a))?),
                "--load-out" => c.load_out = Some(val(&mut it)?.into()),
                "--pieces" => c.pieces = true,
                "--only" => c.only = val(&mut it)?.split(',').map(str::to_string).collect(),
                "--runs" => c.runs = val(&mut it)?.parse().map_err(bad(a))?,
                "--merge-threads" => c.merge_threads = Some(val(&mut it)?.parse().map_err(bad(a))?),
                "--cluster" => c.cluster = true,
                "--durability" => c.durability = val(&mut it)?,
                "--keep" => c.keep = true,
                "--query-only" => c.query_only = true,
                "--verify" => c.verify = true,
                _ => return Err(format!("unknown flag {a}")),
            }
        }
        if c.spans < 10 || c.span_bytes < 100 || c.spans_per_trace < 2 || c.users < 1 || c.threads < 1 || c.commit_mb < 1 {
            return Err("need --spans >= 10, --span-bytes >= 100, --spans-per-trace >= 2, --users >= 1, --threads >= 1, --commit-mb >= 1".into());
        }
        if let Some(o) = c.only.iter().find(|o| !queries::NAMES.contains(&o.as_str())) {
            return Err(format!("--only: no query named {o} (the names: {})", queries::NAMES.join(",")));
        }
        Ok(c)
    }
    fn name(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("{}x{}", self.spans, self.span_bytes))
    }
    fn dir(&self) -> PathBuf {
        self.store.clone().unwrap_or_else(|| PathBuf::from("bench/scale/work").join(self.name()))
    }
    fn out(&self) -> PathBuf {
        self.out.clone().unwrap_or_else(|| PathBuf::from(format!("results/scale-{}.json", self.name())))
    }
    fn gen_cfg(&self) -> GenCfg {
        GenCfg { spans: self.spans, span_bytes: self.span_bytes, spans_per_trace: self.spans_per_trace, users: self.users, seed: self.seed }
    }
    fn json(&self) -> Value {
        json!({"spans": self.spans, "span_bytes": self.span_bytes, "spans_per_trace": self.spans_per_trace, "users": self.users,
            "store": self.dir(), "name": self.name(), "threads": self.threads, "cluster": self.cluster, "zstd_level": self.zstd_level, "docstore_block_bytes": self.block_bytes, "durability": self.durability, "heap_mb": self.heap_mb,
            "commit_mb": self.commit_mb, "max_rss_gb": self.max_rss_gb, "min_free_disk_gb": self.min_free_gb, "keep": self.keep,
            "query_only": self.query_only, "out": self.out(), "interleave": self.interleave, "seed": self.seed,
            "verify": self.verify, "disk_factor": self.disk_factor, "conc_secs": self.conc_secs, "conc_threads": self.conc_threads, "pieces": self.pieces,
            "only": self.only, "runs": self.runs, "merge_threads": self.merge_threads})
    }
}

// ---------- machine, memory, disk ----------

/// Memory the process itself holds (heap, stacks): what can make the machine hang. Pages of the store's files
/// mapped into memory are NOT counted: the OS drops them when it needs room. (`ps` RSS counts them, so on a 98 GB
/// store it would stop a healthy run.)
fn rss_now() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, &mut info as *mut _ as *mut libc::rusage_info_t) };
        if rc == 0 {
            return info.ri_phys_footprint;
        }
    }
    // Linux: anonymous resident memory
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix("RssAnon:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).unwrap_or(0) * 1024
}

fn peak_rss() -> u64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    if cfg!(target_os = "macos") { u.ru_maxrss as u64 } else { u.ru_maxrss as u64 * 1024 }
}

fn free_disk(p: &Path) -> u64 {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return u64::MAX;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

fn ram_bytes() -> u64 {
    if cfg!(target_os = "linux") {
        let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        return s.lines().find(|l| l.starts_with("MemTotal")).and_then(|l| l.split_whitespace().nth(1)).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 1024;
    }
    Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0)
}

/// (bytes of the whole store, segments of the span index). A segment has one `.term` file.
/// Bytes include the sub-folders (`traces/`, the write log); before 2026-11-29 they did not (FINDINGS F21).
fn dir_stats(d: &Path) -> (u64, u64) {
    let (mut bytes, mut segs) = (0, 0);
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => bytes += dir_stats(&e.path()).0,
                Ok(m) => bytes += m.len(),
                Err(_) => {}
            }
            segs += e.file_name().to_string_lossy().ends_with(".term") as u64;
        }
    }
    (bytes, segs)
}

static INTERRUPT: AtomicBool = AtomicBool::new(false);
extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPT.store(true, Relaxed);
}

// ---------- shared state and the watchdog ----------

#[derive(Default)]
struct Shared {
    spans_written: AtomicU64,
    raw_written: AtomicU64,
    traces_gen: AtomicU64,
    ingesting: AtomicBool,
    delete_on_abort: AtomicBool,
    stop: AtomicBool,
    peak_rss: AtomicU64,
    samples: Mutex<Vec<Value>>,
}

/// Watches free disk and RSS every 0.5 s; prints and records a sample every 10 s while ingesting.
/// On a breach (or Ctrl-C): delete the store (if it is ours), write a note to the result file, exit 3.
fn watchdog(sh: Arc<Shared>, cli: Cli, t0: Instant) {
    std::thread::spawn(move || {
        let dir = cli.dir();
        let parent = dir.parent().map(Path::to_path_buf).unwrap_or(PathBuf::from("."));
        let (mut last_t, mut last_raw, mut last_spans, mut rss, mut tick) = (0.0, 0u64, 0u64, 0u64, 0u64);
        while !sh.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            tick += 1;
            if tick % 2 == 0 {
                rss = rss_now();
                sh.peak_rss.fetch_max(rss, Relaxed);
            }
            let free = free_disk(&parent);
            let why = if INTERRUPT.load(Relaxed) {
                Some("interrupted (Ctrl-C)".to_string())
            } else if rss as f64 > cli.max_rss_gb * GB {
                Some(format!("RSS {:.2} GB is over --max-rss-gb {}", rss as f64 / GB, cli.max_rss_gb))
            } else if !cli.query_only && (free as f64) < cli.min_free_gb * GB {
                Some(format!("free disk {:.1} GB is under --min-free-disk-gb {}", free as f64 / GB, cli.min_free_gb))
            } else {
                None
            };
            if let Some(why) = why {
                eprintln!("WATCHDOG: {why}. Aborting.");
                if sh.delete_on_abort.load(Relaxed) {
                    for _ in 0..5 {
                        if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    eprintln!("store deleted: {}", dir.display());
                }
                let v = json!({"aborted": why, "flags": cli.json(), "peak_anon_mb": sh.peak_rss.load(Relaxed) / MB, "samples": *sh.samples.lock().unwrap()});
                let _ = std::fs::write(cli.out(), serde_json::to_string_pretty(&v).unwrap());
                unsafe { libc::_exit(3) };
            }
            let t = t0.elapsed().as_secs_f64();
            if sh.ingesting.load(Relaxed) && t - last_t >= 10.0 {
                let (raw, spans) = (sh.raw_written.load(Relaxed), sh.spans_written.load(Relaxed));
                let dt = t - last_t;
                let (mbs, sps) = ((raw - last_raw) as f64 / MB as f64 / dt, (spans - last_spans) as f64 / dt);
                let (disk, segs) = dir_stats(&dir);
                let tr = sh.traces_gen.load(Relaxed);
                eprintln!(
                    "[{:>5.0}s] spans {:>12} traces {:>10} raw {:>7.2} GB {:>6.0} MB/s {:>8.0} spans/s rss {:.2} GB disk {:.2} GB seg {}",
                    t, spans, tr, raw as f64 / GB, mbs, sps, rss as f64 / GB, disk as f64 / GB, segs
                );
                sh.samples.lock().unwrap().push(json!({"t_s": (t * 10.0).round() / 10.0, "spans": spans, "traces": tr,
                    "raw_gb": raw as f64 / GB, "mb_s": mbs, "spans_s": sps, "rss_mb": rss / MB, "disk_gb": disk as f64 / GB, "segments": segs}));
                (last_t, last_raw, last_spans) = (t, raw, spans);
            }
        }
    });
}

// ---------- generator driver ----------

/// Bytes in flight between the generator and the writer.
struct Budget {
    used: Mutex<u64>,
    cv: Condvar,
}
impl Budget {
    fn acquire(&self, n: u64) {
        let mut u = self.used.lock().unwrap();
        while *u > 0 && *u + n > FLIGHT_BYTES {
            u = self.cv.wait(u).unwrap();
        }
        *u += n;
    }
    fn release(&self, n: u64) {
        *self.used.lock().unwrap() -= n;
        self.cv.notify_all();
    }
}

type Batch = (Vec<Span>, u64, u64); // spans, heap bytes, raw text bytes

/// Runs the generator to the end. Spans go to `emit` in batches of about 4 MB. With `interleave` = W > 0, W traces
/// are in flight and their spans are emitted round-robin. Returns the truth (and all spans if `keep_all`).
fn run_generator(cli: &Cli, sh: &Shared, keep_all: bool, mut emit: impl FnMut(Batch) -> bool) -> (Truth, Vec<Span>) {
    let mut g = Gen::new(&cli.gen_cfg());
    let (mut buf, mut batch, mut all) = (Vec::new(), Vec::<Span>::new(), Vec::new());
    let (mut mem, mut raw) = (0u64, 0u64);
    let mut lanes: VecDeque<std::vec::IntoIter<Span>> = VecDeque::new();
    let mut done = false;
    loop {
        let w = cli.interleave.max(1);
        while !done && lanes.len() < w {
            if g.next_trace(&mut buf) {
                sh.traces_gen.fetch_add(1, Relaxed);
                lanes.push_back(std::mem::take(&mut buf).into_iter());
            } else {
                done = true;
            }
        }
        let Some(mut lane) = lanes.pop_front() else { break };
        let n = if cli.interleave == 0 { usize::MAX } else { 1 }; // a whole trace, or one span
        for _ in 0..n {
            let Some(s) = lane.next() else { break };
            let b = (s.input.len() + s.output.len()) as u64;
            raw += b;
            mem += b + SPAN_OVERHEAD;
            if keep_all {
                all.push(s.clone());
            }
            batch.push(s);
        }
        if lane.len() > 0 {
            lanes.push_back(lane);
        }
        if mem >= BATCH_BYTES {
            if !emit((std::mem::take(&mut batch), mem, raw)) {
                break;
            }
            (mem, raw) = (0, 0);
        }
    }
    if !batch.is_empty() {
        emit((batch, mem, raw));
    }
    (g.truth, all)
}

// ---------- the run ----------

fn pct(v: &mut Vec<f64>, p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v.get(((v.len() as f64 * p) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0)
}

fn gen_speed(cli: &Cli) -> (f64, f64, Truth) {
    let mut c = cli.clone();
    c.interleave = 0;
    c.spans = cli.spans.min((50 * MB / cli.span_bytes).max(500)).max(10);
    let sh = Shared::default();
    let t0 = Instant::now();
    let (t, _) = run_generator(&c, &sh, false, |_| true);
    let s = t0.elapsed().as_secs_f64();
    (t.raw_bytes as f64 / MB as f64 / s, t.spans as f64 / s, t)
}

fn truth_summary(t: &Truth) -> Value {
    json!({"spans": t.spans, "traces": t.traces, "raw_bytes": t.raw_bytes, "q1_rare_spans": t.q1_rare_spans,
        "q2_common_spans": t.q2_common_spans, "q3_phrase_spans": t.q3_phrase_spans, "decoy_spans": t.decoy_spans,
        "q5_traces": t.q5_traces, "q6_by_model": t.q6_by_model, "q7_traces": t.q7_traces, "q8_spans": t.q8_spans, "q9_traces": t.q9_traces, "q11_by_model": t.q11_by_model,
        "q13_sessions": t.q13_sessions, "q14_by_model": t.q14_by_model, "q18_top10": t.q18_top10, "q19_hours": t.q19_hours.len(),
        "q20_cost_min": t.q20_cost_min, "q20_traces": t.q20_traces, "q21_cells": t.q21_cells.len()})
}

fn fail(msg: &str) -> i32 {
    eprintln!("ERROR: {msg}");
    2
}

fn cmd_gen_only(cli: Cli) -> i32 {
    let sh = Shared::default();
    let t0 = Instant::now();
    let (t, _) = run_generator(&cli, &sh, false, |_| true);
    let s = t0.elapsed().as_secs_f64();
    let v = json!({"seconds": s, "mb_per_s": t.raw_bytes as f64 / MB as f64 / s, "spans_per_s": t.spans as f64 / s,
        "mean_span_bytes": t.raw_bytes as f64 / t.spans as f64, "mean_spans_per_trace": t.spans as f64 / t.traces as f64, "truth": truth_summary(&t)});
    println!("{}", serde_json::to_string_pretty(&v).unwrap());
    0
}

fn cmd_run(cli: Cli) -> i32 {
    let t_main = Instant::now();
    let dir = cli.dir();
    let expected_raw = cli.spans * cli.span_bytes;
    if cli.verify && expected_raw > VERIFY_MAX_RAW {
        return fail("--verify keeps every span in memory: use at most ~200 MB raw (--spans x --span-bytes)");
    }
    let parent = dir.parent().map(Path::to_path_buf).unwrap_or(PathBuf::from("."));
    if let Err(e) = std::fs::create_dir_all(&parent) {
        return fail(&format!("cannot create {}: {e}", parent.display()));
    }
    if cli.query_only {
        if !dir.join("meta.json").exists() {
            return fail(&format!("--query-only: no store at {}", dir.display()));
        }
    } else {
        if dir.exists() && dir.read_dir().map_or(true, |mut d| d.next().is_some()) {
            return fail(&format!("{} exists and is not empty: remove it or pick another --name/--store", dir.display()));
        }
        let free = free_disk(&parent) as f64;
        let need = cli.disk_factor * expected_raw as f64 + cli.min_free_gb * GB;
        if free < need {
            return fail(&format!(
                "not enough free disk on {}: {:.1} GB free, need {:.1} GB (= {} x {:.1} GB expected raw text + {} GB reserve). Nothing was written.",
                parent.display(), free / GB, need / GB, cli.disk_factor, expected_raw as f64 / GB, cli.min_free_gb
            ));
        }
    }
    unsafe { libc::signal(libc::SIGINT, on_sigint as *const () as usize) };
    let sh = Arc::new(Shared::default());
    sh.delete_on_abort.store(!cli.query_only, Relaxed);
    watchdog(sh.clone(), cli.clone(), t_main);

    let (g_mbs, g_sps, _) = gen_speed(&cli);
    eprintln!("generator alone: {g_mbs:.0} MB/s of text, {g_sps:.0} spans/s (one core)");

    let mut res = json!({"name": cli.name(), "flags": cli.json(), "generator": {"mb_per_s": g_mbs, "spans_per_s": g_sps},
        "machine": {"cores": std::thread::available_parallelism().map_or(0, |n| n.get()), "ram_gb": ram_bytes() as f64 / GB,
                    "os": std::env::consts::OS, "arch": std::env::consts::ARCH}});
    let mut ok = true;
    let cleanup = |keep_store: bool| {
        if !keep_store && !cli.query_only {
            let _ = std::fs::remove_dir_all(&dir);
        }
    };

    // ---- ingest (or only regenerate the truth)
    let (truth, all) = if cli.query_only {
        eprintln!("--query-only: regenerating the truth (generator, nothing is written)");
        run_generator(&cli, &sh, cli.verify, |_| true)
    } else {
        eprintln!("ingest: {} spans x {} B mean = {:.2} GB raw text -> {}", cli.spans, cli.span_bytes, expected_raw as f64 / GB, dir.display());
        sh.ingesting.store(true, Relaxed);
        let t_ing = Instant::now();
        let opts = Options { writer_heap_bytes: (cli.heap_mb * MB) as usize, indexing_threads: cli.threads, cluster_by_trace: cli.cluster,
            commit_interval: None, // the harness commits every --commit-mb
            compression: magpiedb::Compression::Zstd(cli.zstd_level),
            docstore_block_bytes: cli.block_bytes,
            durability: match cli.durability.as_str() { "os" => magpiedb::Durability::Os, "disk" => magpiedb::Durability::Disk, _ => magpiedb::Durability::None },
            pieces: cli.pieces,
            merge_threads: cli.merge_threads,
            ..Options::default() };
        let store = match Store::open(&dir, opts) {
            Ok(s) => s,
            Err(e) => {
                cleanup(false);
                return fail(&format!("open: {e}"));
            }
        };
        let (tx, rx) = sync_channel::<Batch>(1024);
        let budget = Arc::new(Budget { used: Mutex::new(0), cv: Condvar::new() });
        let producer = {
            let (cli, sh, budget) = (cli.clone(), sh.clone(), budget.clone());
            std::thread::spawn(move || run_generator(&cli, &sh, cli.verify, |b| { budget.acquire(b.1); tx.send(b).is_ok() }))
        };
        let (commit_bytes, mut since, mut commits) = (cli.commit_mb * MB, 0u64, Vec::<f64>::new());
        let mut err = None;
        // ANU-89: where each commit spent its time (`testing::COMMIT_TIMES`, timers of the engine): one row per commit,
        // the change of every part since the commit before (ms; counts as they are), and the spans written.
        let parts = std::cell::RefCell::new((magpiedb::testing::commit_times(), Vec::<Value>::new()));
        let commit = |store: &Store, commits: &mut Vec<f64>| {
            let t = Instant::now();
            let r = store.commit();
            commits.push(t.elapsed().as_secs_f64() * 1000.0);
            let now = magpiedb::testing::commit_times();
            let mut p = parts.borrow_mut();
            let row: Vec<Value> = (0..now.len()).map(|i| {
                let name = magpiedb::testing::COMMIT_TIME_NAMES[i];
                if name.contains("(count, not a sum)") { json!(now[i]) }
                else if name.contains("(count)") { json!(now[i] - p.0[i]) }
                else { json!(((now[i] - p.0[i]) as f64 / 1e5).round() / 10.0) }
            }).chain([json!(commits.last().copied().unwrap_or(0.0)), json!(sh.spans_written.load(Relaxed))]).collect();
            p.0 = now;
            p.1.push(Value::Array(row));
            if p.1.len() % 100 == 0 {
                eprintln!("commit {}: {} ms; parts {}", p.1.len(), commits.last().copied().unwrap_or(0.0).round(), serde_json::to_string(p.1.last().unwrap()).unwrap());
            }
            r
        };
        for (spans, mem, raw) in rx.iter() {
            let n = spans.len() as u64;
            if let Err(e) = store.write(spans) {
                err = Some(format!("write: {e}"));
                break;
            }
            budget.release(mem);
            sh.spans_written.fetch_add(n, Relaxed);
            sh.raw_written.fetch_add(raw, Relaxed);
            since += raw;
            if since >= commit_bytes {
                since = 0;
                if let Err(e) = commit(&store, &mut commits) {
                    err = Some(format!("commit: {e}"));
                    break;
                }
            }
        }
        if err.is_none() {
            err = commit(&store, &mut commits).err().map(|e| format!("final commit: {e}"));
        }
        if let Some(e) = err {
            drop(rx);
            cleanup(false);
            return fail(&e);
        }
        let (truth, all) = producer.join().unwrap();
        // What the pointer writer did (counts; gate 6: a run with --pieces that made no pointer measures nothing of it).
        res["writer_counts"] = magpiedb::testing::PIECE_NAMES.iter().zip(magpiedb::testing::piece_counts(&store)).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>().into();
        // Gate 6 (G6-BUDGET): the byte budgets of the writer of the load (W and its sublimits, R, S), read before
        // its close, outside every clock that matters (the load's seconds include the close).
        res["budget"] = magpiedb::testing::ledger(&store);
        if let Err(e) = store.close() {
            cleanup(false);
            return fail(&format!("close: {e}"));
        }
        let secs = t_ing.elapsed().as_secs_f64();
        sh.ingesting.store(false, Relaxed);
        let (disk, segs) = dir_stats(&dir);
        let mut cm = commits.clone();
        let peak = peak_rss();
        eprintln!(
            "ingest done: {:.1}s, {:.0} MB/s, {:.0} spans/s, disk {:.2} GB ({:.3} of raw), {} segments, peak RSS {:.2} GB, {} commits (p50 {:.0} ms, p99 {:.0} ms, max {:.0} ms)",
            secs, truth.raw_bytes as f64 / MB as f64 / secs, truth.spans as f64 / secs, disk as f64 / GB, disk as f64 / truth.raw_bytes as f64,
            segs, peak as f64 / GB, commits.len(), pct(&mut cm, 0.5), pct(&mut cm, 0.99), pct(&mut cm, 1.0)
        );
        let o = res.as_object_mut().unwrap();
        o.insert("ingest_seconds".into(), secs.into());
        o.insert("ingest_spans_per_sec".into(), (truth.spans as f64 / secs).into());
        o.insert("ingest_mb_per_sec".into(), (truth.raw_bytes as f64 / MB as f64 / secs).into());
        o.insert("disk_bytes".into(), disk.into());
        o.insert("raw_bytes".into(), truth.raw_bytes.into());
        o.insert("disk_over_raw".into(), (disk as f64 / truth.raw_bytes as f64).into());
        o.insert("segments".into(), segs.into());
        o.insert("peak_rss_mb_ingest".into(), (peak / MB).into());
        o.insert("peak_anon_mb_ingest".into(), (sh.peak_rss.load(Relaxed) / MB).into());
        o.insert("commits".into(), json!({"n": commits.len(), "all_ms": commits, "p50_ms": pct(&mut cm, 0.5), "p99_ms": pct(&mut cm, 0.99), "max_ms": pct(&mut cm, 1.0)}));
        let names: Vec<&str> = magpiedb::testing::COMMIT_TIME_NAMES.iter().copied().chain(["commit as the harness saw it (ms)", "spans written at the commit"]).collect();
        o.insert("commit_parts".into(), json!({"names": names, "ms_or_count_per_commit": parts.borrow().1}));
        o.insert("samples".into(), Value::Array(sh.samples.lock().unwrap().clone()));
        (truth, all)
    };
    sh.delete_on_abort.store(!cli.query_only && !cli.keep, Relaxed);
    res["truth"] = truth_summary(&truth);

    // ---- verify the streaming truth by brute force
    if cli.verify {
        let b = verify::brute(&all, truth.q20_cost_min);
        let d = verify::diff(&truth, &b);
        eprintln!("verify: {} spans, {}", all.len(), if d.is_empty() { "streaming truth == brute-force truth".to_string() } else { format!("MISMATCH in {d:?}") });
        res["verify"] = json!({"ok": d.is_empty(), "differs": d});
        ok &= d.is_empty();
    }
    drop(all);

    // ---- queries on a read-only reopen
    let st = match Store::open(&dir, Options { read_only: true, ..Options::default() }) {
        Ok(s) => s,
        Err(e) => {
            cleanup(cli.keep);
            return fail(&format!("reopen read-only: {e}"));
        }
    };
    let (spans, traces) = (st.span_count(), st.trace_count());
    let counts_ok = spans == truth.spans && traces == truth.traces;
    eprintln!("store holds {spans} spans, {traces} traces; truth says {} and {}: {}", truth.spans, truth.traces, if counts_ok { "ok" } else { "MISMATCH" });
    res["counts"] = json!({"ok": counts_ok, "store_spans": spans, "store_traces": traces});
    ok &= counts_ok;
    if counts_ok {
        let (q, q_ok) = queries::sequential_only(&st, &truth, &cli.only, cli.runs);
        res["queries"] = q;
        ok &= q_ok;
        let (c, c_ok) = queries::concurrent(&st, &truth, cli.conc_threads, cli.conc_secs);
        res["concurrency"] = c;
        ok &= c_ok;
    } else {
        eprintln!("skipping queries: the store does not match the generator (same flags and --seed as the ingest?)");
    }
    drop(st);
    sh.stop.store(true, Relaxed);
    res["peak_rss_mb"] = (peak_rss() / MB).into();
    res["peak_anon_mb"] = (sh.peak_rss.load(Relaxed) / MB).into();
    res["ok"] = ok.into();
    res["total_seconds"] = t_main.elapsed().as_secs_f64().into();
    let out = cli.out();
    if let Some(p) = out.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::write(&out, serde_json::to_string_pretty(&res).unwrap());
    eprintln!("result: {}", out.display());
    cleanup(cli.keep);
    if cli.keep && !cli.query_only {
        eprintln!("store kept: {}", dir.display());
    }
    if ok { 0 } else { 1 }
}

/// `pages` on a kept store (pages.rs). Writes only to `--out`, never to results/ by default.
/// `pages` and `segments`: a report on a kept store, opened read-only. Prints JSON and writes it to `--out`.
fn cmd_report(cli: Cli, name: &str, run: fn(&Store) -> Result<serde_json::Value, String>) -> i32 {
    let st = match Store::open(cli.dir(), Options { read_only: true, ..Options::default() }) {
        Ok(s) => s,
        Err(e) => return fail(&format!("open {}: {e}", cli.dir().display())),
    };
    match run(&st) {
        Ok(v) => {
            let text = serde_json::to_string_pretty(&v).unwrap();
            println!("{text}");
            if let Some(out) = &cli.out {
                let _ = std::fs::write(out, text);
            }
            0
        }
        Err(e) => fail(&format!("{name}: {e}")),
    }
}

/// `retention` on a kept store (retention.rs): drops its oldest part. `delete` on a kept store (delete.rs): deletes
/// the traces of one user and purges. `scores` on a kept store (scores.rs): writes scores and runs their sums. Each
/// changes the store. `reopen` (reopen.rs): the time to open it again, as its writer and read-only. Prints JSON and
/// writes it to `--out`.
fn cmd_retention(cli: Cli, what: &str) -> i32 {
    let delete = what == "delete";
    let res = match what {
        "touch" => touch::run(&cli.dir(), cli.every, cli.rebuild),
        "delete" => delete::run(&cli.dir(), &cli.user),
        "scores" => scores::run(&cli.dir(), cli.scores),
        "reopen" => reopen::run(&cli.dir()),
        _ => retention::run(&cli.dir(), cli.keep_share, cli.steps, cli.rewrite_dead),
    };
    match res {
        Ok(mut v) => {
            v["pieces"] = cli.pieces.into(); // the option of every writer open of this command
            let text = serde_json::to_string_pretty(&v).unwrap();
            println!("{text}");
            if let Some(out) = &cli.out {
                let _ = std::fs::write(out, text);
            }
            if v["pass"] == true { 0 } else { 1 }
        }
        Err(e) => fail(&format!("{}: {e}", if delete { "delete" } else { what })),
    }
}

/// `prefix` (prefix.rs): the checks of `run` on a store whose load was stopped before its end. Writes `--out`.
fn cmd_prefix(cli: Cli) -> i32 {
    match prefix::run(&cli, cli.follow.as_deref(), cli.pid, cli.load_out.as_deref()) {
        Ok((v, ok)) => {
            let out = cli.out();
            let _ = std::fs::write(&out, serde_json::to_string_pretty(&v).unwrap());
            eprintln!("result: {}", out.display());
            if ok { 0 } else { 1 }
        }
        Err(e) => fail(&format!("prefix: {e}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: magpie-scale <run|gen-only|pages|segments|retention|delete|scores|touch|reopen|prefix> [--spans N] [--span-bytes B] [--spans-per-trace K] [--users U] [--store DIR] [--name NAME]\n  [--threads T] [--cluster] [--heap-mb M] [--commit-mb M] [--max-rss-gb G] [--min-free-disk-gb G] [--keep] [--query-only]\n  [--out FILE] [--interleave W] [--seed S] [--verify] [--disk-factor F] [--conc-secs S] [--conc-threads T] [--only Q18,Q14] [--runs 8] [--merge-threads M]\n  retention: [--keep-share 0.5] [--steps 1] [--rewrite-dead]\n  delete: [--user user_0]\n  scores: [--scores 1000000]\n  touch: [--every 100] [--rebuild]\n  prefix: the flags of the stopped run, [--follow LOG --pid P] [--load-out FILE]\n  run, delete, retention, scores, touch, reopen, prefix: [--pieces] (Options::pieces on every writer open; default off)";
    let Some(cmd) = args.first() else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let cli = match Cli::parse(&args[1..]) {
        Ok(c) => {
            PIECES.store(c.pieces, Relaxed);
            c
        }
        Err(e) => {
            eprintln!("{e}\n{usage}");
            std::process::exit(2);
        }
    };
    std::process::exit(match cmd.as_str() {
        "run" => cmd_run(cli),
        "gen-only" => cmd_gen_only(cli),
        "pages" => cmd_report(cli, "pages", pages::run),
        "segments" => cmd_report(cli, "segments", segments::run),
        "retention" | "delete" | "scores" | "touch" | "reopen" => cmd_retention(cli, cmd),
        "prefix" => cmd_prefix(cli),
        _ => {
            eprintln!("{usage}");
            2
        }
    });
}
