//! What the engine asks for, in one process for each case; one line of JSON. To run it: copy it to
//! `crates/core/examples/measure.rs`, `cargo build --release -p magpiedb --example measure`, then
//!
//!     measure small <commits>             commits of one span, one after the other
//!     measure load <spans>                one load of spans with about 700 bytes of text, and one commit
//!     measure empty <stores> <0|1>        open stores with no write (1: with pieces)
//!     measure segments <segments> <commits>  commits of one span in a store with that many finished segments
//!     measure quiet <spans> <0|1>         one store (1: with pieces): live bytes after a load, after 15 quiet "minutes", and the next commit
//!
//! No write log (`Durability::None`): the disk is not in the numbers. The texts are made here from a fixed seed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::*;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        ASKED.fetch_add(l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        ASKED.fetch_add(l.size(), Relaxed);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n, Relaxed);
        LIVE.fetch_sub(l.size(), Relaxed);
        ASKED.fetch_add(n.saturating_sub(l.size()), Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// [user ms, system ms, minor page faults] of the process so far.
fn usage() -> [f64; 3] {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1e3 + t.tv_usec as f64 / 1e3;
    [ms(u.ru_utime), ms(u.ru_stime), u.ru_minflt as f64]
}

/// Resident bytes that belong to no file (Linux).
fn rss_anon() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find_map(|l| l.strip_prefix("RssAnon:")).map_or(0.0, |v| v.trim().trim_end_matches(" kB").trim().parse::<f64>().unwrap() / 1024.0)
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}

/// Words of a vocabulary of 200,000, the small numbers more often.
fn text(r: &mut Rng, words: usize) -> String {
    (0..words).map(|_| { let n = 1 + r.below(200_000); format!("w{:x} ", r.below(n)) }).collect()
}

fn span(trace: String, id: String, at: i64, input: String) -> Span {
    Span { input, output: "ok".into(), ended_at: Some(at + 5), ..Span::new(trace, id, "llm_call", at) }
}

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, indexing_threads: 1, ..Default::default() }
}

fn mb(b: usize) -> f64 {
    b as f64 / 1e6
}

/// `n` commits of one span each: what one costs.
fn commits(st: &Store, n: usize) -> serde_json::Value {
    let one = |i: usize| {
        st.write([span(format!("small{i}"), "s".into(), 1_760_000_000_000 + i as i64, format!("a few words {i}"))]).unwrap();
        st.commit().unwrap();
    };
    one(1_000_000);
    // (Change 19 of our Tantivy brought this counter. For a commit before it: take this line and `segments_opened` out.)
    let opened = || tantivy::postings::COUNTS.loaded_segments.load(Relaxed);
    let (u, t, asked, parts, open) = (usage(), Instant::now(), ASKED.load(Relaxed), testing::commit_times(), opened());
    (0..n).for_each(one);
    let (v, now) = (usage(), testing::commit_times());
    let each = |x: f64| x / n as f64;
    let at = |name: &str| testing::COMMIT_TIME_NAMES.iter().position(|n| n.starts_with(name)).unwrap_or_else(|| panic!("no counter {name:?}"));
    let count = |name: &str| each((now[at(name)] - parts[at(name)]) as f64);
    let part = |name: &str| count(name) / 1e6;
    serde_json::json!({
        "commits": n, "wall_ms": each(t.elapsed().as_secs_f64() * 1e3), "user_ms": each(v[0] - u[0]), "system_ms": each(v[1] - u[1]),
        "page_faults": each(v[2] - u[2]), "asked_mb": each(mb(ASKED.load(Relaxed) - asked)), "segments_opened": each((opened() - open) as f64),
        "reload_spans_ms": part("span index: reader reload"), "reload_traces_ms": part("traces index: reader reload"),
        "prepare_ms": part("span index: prepare_commit") + part("traces index: prepare_commit"), "index_commit_ms": part("span index: commit") + part("traces index: commit"),
        "rule_ms": part("span index merge rule: all") + part("traces index merge rule: all"), "rule_calls": count("span index merge rule: calls") + count("traces index merge rule: calls"),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| args[i].parse::<usize>().unwrap();
    let dir: PathBuf = std::env::temp_dir().join(format!("magpie-measure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut out = match args[0].as_str() {
        "small" => {
            let st = Store::open(&dir, opts()).unwrap();
            commits(&st, n(1))
        }
        "segments" => {
            // (With the smallest limit of a merge a segment of 1,100 spans is finished: it never merges again.)
            let st = Store::open(&dir, Options { final_segment_bytes: 1, ..opts() }).unwrap();
            for c in 0..n(1) {
                st.write((0..1_100).map(|i| span(format!("t{c}-{}", i / 6), format!("s{c}-{i}"), 1_000_000 + (c * 1_100 + i) as i64, format!("words of span {i}")))).unwrap();
                st.commit().unwrap();
            }
            std::thread::sleep(Duration::from_secs(2)); // the merges of the traces index
            let segments = [st.segments().unwrap().iter().filter(|s| s.index == "spans").count(), st.segments().unwrap().iter().filter(|s| s.index != "spans").count()];
            let mut v = commits(&st, n(2));
            v["segments"] = segments.to_vec().into();
            v
        }
        "load" => {
            let mut r = Rng(1);
            let batches: Vec<Vec<Span>> = (0..n(1) / 500).map(|b| (0..500).map(|i| { let k = b * 500 + i; span(format!("t{}", k / 20), format!("s{k}"), 1_760_000_000_000 + k as i64, text(&mut r, 100)) }).collect()).collect();
            let st = Store::open(&dir, opts()).unwrap();
            let (u, t) = (usage(), Instant::now());
            for b in batches {
                st.write(b).unwrap();
            }
            st.commit().unwrap();
            let v = usage();
            let wall = t.elapsed().as_secs_f64() * 1e3;
            serde_json::json!({"spans": n(1), "wall_ms": wall, "user_ms": v[0] - u[0], "system_ms": v[1] - u[1], "segments_after": st.segment_count()})
        }
        "empty" => {
            let pieces = n(2) == 1;
            // The options of a tenant's store in `magpie-server`.
            let o = || Options { pieces, durability: Durability::None, writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..Default::default() };
            drop(Store::open(dir.join("first"), o()).unwrap()); // what the process makes once
            let (live, rss) = (LIVE.load(Relaxed), rss_anon());
            let stores: Vec<Store> = (0..n(1)).map(|i| Store::open(dir.join(i.to_string()), o()).unwrap()).collect();
            std::thread::sleep(Duration::from_secs(1));
            let each = |x: f64| x / stores.len() as f64;
            serde_json::json!({"stores": n(1), "pieces": pieces, "live_mb_each": each(mb(LIVE.load(Relaxed) - live)), "resident_mb_each": each(rss_anon() - rss)})
        }
        "quiet" => {
            let mut r = Rng(1);
            let start = LIVE.load(Relaxed);
            let st = Store::open(&dir, Options { pieces: n(2) == 1, ..opts() }).unwrap();
            for b in 0..n(1) / 500 {
                st.write((0..500).map(|i| { let k = b * 500 + i; span(format!("t{}", k / 100), format!("s{k}"), 1_760_000_000_000 + k as i64, text(&mut r, 10)) })).unwrap();
            }
            st.commit().unwrap();
            let settle = || {
                let (mut last, mut since) = (LIVE.load(Relaxed), Instant::now());
                while since.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(50));
                    let now = LIVE.load(Relaxed);
                    if now.abs_diff(last) > 100 << 10 {
                        (last, since) = (now, Instant::now());
                    }
                }
            };
            // The commit after a pause: one more span for an old trace of 100 spans.
            let next = |i: usize| {
                let (t, read) = (Instant::now(), testing::work_now()[3]);
                st.write([span(format!("t{i}"), format!("late{i}"), 1_760_000_000_000, "late".into())]).unwrap();
                st.commit().unwrap();
                serde_json::json!({"ms": t.elapsed().as_secs_f64() * 1e3, "facts_read": testing::work_now()[3] - read})
            };
            settle();
            let first = next(1);
            settle();
            // (What the load freed goes back to the system first: the difference to the quiet store is the facts alone.)
            internals::give_back();
            let busy = [mb(LIVE.load(Relaxed) - start), rss_anon()];
            testing::REST_MINUTE_MS.store(50, Relaxed);
            // (The timer of the writer thread takes the new minute with the next write.)
            let _ = next(2);
            std::thread::sleep(Duration::from_millis(50 * 30));
            settle();
            let quiet = [mb(LIVE.load(Relaxed) - start), rss_anon()];
            testing::REST_MINUTE_MS.store(60_000, Relaxed);
            serde_json::json!({"spans": n(1), "pieces": n(2) == 1, "live_mb": busy[0], "live_mb_quiet": quiet[0], "resident_mb": busy[1], "resident_mb_quiet": quiet[1], "commit_on_old_trace": first, "commit_after_the_quiet_time": next(3), "commit_after_that": next(4)})
        }
        other => panic!("no mode {other}"),
    };
    out["mode"] = args[0].clone().into();
    println!("{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
