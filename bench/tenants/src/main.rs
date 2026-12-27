//! magpie-tenants: what many customers (tenants) in one process cost (ANU-34). See README.md.
//!
//! `many`: option A, one store per tenant. Opens N stores in one process (at most `--cap` at once), writes a long
//! tail of spans to them (tenant of rank r gets top / r spans), commits, queries each and checks the answers.
//! Reports memory (`phys_footprint`), threads, open files, times, segments and disk per tenant.
//!
//! `shared`: option B without an engine change. One store holds every tenant; the tenant is in `service` (an exact
//! string field, like a future `tenant_id`) and in an attribute. Each query is run with the tenant filter on the
//! shared store and without it on the tenant's own store: the answers must be equal, and the times show what the
//! always-on filter costs.

use std::path::{Path, PathBuf};
use std::time::Instant;

use magpiedb::{Durability, Filter, GroupBy, Metric, Options, Sort, Span, StrField, Store, Text, TraceFilter, TraceQuery};
use serde_json::{json, Value};

const USAGE: &str = "usage: magpie-tenants many|shared|cycle [flags]
  cycle: open and close one store --rounds times (with 10 spans, a write and a commit each time); memory every 10%
  --tenants N          number of tenants (default 100)
  --top N              spans of the biggest tenant; rank r gets top/r, at least --min, a multiple of 5 (10000)
  --min N              spans of the smallest tenants (5)
  --span-bytes N       text per span, input + output (500)
  --rounds N           writes per tenant, each followed by a commit (2)
  --cap N              many: stores open at once; tenants go in groups of N (default: all)
  --knobs default|small  small: 15 MB writer heap, durability os, 8 MB queue, 10k cached spans
  --durability none|os|disk   overrides the knobs
  --pieces             the stores keep a repeated piece once (Options::pieces); without it they do not
  --heap-mb N          overrides the knobs (Tantivy's minimum is 15)
  --reopen             many: at the end, open each store again, count, close (the cost of open on demand)
  --reps N             shared: runs of each query; the median is reported (15)
  --work DIR           stores go here, deleted at the end unless --keep (default: $TMPDIR/magpie-tenants)
  --out FILE           write the JSON report here too
  --max-gb F           stop opening stores above this phys_footprint (5)
  --pause-secs N       many: sleep with the first group open (to inspect the process)
  --keep               keep the stores";

struct Cfg {
    tenants: usize,
    top: u64,
    min: u64,
    span_bytes: usize,
    rounds: u64,
    cap: usize,
    knobs: String,
    opts: Options,
    reopen: bool,
    reps: usize,
    work: PathBuf,
    out: Option<PathBuf>,
    max_gb: f64,
    keep: bool,
    /// many: sleep this long with the first group open, after the queries (to look at the process with `vmmap`).
    pause_secs: u64,
}

fn parse(args: &[String]) -> Result<Cfg, String> {
    let mut c = Cfg {
        tenants: 100, top: 10_000, min: 5, span_bytes: 500, rounds: 2, cap: 0, knobs: "default".into(), opts: Options::default(), reopen: false,
        reps: 15, work: std::env::temp_dir().join("magpie-tenants"), out: None, max_gb: 5.0, keep: false, pause_secs: 0,
    };
    let (mut durability, mut heap, mut pieces) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut v = || it.next().cloned().ok_or(format!("{a} needs a value"));
        let num = |s: String| s.parse::<u64>().map_err(|e| format!("{a}: {e}"));
        match a.as_str() {
            "--tenants" => c.tenants = num(v()?)? as usize,
            "--top" => c.top = num(v()?)?,
            "--min" => c.min = num(v()?)?,
            "--span-bytes" => c.span_bytes = num(v()?)? as usize,
            "--rounds" => c.rounds = num(v()?)?.max(1),
            "--cap" => c.cap = num(v()?)? as usize,
            "--knobs" => c.knobs = v()?,
            "--durability" => durability = Some(v()?),
            "--heap-mb" => heap = Some(num(v()?)? as usize),
            "--reopen" => c.reopen = true,
            "--reps" => c.reps = num(v()?)?.max(1) as usize,
            "--work" => c.work = PathBuf::from(v()?),
            "--out" => c.out = Some(PathBuf::from(v()?)),
            "--max-gb" => c.max_gb = v()?.parse().map_err(|e| format!("--max-gb: {e}"))?,
            "--keep" => c.keep = true,
            "--pieces" => pieces = true,
            "--pause-secs" => c.pause_secs = num(v()?)?,
            _ => return Err(format!("unknown flag {a}")),
        }
    }
    if c.cap == 0 {
        c.cap = c.tenants;
    }
    // The commit timer is off in both: the program commits each store itself and times it. A real store commits on
    // its timer (500 ms by default) after its first uncommitted write, so each active tenant commits on its own.
    c.opts = match c.knobs.as_str() {
        "default" => Options { commit_interval: None, ..Options::default() },
        "small" => Options {
            durability: Durability::Os,
            commit_interval: None,
            max_queued_bytes: 8 << 20,
            writer_heap_bytes: 15 << 20,
            trace_cache_spans: 10_000,
            ..Options::default()
        },
        k => return Err(format!("--knobs {k}: must be default or small")),
    };
    // Off without the flag, as bench/scale and stress: never the default of the engine. `options` of the result says it.
    c.opts.pieces = pieces;
    if let Some(d) = durability {
        c.opts.durability = match d.as_str() {
            "none" => Durability::None,
            "os" => Durability::Os,
            "disk" => Durability::Disk,
            _ => return Err("--durability must be none, os or disk".into()),
        };
    }
    if let Some(h) = heap {
        c.opts.writer_heap_bytes = h << 20;
    }
    Ok(c)
}

// ---- the process: memory, threads, open files ----

/// Memory the process uses (`phys_footprint` on macOS, as in bench/scale). Files mapped into memory are not counted.
fn footprint() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, &mut info as *mut _ as *mut libc::rusage_info_t) };
        if rc == 0 {
            return info.ri_phys_footprint;
        }
    }
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix("RssAnon:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).unwrap_or(0) * 1024
}

/// (threads, virtual bytes) of this process.
fn threads() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    {
        let mut t: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        let rc = unsafe { libc::proc_pidinfo(std::process::id() as i32, libc::PROC_PIDTASKINFO, 0, &mut t as *mut _ as *mut libc::c_void, size) };
        if rc == size {
            return (t.pti_threadnum as u64, t.pti_virtual_size);
        }
    }
    (std::fs::read_dir("/proc/self/task").map_or(0, |d| d.count() as u64), 0)
}

/// Open file descriptors (the listing itself holds one).
fn fds() -> u64 {
    let d = if cfg!(target_os = "macos") { "/dev/fd" } else { "/proc/self/fd" };
    std::fs::read_dir(d).map_or(0, |d| d.count() as u64).saturating_sub(1)
}

fn stats() -> Value {
    let (t, v) = threads();
    json!({"footprint_mb": mb(footprint()), "threads": t, "fds": fds(), "virtual_gb": v as f64 / (1u64 << 30) as f64})
}

fn mb(b: u64) -> f64 {
    (b as f64 / (1 << 20) as f64 * 10.0).round() / 10.0
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// p50, p90, p99, max and sum of times in ms.
fn dist(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return json!({"n": 0});
    }
    v.sort_by(f64::total_cmp);
    let p = |q: f64| (v[((v.len() - 1) as f64 * q).round() as usize] * 1000.0).round() / 1000.0;
    json!({"n": v.len(), "p50": p(0.5), "p90": p(0.9), "p99": p(0.99), "max": p(1.0), "sum": (v.iter().sum::<f64>() * 10.0).round() / 10.0})
}

fn udist(mut v: Vec<u64>) -> Value {
    if v.is_empty() {
        return json!({"n": 0});
    }
    v.sort_unstable();
    let p = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    json!({"n": v.len(), "min": v[0], "p50": p(0.5), "p90": p(0.9), "max": p(1.0), "sum": v.iter().sum::<u64>()})
}

fn files_in(p: &Path) -> u64 {
    std::fs::read_dir(p).map_or(0, |d| {
        d.filter_map(|e| e.ok()).map(|e| if e.path().is_dir() { files_in(&e.path()) } else { 1 }).sum()
    })
}

fn free_disk(p: &Path) -> u64 {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return u64::MAX;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

// ---- the data ----

const WORDS: [&str; 32] = [
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet", "kilo", "lima", "mike", "november", "oscar",
    "papa", "quebec", "romeo", "sierra", "tango", "uniform", "victor", "whiskey", "xray", "yankee", "zulu", "refund", "policy", "order",
    "invoice", "weather", "search",
];

fn mix(a: u64, b: u64) -> u64 {
    let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_add(0xD1B5_4A32_D192_ED03);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^ (x >> 29)
}

fn text(seed: u64, first: &str, bytes: usize) -> String {
    let mut s = String::with_capacity(bytes + 16);
    s.push_str(first);
    let mut i = 0;
    while s.len() < bytes {
        s.push(' ');
        s.push_str(WORDS[(mix(seed, i) % WORDS.len() as u64) as usize]);
        i += 1;
    }
    s
}

/// Spans of a tenant of rank r (1 = biggest).
fn tenant_spans(c: &Cfg, r: usize) -> u64 {
    (c.top / r as u64).max(c.min).div_ceil(5) * 5
}

fn tenant(r: usize) -> String {
    format!("tenant{r}")
}

/// Span k of tenant r: 5 spans per trace. `prefix` goes before the trace id (a shared store needs ids unique across
/// tenants). The tenant is in `service` and in the attribute `tenant`.
fn span(r: usize, k: u64, bytes: usize, prefix: &str) -> Span {
    let (t, i) = (k / 5, k % 5);
    let kinds = ["agent_run", "model_generation", "tool_call", "model_generation", "tool_call"];
    let mut s = Span::new(format!("{prefix}t{t}"), format!("s{k}"), kinds[i as usize], 1_700_000_000_000 + k as i64 * 1000);
    if i > 0 {
        s.parent_span_id = Some(format!("s{}", k - i));
    }
    s.name = format!("step{i}");
    s.ended_at = Some(s.started_at + 10);
    s.user_id = Some(format!("user{}", t % 50));
    let h = mix(r as u64, k);
    if i == 1 || i == 3 {
        s.model = Some(if h & 1 == 0 { "gpt-x" } else { "claude-y" }.into());
        s.input_tokens = 100 + h % 900;
        s.output_tokens = 10 + h % 90;
        s.cost = Some((h % 1000) as f64 / 1e6);
    }
    s.service = Some(tenant(r));
    s.attributes = Some(json!({"tenant": tenant(r)}));
    s.input = text(h, "marker", bytes / 2);
    s.output = text(h ^ 1, &format!("only{r}"), bytes / 2);
    s
}

fn spans(c: &Cfg, r: usize, round: u64, prefix: &str) -> Vec<Span> {
    let n = tenant_spans(c, r);
    // whole traces per round
    let per = (n / 5).div_ceil(c.rounds) * 5;
    (round * per..((round + 1) * per).min(n)).map(|k| span(r, k, c.span_bytes, prefix)).collect()
}

fn words(w: &str) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

// ---- option A ----

/// The answers a tenant's store must give. Returns the failures.
fn check(st: &Store, r: usize, n: u64, others: usize) -> Vec<String> {
    let mut f = vec![];
    let mut is = |what: &str, got: magpiedb::Result<u64>, want: u64| match got {
        Ok(g) if g == want => {}
        x => f.push(format!("{}: {what} = {x:?}, expected {want}", tenant(r))),
    };
    is("count(marker)", st.count(&words("marker")), n);
    is(&format!("count(only{r})"), st.count(&words(&format!("only{r}"))), n);
    // another tenant's word: never in this store
    let other = if r == 1 { 2.min(others) } else { 1 };
    if other != r {
        is(&format!("count(only{other})"), st.count(&words(&format!("only{other}"))), 0);
    }
    is("find_traces", st.find_traces(&TraceQuery { limit: 10, ..Default::default() }).map(|t| t.count), n / 5);
    is("aggregate(All)", st.aggregate(&Filter::default(), GroupBy::All, &[Metric::TotalTokens]).map(|g| g.first().map_or(0, |g| g.count)), n);
    f
}

fn many(c: &Cfg) -> Result<Value, String> {
    let mut rep = json!({"mode": "many", "tenants": c.tenants, "cap": c.cap, "knobs": c.knobs, "options": format!("{:?}", c.opts),
        "top": c.top, "min": c.min, "span_bytes": c.span_bytes, "rounds": c.rounds,
        "spans_total": (1..=c.tenants).map(|r| tenant_spans(c, r)).sum::<u64>(),
        "note": "times: busy machine (other builds ran), not results. Memory, threads, files, segments and disk are counts."});
    rep["baseline"] = stats();
    let (mut open_ms, mut write_ms, mut commit_ms, mut query_ms, mut close_ms) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut disk, mut disk_small, mut files, mut segs) = (vec![], vec![], vec![], vec![]);
    let mut failures: Vec<String> = vec![];
    let mut peak = json!(null);
    let mut peak_open = 0usize;
    // The first failure: of an open (thread or memory limit), and of a write or commit.
    let (mut broke, mut wbroke): (Option<Value>, Option<Value>) = (None, None);
    let ranks: Vec<usize> = (1..=c.tenants).collect();
    let mut opened_total = 0usize;
    'groups: for group in ranks.chunks(c.cap) {
        let mut open: Vec<(usize, Store)> = Vec::with_capacity(group.len());
        for &r in group {
            let t = Instant::now();
            let res = std::panic::catch_unwind(|| Store::open(c.work.join(tenant(r)), c.opts.clone()));
            match res {
                Ok(Ok(s)) => {
                    open_ms.push(ms(t));
                    open.push((r, s));
                }
                Ok(Err(e)) => {
                    broke = Some(json!({"at_store": opened_total + open.len() + 1, "error": e.to_string(), "stats": stats()}));
                    break;
                }
                Err(_) => {
                    broke = Some(json!({"at_store": opened_total + open.len() + 1, "error": "panic in Store::open", "stats": stats()}));
                    break;
                }
            }
            if footprint() as f64 > c.max_gb * (1u64 << 30) as f64 {
                broke = Some(json!({"at_store": opened_total + open.len(), "error": format!("phys_footprint over --max-gb {}", c.max_gb), "stats": stats()}));
                break;
            }
        }
        if rep.get("after_open").is_none() {
            rep["after_open"] = stats();
            rep["after_open"]["stores"] = json!(open.len());
        }
        for round in 0..c.rounds {
            if wbroke.is_some() {
                break;
            }
            for (r, st) in &open {
                let batch = spans(c, *r, round, "");
                if batch.is_empty() {
                    continue;
                }
                let t = Instant::now();
                if let Err(e) = st.upsert(batch) {
                    wbroke = Some(json!({"open_stores": open.len(), "phase": format!("upsert round {round}, {}", tenant(*r)), "error": e.to_string(), "stats": stats()}));
                    break;
                }
                write_ms.push(ms(t));
            }
            for (r, st) in &open {
                if wbroke.is_some() {
                    break;
                }
                let t = Instant::now();
                if let Err(e) = st.commit() {
                    wbroke = Some(json!({"open_stores": open.len(), "phase": format!("commit round {round}, {}", tenant(*r)), "error": e.to_string(), "stats": stats()}));
                    break;
                }
                commit_ms.push(ms(t));
            }
            if rep.get("after_first_commit").is_none() {
                rep["after_first_commit"] = stats();
            }
        }
        rep.as_object_mut().unwrap().entry("after_writes").or_insert(stats());
        let write_broke = wbroke.is_some();
        for (r, st) in open.iter().filter(|_| !write_broke) {
            segs.push(st.segment_count() as u64);
            let n = tenant_spans(c, *r);
            let t = Instant::now();
            failures.extend(check(st, *r, n, c.tenants));
            query_ms.push(ms(t));
        }
        if c.pause_secs > 0 && opened_total == 0 {
            eprintln!("magpie-tenants: pid {}, {} stores open, pausing {} s", std::process::id(), open.len(), c.pause_secs);
            std::thread::sleep(std::time::Duration::from_secs(c.pause_secs));
        }
        let s = stats();
        if open.len() >= peak_open {
            (peak, peak_open) = (s, open.len());
        }
        for (r, st) in open {
            opened_total += 1;
            if write_broke {
                let _ = st.close(); // a writer that failed refuses to close cleanly
                continue;
            }
            let d = st.disk_bytes().map_err(|e| e.to_string())?;
            disk.push(d);
            if tenant_spans(c, r) == tenant_spans(c, c.tenants) {
                disk_small.push(d);
            }
            files.push(files_in(&c.work.join(tenant(r))));
            let t = Instant::now();
            st.close().map_err(|e| format!("{}: close: {e}", tenant(r)))?;
            close_ms.push(ms(t));
        }
        if broke.is_some() || wbroke.is_some() {
            break 'groups;
        }
    }
    rep["broke_open"] = broke.unwrap_or(json!(null));
    rep["broke_write"] = wbroke.unwrap_or(json!(null));
    rep["stores_done"] = json!(opened_total);
    rep["peak_all_open"] = peak;
    rep["peak_all_open"]["stores"] = json!(peak_open);
    rep["after_close"] = stats();
    rep["open_ms"] = dist(open_ms);
    rep["write_ms"] = dist(write_ms);
    rep["commit_ms"] = dist(commit_ms);
    rep["query_check_ms"] = dist(query_ms);
    rep["close_ms"] = dist(close_ms);
    rep["span_segments_after_writes"] = udist(segs);
    rep["disk_bytes_per_store"] = udist(disk);
    rep["disk_bytes_smallest_tenants"] = udist(disk_small);
    rep["smallest_tenant_spans"] = json!(tenant_spans(c, c.tenants));
    rep["files_per_store"] = udist(files);
    if c.reopen && rep["broke_write"].is_null() {
        let (mut o, mut q, mut cl, mut segs2) = (vec![], vec![], vec![], vec![]);
        for r in 1..=opened_total {
            let t = Instant::now();
            let st = Store::open(c.work.join(tenant(r)), c.opts.clone()).map_err(|e| format!("reopen {}: {e}", tenant(r)))?;
            o.push(ms(t));
            segs2.push(st.segment_count() as u64);
            let t = Instant::now();
            match st.count(&words("marker")) {
                Ok(n) if n == tenant_spans(c, r) => {}
                x => failures.push(format!("reopen {}: count(marker) = {x:?}", tenant(r))),
            }
            q.push(ms(t));
            let t = Instant::now();
            st.close().map_err(|e| e.to_string())?;
            cl.push(ms(t));
        }
        rep["reopen"] = json!({"open_ms": dist(o), "first_count_ms": dist(q), "close_ms": dist(cl), "span_segments": udist(segs2)});
    }
    rep["end"] = stats();
    rep["failures"] = json!(failures);
    Ok(rep)
}

/// A router opens and closes stores all day: memory must not grow with the number of cycles.
fn cycle(c: &Cfg) -> Result<Value, String> {
    let e = |e: magpiedb::Error| e.to_string();
    let dir = c.work.join("cycle");
    let empty = Store::open(&dir, c.opts.clone()).map_err(e)?;
    let empty_disk = (empty.disk_bytes().map_err(e)?, files_in(&dir));
    empty.close().map_err(e)?;
    let mut points = vec![json!({"cycles": 0, "stats": stats()})];
    for i in 0..c.rounds {
        let st = Store::open(&dir, c.opts.clone()).map_err(e)?;
        st.upsert((i * 10..i * 10 + 10).map(|k| span(1, k, c.span_bytes, ""))).map_err(e)?;
        st.commit().map_err(e)?;
        if st.count(&words("marker")).map_err(e)? != (i + 1) * 10 {
            return Err(format!("cycle {i}: wrong count"));
        }
        st.close().map_err(e)?;
        if (i + 1) % (c.rounds / 10).max(1) == 0 {
            points.push(json!({"cycles": i + 1, "stats": stats()}));
        }
    }
    Ok(json!({"mode": "cycle", "options": format!("{:?}", c.opts), "empty_store": {"disk_bytes": empty_disk.0, "files": empty_disk.1}, "points": points, "failures": []}))
}

// ---- option B, estimated ----

/// An answer as text, to compare the shared store's with the own store's.
fn s<T: std::fmt::Debug>(v: magpiedb::Result<T>) -> Result<String, String> {
    v.map(|x| format!("{x:?}")).map_err(|e| e.to_string())
}

/// Runs `f` `reps` times; (median ms, the answer of the last run).
fn timed<T>(reps: usize, mut f: impl FnMut() -> T) -> (f64, T) {
    let mut v = Vec::with_capacity(reps);
    let mut out = None;
    for _ in 0..reps {
        let t = Instant::now();
        out = Some(f());
        v.push(ms(t));
    }
    v.sort_by(f64::total_cmp);
    ((v[v.len() / 2] * 1000.0).round() / 1000.0, out.unwrap())
}

fn shared(c: &Cfg) -> Result<Value, String> {
    let opts = Options { durability: Durability::None, ..c.opts.clone() };
    let e = |e: magpiedb::Error| e.to_string();
    let sh = Store::open(c.work.join("shared"), opts.clone()).map_err(e)?;
    let own: Vec<Store> = (1..=c.tenants).map(|r| Store::open(c.work.join("own").join(tenant(r)), opts.clone())).collect::<Result<_, _>>().map_err(e)?;
    // Interleaved, as live traffic: the shared store's segments mix the tenants.
    for round in 0..c.rounds {
        for r in 1..=c.tenants {
            own[r - 1].upsert(spans(c, r, round, "")).map_err(e)?;
            sh.upsert(spans(c, r, round, &format!("{}:", tenant(r)))).map_err(e)?;
        }
        sh.commit().map_err(e)?;
        for s in &own {
            s.commit().map_err(e)?;
        }
    }
    let mut rep = json!({"mode": "shared", "tenants": c.tenants, "top": c.top, "min": c.min, "span_bytes": c.span_bytes, "rounds": c.rounds,
        "knobs": c.knobs, "pieces": c.opts.pieces, "reps": c.reps, "shared_spans": sh.span_count(), "shared_segments": sh.segment_count(),
        "note": "times: busy machine (other builds ran), not results; median of --reps runs, warm (files in the OS cache)."});
    rep["disk_bytes"] = json!({"shared": sh.disk_bytes().map_err(e)?, "own_sum": own.iter().map(|s| s.disk_bytes().unwrap_or(0)).sum::<u64>()});
    let mut samples: Vec<usize> = vec![1, 2, c.tenants / 10, c.tenants / 2, c.tenants];
    samples.retain(|&r| r >= 1);
    samples.dedup();
    let mut rows = vec![];
    let mut failures: Vec<String> = vec![];
    for &r in &samples {
        let (o, t) = (&own[r - 1], tenant(r));
        let mut row = json!({"tenant": t, "spans": tenant_spans(c, r)});
        let with = |f: Filter| Filter { service: Some(t.clone()), ..f };
        let by_attr = |f: Filter| Filter { attributes: vec![("tenant".into(), json!(t))], ..f };
        let span_ids = |v: Vec<magpiedb::SpanRef>| v.into_iter().map(|s| (s.started_at, s.span_id)).collect::<Vec<_>>();
        let mut cmp = |name: &str, (ts, a): (f64, Result<String, String>), (to, b): (f64, Result<String, String>)| {
            if a.is_err() || a != b {
                failures.push(format!("{t} {name}: shared {a:?} != own {b:?}"));
            }
            row[name] = json!({"shared_filtered_ms": ts, "own_store_ms": to});
        };
        let reps = c.reps;
        cmp("count_text", timed(reps, || s(sh.count(&with(words("marker"))))), timed(reps, || s(o.count(&words("marker")))));
        cmp("count_text_attr", timed(reps, || s(sh.count(&by_attr(words("marker"))))), timed(reps, || s(o.count(&words("marker")))));
        cmp("count_word", timed(reps, || s(sh.count(&with(words("refund policy"))))), timed(reps, || s(o.count(&words("refund policy")))));
        cmp(
            "search_newest_50",
            timed(reps, || s(sh.search(&with(words("refund")), Sort::Newest, 50).map(span_ids))),
            timed(reps, || s(o.search(&words("refund"), Sort::Newest, 50).map(span_ids))),
        );
        let join = vec![Filter { kind: Some("tool_call".into()), ..words("invoice") }];
        cmp(
            "find_traces_join",
            timed(reps, || s(sh.find_traces(&TraceQuery { filter: TraceFilter { service: Some(t.clone()), ..Default::default() }, any_span: join.clone(), limit: 50, ..Default::default() }).map(|l| l.count))),
            timed(reps, || s(o.find_traces(&TraceQuery { any_span: join.clone(), limit: 50, ..Default::default() }).map(|l| l.count))),
        );
        // the right form: the tenant also inside the span condition, so the join reads only this tenant's spans
        let scoped = vec![with(join[0].clone())];
        cmp(
            "find_traces_join_scoped",
            timed(reps, || s(sh.find_traces(&TraceQuery { filter: TraceFilter { service: Some(t.clone()), ..Default::default() }, any_span: scoped.clone(), limit: 50, ..Default::default() }).map(|l| l.count))),
            timed(reps, || s(o.find_traces(&TraceQuery { any_span: join.clone(), limit: 50, ..Default::default() }).map(|l| l.count))),
        );
        cmp(
            "trace_list_50",
            timed(reps, || s(sh.find_traces(&TraceQuery { filter: TraceFilter { service: Some(t.clone()), ..Default::default() }, limit: 50, ..Default::default() }).map(|l| l.count))),
            timed(reps, || s(o.find_traces(&TraceQuery { limit: 50, ..Default::default() }).map(|l| l.count))),
        );
        // own store: the saved sums (no filter); shared: the tenant filter turns them off, every span is visited
        let m = [Metric::TotalTokens, Metric::CostNanos];
        cmp(
            "aggregate_by_model",
            timed(reps, || s(sh.aggregate(&with(Filter::default()), GroupBy::Field(StrField::Model), &m))),
            timed(reps, || s(o.aggregate(&Filter::default(), GroupBy::Field(StrField::Model), &m))),
        );
        // a forgotten filter: what the shared store returns without it
        let (_, leak) = timed(1, || sh.count(&words(&format!("only{}", if r == 1 { 2 } else { 1 }))).unwrap_or(0));
        row["no_filter_sees_other_tenant_spans"] = json!(leak);
        rows.push(row);
    }
    rep["queries"] = json!(rows);
    // Ids are per tenant: two tenants can send the same trace and span id. Keyed on (trace_id, span_id) alone, the
    // second upsert replaces the first tenant's span.
    let clash = Store::open(c.work.join("clash"), opts.clone()).map_err(e)?;
    let mut a = span(1, 0, 40, "");
    let mut b = span(2, 0, 40, "");
    a.service = Some(tenant(1));
    b.service = Some(tenant(2));
    clash.upsert(vec![a]).map_err(e)?;
    clash.upsert(vec![b]).map_err(e)?;
    clash.commit().map_err(e)?;
    rep["same_ids_two_tenants_upsert"] = json!({"spans_left": clash.span_count(), "tenant1_spans": clash.count(&Filter { service: Some(tenant(1)), ..Default::default() }).map_err(e)?});
    clash.close().map_err(e)?;
    sh.close().map_err(e)?;
    for s in own {
        s.close().map_err(e)?;
    }
    rep["failures"] = json!(failures);
    Ok(rep)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mode) = args.first().cloned() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let c = match parse(&args[1..]) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("magpie-tenants: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let need = (1..=c.tenants).map(|r| tenant_spans(&c, r)).sum::<u64>() * (c.span_bytes as u64 + 600) * 3 + (c.tenants as u64) * (1 << 20);
    let _ = std::fs::remove_dir_all(&c.work);
    std::fs::create_dir_all(&c.work).expect("work folder");
    if free_disk(&c.work) < need + (20u64 << 30) {
        eprintln!("magpie-tenants: needs about {} MB and 20 GB free on {}", need >> 20, c.work.display());
        std::process::exit(1);
    }
    let res = match mode.as_str() {
        "many" => many(&c),
        "shared" => shared(&c),
        "cycle" => cycle(&c),
        _ => Err(format!("unknown mode {mode}\n{USAGE}")),
    };
    if !c.keep {
        let _ = std::fs::remove_dir_all(&c.work);
    }
    match res {
        Ok(rep) => {
            let text = serde_json::to_string_pretty(&rep).unwrap();
            println!("{text}");
            if let Some(o) = &c.out {
                std::fs::write(o, text + "\n").expect("write --out");
            }
            let failed = rep["failures"].as_array().is_some_and(|f| !f.is_empty());
            std::process::exit(if failed { 1 } else { 0 });
        }
        Err(e) => {
            eprintln!("magpie-tenants: {e}");
            std::process::exit(1);
        }
    }
}
