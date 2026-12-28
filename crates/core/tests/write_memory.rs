//! The memory of the write path is bound (ANU-77): by `max_queued_bytes` and `writer_heap_bytes`, never by what the
//! spans carry or by the size of the write log.
//!
//! 1. The error text of a span is a text of the index, as its input is: it counts for the commit by size. A span with
//!    only an error counted 512 bytes there, so a store with no commit timer held any amount of error text in its index
//!    and in no commit.
//! 2. The open after a hard stop applies the write log in steps: it never holds every record of the log at once, and it
//!    commits by the rule of the writer thread while it applies them. Its memory does not grow with the log.
//! 3. A commit of one span makes no block of 4 MiB: the table of the terms of a segment starts small.
//!
//! An allocator counts the bytes of the whole process, so each measurement runs in a child process of its own: this
//! binary again, with one test named and `MAGPIE_WRITE_MEMORY` set. The child prints what it counted (the most bytes
//! that Rust had allocated at one time) and its `phys_footprint` (macOS; 0 elsewhere). The counted peak is the check;
//! the footprint is the evidence of the system, with the allocator's own loss in it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::*;

struct Counting;

/// The bytes that are allocated now, and the most at one time since `PEAK` was set.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// All bytes that were asked for, and the largest block, since they were set.
static ASKED: AtomicUsize = AtomicUsize::new(0);
static LARGEST: AtomicUsize = AtomicUsize::new(0);

fn up(n: usize) {
    PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
    ASKED.fetch_add(n, Relaxed);
    LARGEST.fetch_max(n, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            up(layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            // The old block and the new one can both be there while the bytes move.
            up(new_size);
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

const MB: usize = 1 << 20;
const HEAP: usize = 16 * MB;

/// The options of every store here: no timer (only the size makes a commit), a small queue and a small index heap, and
/// the smallest merge cap. That does NOT stop merges: the span index counts a segment as done only from 1,000
/// documents on, with a cap of twice that (`update_merge_policy`), the traces index caps by a share of its documents
/// (`Cap::Share(8)`, at least 50,000), and both merge 8 neighbours (`MERGE_FACTOR`). `open_child` stops them. Each
/// commit flushes the drive: few of them, so that the tests take seconds on a busy machine.
fn opts(durability: Durability, queue: usize) -> Options {
    Options { commit_interval: None, durability, max_queued_bytes: queue, writer_heap_bytes: HEAP, pieces: false, final_segment_bytes: 1, ..Default::default() }
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-write-memory-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// `bytes` of words of a vocabulary of 50,000.
fn text(bytes: usize, next: &mut u64) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes + 16);
    while s.len() < bytes {
        *next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let _ = write!(s, "word{} ", (*next >> 33) % 50_000);
    }
    s.truncate(bytes);
    s
}

/// The process's `phys_footprint` now and its most since the process started (macOS; 0 elsewhere).
fn footprint() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
        if rc == 0 {
            return (info.ri_phys_footprint, info.ri_lifetime_max_phys_footprint);
        }
    }
    (0, 0)
}

/// Runs the test `name` of this binary in a child process with `env`, and gives back the line it measured.
fn child(name: &str, env: &[(&str, String)]) -> serde_json::Value {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env("MAGPIE_WRITE_MEMORY", "1")
        .envs(env.iter().map(|(k, v)| (k, v)))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the child {name} failed:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let line = stdout.lines().find_map(|l| l.split_once("MEASURED ").map(|(_, m)| m)).unwrap_or_else(|| panic!("the child {name} measured nothing:\n{stdout}"));
    serde_json::from_str(line).unwrap()
}

/// The end of a child: what it counted, as one line for its parent.
fn report(mut v: serde_json::Value) {
    let (now, most) = footprint();
    v["peak_counted_mb"] = serde_json::json!(PEAK.load(Relaxed) as f64 / MB as f64);
    v["phys_footprint_mb"] = serde_json::json!(now as f64 / MB as f64);
    v["phys_footprint_lifetime_max_mb"] = serde_json::json!(most as f64 / MB as f64);
    println!("MEASURED {v}");
}

/// Spans of 32 KiB of text, in batches of 4, as their input or as their error, to a store with a limit of 2 MiB.
const SPAN_TEXT: usize = 32 << 10;
const WRITE_QUEUE: usize = 2 * MB;

/// The child half of the tests of hole 1: `MAGPIE_WRITTEN_MB` of text, as the input (`MAGPIE_TEXT=input`) or the error.
#[test]
fn write_child() -> Result<()> {
    if std::env::var("MAGPIE_WRITE_MEMORY").is_err() {
        return Ok(());
    }
    let (d, error) = (PathBuf::from(std::env::var("MAGPIE_DIR").unwrap()), std::env::var("MAGPIE_TEXT").unwrap() == "error");
    let written = std::env::var("MAGPIE_WRITTEN_MB").unwrap().parse::<usize>().unwrap() * MB;
    // No write log: what is measured is the queue and the index, not the records.
    let st = Store::open(&d, opts(Durability::None, WRITE_QUEUE))?;
    // The texts are made first: a caller that writes faster than the index takes the spans (most do).
    let mut next = 1;
    let texts: Vec<String> = (0..64).map(|_| text(SPAN_TEXT, &mut next)).collect();
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    for b in 0..written / SPAN_TEXT / 4 {
        let spans: Vec<Span> = (0..4)
            .map(|i| {
                let mut s = Span::new(format!("t{b}"), format!("s{i}"), "tool_call", 1_760_000_000_000 + b as i64);
                let t = texts[(4 * b + i) % texts.len()].clone();
                match error {
                    true => (s.status, s.error) = (Status::Error, Some(t)),
                    false => s.input = t,
                }
                s
            })
            .collect();
        st.write(spans)?;
    }
    // The writer thread has every batch when it answers (and it commits after a batch, before the next message).
    let _ = testing::read_back(&st);
    let [queued, waiting, ..] = testing::pending_bytes(&st);
    let committed = st.span_count();
    report(serde_json::json!({"text": if error { "error" } else { "input" }, "written_mb": written / MB, "queued_bytes": queued, "waiting_bytes": waiting, "committed_spans": committed}));
    st.close()
}

/// Runs `write_child` with `mb` MiB of `text` in a store of its own.
fn write(text: &str, mb: usize) -> serde_json::Value {
    let d = dir(&format!("write-{text}-{mb}"));
    let m = child("write_child", &[("MAGPIE_DIR", d.display().to_string()), ("MAGPIE_TEXT", text.into()), ("MAGPIE_WRITTEN_MB", mb.to_string())]);
    eprintln!("{m}");
    let _ = std::fs::remove_dir_all(&d);
    m
}

/// The child half of `a_delete_of_a_trace_counts_for_the_commit_by_size`: `MAGPIE_DELETES` calls of `delete_trace`, each
/// for a trace of its own, to a store with no commit timer and a limit of 2 MiB.
#[test]
fn delete_child() -> Result<()> {
    if std::env::var("MAGPIE_WRITE_MEMORY").is_err() {
        return Ok(());
    }
    let d = PathBuf::from(std::env::var("MAGPIE_DIR").unwrap());
    let n = std::env::var("MAGPIE_DELETES").unwrap().parse::<usize>().unwrap();
    let st = Store::open(&d, opts(Durability::None, WRITE_QUEUE))?;
    let (held, commits) = (LIVE.load(Relaxed), testing::commit_times()[0]);
    PEAK.store(held, Relaxed);
    for i in 0..n {
        st.delete_trace(&format!("{i:032x}"))?;
    }
    let _ = testing::read_back(&st); // the writer thread has every delete when it answers
    let [_, waiting, ..] = testing::pending_bytes(&st);
    report(serde_json::json!({"deletes": n, "commits": testing::commit_times()[0] - commits, "waiting_bytes": waiting, "held_bytes": LIVE.load(Relaxed).saturating_sub(held)}));
    st.close()
}

/// A delete of a trace holds memory until its commit, as a span does (its entry of the pending traces, its delete in
/// both indexes). The count of a commit had nothing for it: a store with no commit timer made no commit for any number
/// of them, and held about 3.5 KB for each (F178: 32,768 deletes, 113.9 MB). Now each counts `DELETE_BYTES`.
#[test]
fn a_delete_of_a_trace_counts_for_the_commit_by_size() {
    let d = dir("deletes");
    let m = child("delete_child", &[("MAGPIE_DIR", d.display().to_string()), ("MAGPIE_DELETES", "4096".into())]);
    eprintln!("{m}");
    let _ = std::fs::remove_dir_all(&d);
    assert!(m["commits"].as_u64().unwrap() >= 4, "4096 deletes count 16 MiB and the limit is 2 MiB: commits by size are due: {m}");
    assert!(m["waiting_bytes"].as_u64().unwrap() < WRITE_QUEUE as u64, "what waits for a commit is under the limit: {m}");
}

/// Hole 1 of ANU-77. 16 MiB of error text, in spans with nothing else, to a store with no commit timer and a limit of 2
/// MiB. The error is a text of the index as the input is (the field `error` is indexed and stored), and the store holds
/// it until the commit: it commits by size, as the input does. Before the fix (F178): no span was committed, and the
/// count said 256 KiB (512 bytes for each span) while 16 MiB of error text waited.
#[test]
fn an_error_text_counts_for_the_commit_by_size() {
    let m = write("error", 16);
    let spans = (16 * MB / SPAN_TEXT) as u64;
    // A commit came by size: most of the spans are in one, and what waits is under the limit and one batch.
    let (committed, waiting) = (m["committed_spans"].as_u64().unwrap(), m["waiting_bytes"].as_u64().unwrap());
    assert!(committed >= spans - (2 * WRITE_QUEUE / SPAN_TEXT) as u64, "{committed} of {spans} spans are committed: {m}");
    assert!(waiting < (WRITE_QUEUE + 4 * SPAN_TEXT + 4 * 4096) as u64, "{waiting} bytes wait for a commit: {m}");
}

/// Hole 1 of ANU-77, the memory: 64 MiB of text as the input of the spans, and as their error. The error takes the
/// memory of the input. Before the fix (F178) the error took 79.3 MiB and the input 55.5 (counted). Each child commits
/// 32 times: up to a minute on a busy machine, so not in the normal run (`docs/agents/commands.md`).
#[test]
#[ignore]
fn an_error_text_takes_the_memory_of_an_input() {
    let (input, error) = (write("input", 64), write("error", 64));
    for m in [&input, &error] {
        assert_eq!(m["committed_spans"].as_u64(), Some((64 * MB / SPAN_TEXT) as u64), "{m}");
    }
    let peak = |m: &serde_json::Value| m["peak_counted_mb"].as_f64().unwrap();
    assert!(peak(&error) < peak(&input) + 8.0, "the error took {} MiB, the input {} MiB", peak(&error), peak(&input));
}

/// The limit of the stores of hole 2.
const OPEN_QUEUE: usize = 4 * MB;

/// A record of the write log: its header (length, checksum, number) and its JSON.
fn log_record(seq: u64, json: &str) -> Vec<u8> {
    let mut rec = Vec::new();
    rec.extend_from_slice(&(json.len() as u32).to_le_bytes());
    rec.extend_from_slice(&crc32fast::hash(json.as_bytes()).to_le_bytes());
    rec.extend_from_slice(&seq.to_le_bytes());
    rec.extend_from_slice(json.as_bytes());
    rec
}

/// A store with one committed span and, after it, `mb` records of 16 spans of 64 KiB in its write log and in no commit:
/// what a hard stop leaves when the store took that much with no commit (a store opened with a larger
/// `max_queued_bytes`, or a batch larger than the limit). Made by hand: the store does not index it first.
fn store_with_log(d: &Path, mb: usize) -> Result<()> {
    let st = Store::open(d, opts(Durability::Os, OPEN_QUEUE))?;
    st.write(vec![Span::new("before", "s", "tool_call", 1)])?;
    st.commit()?;
    st.close()?;
    let log = std::fs::read_dir(testing::live(d).join("wal"))?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "log")).expect("the store left no log file");
    let mut next = 7;
    let mut bytes = Vec::new();
    for r in 0..mb {
        let spans: Vec<String> = (0..16)
            .map(|i| {
                let mut s = Span::new(format!("t{r}"), format!("s{i}"), "tool_call", 1_760_000_000_000 + r as i64);
                s.input = text(64 << 10, &mut next);
                serde_json::to_string(&s).unwrap()
            })
            .collect();
        bytes.extend(log_record(2 + r as u64, &format!(r#"{{"Spans":{{"replace":false,"spans":[{}]}}}}"#, spans.join(","))));
    }
    std::fs::write(log, bytes)?;
    Ok(())
}

/// The child half of `the_open_after_a_hard_stop_does_not_hold_the_whole_log`.
#[test]
fn open_child() -> Result<()> {
    if std::env::var("MAGPIE_WRITE_MEMORY").is_err() {
        return Ok(());
    }
    let d = PathBuf::from(std::env::var("MAGPIE_DIR").unwrap());
    let mb = std::env::var("MAGPIE_LOG_MB").unwrap().parse::<usize>().unwrap();
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    // No merge may start: a merge thread holds memory of its own, and a longer log starts more of them. Before F180
    // the open of 8 MiB started 2 merges of spans, of 32 MiB 8 or 9 and 1 of traces, and on 2 and 4 CPUs the two peaks
    // were 6.86 to 10.67 MiB apart (`results/anu77-open-merges/`). `opts` does not stop them; a volume with no room does
    // (`merge_room`), and the open still applies the log and commits (`tests/disk_space.rs`).
    let free = testing::FREE_BYTES.replace(Some(0));
    let opened = Store::open(&d, Options { min_free_bytes: Some(1), load_memory_bytes: Some(0), ..opts(Durability::Os, OPEN_QUEUE) });
    testing::FREE_BYTES.set(free);
    let st = opened?;
    // A fresh process: the counts are of this open only.
    let t = testing::commit_times();
    report(serde_json::json!({"spans": st.span_count(), "commits": t[0], "merges_started": [t[38], t[39]]}));
    assert_eq!([t[38], t[39]], [0, 0], "merges started (span index, traces index)");
    assert!(t[0] >= (mb * MB / OPEN_QUEUE) as u64, "{} commits: the replay commits by size, before its end", t[0]);
    st.close()
}

/// Hole 2 of ANU-77. A store whose write log holds 8 MiB of spans in no commit, and one with 32 MiB, each opened with a
/// limit of 4 MiB. The open applies the log and commits it, with the same answers as ever; the most memory that it takes
/// must not grow with the log: it was the whole log, read before the first record was applied, and the index of all of
/// it in one commit.
#[test]
fn the_open_after_a_hard_stop_does_not_hold_the_whole_log() -> Result<()> {
    let mut got = Vec::new();
    for mb in [8, 32] {
        let d = dir(&format!("open-{mb}"));
        store_with_log(&d, mb)?;
        let m = child("open_child", &[("MAGPIE_DIR", d.display().to_string()), ("MAGPIE_LOG_MB", mb.to_string())]);
        eprintln!("log of {mb} MiB: {m}");
        assert_eq!(m["spans"].as_u64(), Some(1 + 16 * mb as u64), "{mb} MiB: every span of the log is in the store");
        // Opened again: nothing is applied twice.
        let st = Store::open(&d, opts(Durability::Os, OPEN_QUEUE))?;
        assert_eq!((st.span_count(), st.trace_count()), (1 + 16 * mb as u64, 1 + mb as u64));
        st.close()?;
        std::fs::remove_dir_all(&d)?;
        got.push(m["peak_counted_mb"].as_f64().unwrap());
    }
    // 24 MiB more log: at most a few MiB more memory. What can still grow: the readers of more segments (more commits,
    // and no merge joins their segments), the cache of facts of more traces (bound by `trace_cache_spans`), and the records of the replay that wait
    // while a commit runs (at most two, `wal::Replay`). Holding the whole log would be 24 MiB more.
    assert!(got[1] - got[0] < 6.0, "the open of 8 MiB of log took {} MiB, of 32 MiB {} MiB", got[0], got[1]);
    Ok(())
}

/// The child half of `a_commit_of_one_span_makes_no_large_table`.
#[test]
fn small_commit_child() -> Result<()> {
    if std::env::var("MAGPIE_WRITE_MEMORY").is_err() {
        return Ok(());
    }
    let st = Store::open(PathBuf::from(std::env::var("MAGPIE_DIR").unwrap()), opts(Durability::None, WRITE_QUEUE))?;
    let commit = |i: i64| -> Result<()> {
        st.write(vec![Span { input: "a few words".into(), ..Span::new(format!("t{i}"), "s", "tool_call", 1_760_000_000_000 + i) }])?;
        st.commit().map(|_| ())
    };
    commit(0)?;
    commit(1)?;
    (ASKED.store(0, Relaxed), LARGEST.store(0, Relaxed));
    commit(2)?;
    report(serde_json::json!({"asked_mb": ASKED.load(Relaxed) as f64 / MB as f64, "largest_block": LARGEST.load(Relaxed)}));
    st.close()
}

/// A commit makes a segment in each of the two indexes. Tantivy gave each one a table for 512K terms (4 MiB) and filled
/// it, also for the few terms of one span: 8 MiB for a small commit.
#[test]
fn a_commit_of_one_span_makes_no_large_table() {
    let d = dir("small-commit");
    let m = child("small_commit_child", &[("MAGPIE_DIR", d.display().to_string())]);
    eprintln!("a commit of one span: {m}");
    let _ = std::fs::remove_dir_all(&d);
    assert!(m["largest_block"].as_u64().unwrap() < 4 * MB as u64, "a commit of one span asked for a block of {} bytes", m["largest_block"]);
}
