//! The maker of the five more fixtures of format 14 (docs/DESIGN-UPGRADE.md B12, gate N; the decision D556):
//! stores that the build of the tag `v0.1.0` wrote, in states that the upgrade in place must read right.
//!
//! - `v14-apart-drop`: the process stopped between the two commits of a drop (`testing::ABORT_IN_DROP`).
//! - `v14-apart-delete`: the process stopped between the two commits of a delete (`testing::ABORT_IN_DELETE`).
//! - `v14-nolog`: `Durability::None` with pieces, stopped with writes that no commit holds.
//! - `v14-pieces`: a store with pieces (long texts that share their start), closed clean.
//! - `v14-tail-filter`: closed clean, then a delete by filter that MATCHES and a record of spans are put at the end
//!   of the write log by hand, with the bytes that the build writes for them: a process that stopped inside the
//!   call of the delete, after its record and before its commit.
//!
//! Next to each store: `expected.jsonl` and `expected-traces.jsonl` (what the build of the tag answers after a
//! normal open of a copy; the form of `tests/fixtures.rs`), and `seed.json` (with `next`: how many live spans have
//! the attribute `magpie.test.next`, for which the test format 15 sets its column).
//!
//! THIS FILE USES ONLY WHAT THE TAG `v0.1.0` HAS: it is built there. The fixtures are made in a worktree at the
//! tag, with this folder and a file `tests/make_more.rs` of three lines (the command: docs/agents/commands.md,
//! "Upgrade in place"). Made-up data only.
#![allow(dead_code)] // three test files share it, and only `fixtures_more.rs` makes stores

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::{testing, DeleteTraces, Durability, ExportQuery, Options, Result, Score, ScoreExportQuery, Span, Store, TraceFilter, TraceQuery};
use serde_json::json;

use crate::folder::{copy_dir, files};

pub const CASES: [&str; 5] = ["apart-drop", "apart-delete", "nolog", "pieces", "tail-filter"];
pub const T0: i64 = 1_764_000_000_000;
pub const HOUR: i64 = 3_600_000;
/// The attribute for which the test format 15 sets its column (`span::NEXT_ATTRIBUTE` of a later build).
pub const NEXT: &str = "magpie.test.next";
const MAX_FIXTURE_BYTES: u64 = 300 << 10;

fn opts(case: &str) -> Options {
    Options {
        commit_interval: None,
        durability: if case == "nolog" { Durability::None } else { Durability::Os },
        pieces: case == "nolog" || case == "pieces",
        ..Options::default()
    }
}

/// Span `j` of trace `i`. Every second trace has the attribute `NEXT` on its root.
fn span(i: usize, j: usize) -> Span {
    let mut s = Span::new(&format!("m{i:02}"), &format!("s{j}"), if j == 0 { "agent_run" } else { "model_generation" }, T0 + (i as i64 % 4) * HOUR + (i * 10 + j) as i64);
    s.parent_span_id = (j > 0).then(|| "s0".into());
    s.name = format!("step {j}");
    s.input = format!("question {i}.{j}: {}", (0..40).map(|w| format!("word{w} ")).collect::<String>());
    s.output = format!("answer {i}.{j}");
    s.ended_at = Some(s.started_at + 9);
    s.user_id = Some(format!("user-{}", i % 3));
    s.session_id = Some(format!("session-{}", i % 2));
    s.service = Some(if i % 3 == 0 { "checkout".into() } else { "search".into() });
    (s.input_tokens, s.output_tokens) = (11, 5);
    s.cost = (j > 0).then_some(0.000_001_234 * (i + 1) as f64);
    s.attributes = Some(if i % 2 == 0 && j == 0 { json!({NEXT: true, "k": i}) } else { json!({"k": i}) });
    s
}

fn trace(i: usize) -> Vec<Span> {
    (0..2).map(|j| span(i, j)).collect()
}

/// A chat whose calls each repeat the whole history (a store with pieces makes pointers for it).
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let words = |tag: String| -> String { (0..size).map(|i| format!("{tag}w{i} ")).collect() };
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let input = format!("{history}{}", words(format!("{trace}q{i}")));
            let answer = words(format!("{trace}a{i}"));
            history = format!("{input}{answer}");
            let mut s = Span::new(trace, &format!("c{i:02}"), "model_generation", at + i as i64);
            (s.input, s.output, s.ended_at) = (input, answer, Some(at + i as i64 + 1));
            s.attributes = Some(if i == 0 { json!({NEXT: 1}) } else { json!({"call": i}) });
            s
        })
        .collect()
}

/// The writes that every case starts with: six traces in two commits, scores, a deleted trace.
fn base(st: &Store) -> Result<()> {
    for i in 0..6 {
        st.write(trace(i))?;
        st.write_scores(vec![Score::new(&format!("m{i:02}"), "quality", 0.25 * (i % 4) as f64, T0 + i as i64)])?;
        if i == 2 {
            st.commit()?;
        }
    }
    st.commit()?;
    st.delete_trace("m01")?;
    st.commit().map(drop)
}

/// One case, in the process that the maker starts for it. The first three end by a stop of the process.
fn write(case: &str, dir: &Path) -> Result<()> {
    let st = Store::open(dir, opts(case))?;
    base(&st)?;
    match case {
        "apart-drop" => {
            st.write(trace(8))?;
            testing::ABORT_IN_DROP.store(true, Relaxed);
            let _ = st.drop_before(T0 + 2 * HOUR);
            unreachable!("the drop did not stop the process");
        }
        "apart-delete" => {
            st.write(trace(9))?;
            testing::ABORT_IN_DELETE.store(true, Relaxed);
            let _ = st.delete_traces(&DeleteTraces::UserId("user-0".into()));
            unreachable!("the delete did not stop the process");
        }
        "nolog" => {
            st.write(chat("chat-a", T0 + 5 * HOUR, 4, 60))?;
            st.commit()?;
            // No commit holds these: a store with no write log loses them.
            st.write(trace(10))?;
            st.write(chat("chat-lost", T0 + 6 * HOUR, 3, 60))?;
            std::process::abort();
        }
        "pieces" => {
            st.write(chat("chat-a", T0 + 5 * HOUR, 6, 80))?;
            st.commit()?;
            st.write(chat("chat-b", T0 + 6 * HOUR, 4, 80))?;
            st.write_scores(vec![Score::new("chat-a", "quality", 0.9, T0 + 50)])?;
            st.close()
        }
        _ => st.close(),
    }
}

/// The child process of the maker: it runs only with `MAGPIE_MORE_CHILD=<case>|<folder>`.
pub fn child() -> Result<()> {
    let Ok(job) = std::env::var("MAGPIE_MORE_CHILD") else { return Ok(()) };
    let (case, dir) = job.split_once('|').expect("<case>|<folder>");
    write(case, Path::new(dir))
}

/// What a store answers, as the expected files hold it (the form of `tests/fixtures.rs`).
pub fn answers(st: &Store) -> Result<(String, String)> {
    let mut lines: Vec<String> = Vec::new();
    for chunk in st.export(&ExportQuery::default())?.chain(st.export_scores(&ScoreExportQuery::default())?) {
        lines.extend(chunk?.lines().map(String::from));
    }
    lines.sort();
    let mut traces = String::new();
    for preview in [200, 201] {
        for t in st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(preview), ..Default::default() })?.traces {
            traces.push_str(&json!({"previewChars": preview, "trace": t}).to_string());
            traces.push('\n');
        }
    }
    Ok((lines.iter().map(|l| format!("{l}\n")).collect(), traces))
}

/// The bytes of one record of the write log: the length of its body, the checksum of the body, its number, the body.
fn record(seq: u64, body: &str) -> Vec<u8> {
    let mut r = Vec::new();
    r.extend((body.len() as u32).to_le_bytes());
    r.extend(crc32fast::hash(body.as_bytes()).to_le_bytes());
    r.extend(seq.to_le_bytes());
    r.extend(body.as_bytes());
    r
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-more-fixtures-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Makes the five fixtures in `out` (a new folder), and their expected files.
pub fn make(out: &Path) -> Result<()> {
    assert!(!out.exists(), "{} is there: the maker writes only into a new folder", out.display());
    std::fs::create_dir_all(out)?;
    for case in CASES {
        let at = out.join(format!("v14-{case}"));
        let child = Command::new(std::env::current_exe()?).args(["more_child", "--exact", "--test-threads=1", "--nocapture"]).env("MAGPIE_MORE_CHILD", format!("{case}|{}", at.display())).output()?;
        let stops = ["apart-drop", "apart-delete", "nolog"].contains(&case);
        assert!(child.status.success() != stops, "{case}: the child ended in the wrong way: {}", String::from_utf8_lossy(&child.stderr));
        if case == "tail-filter" {
            // After a close the newest log file is empty, and its name is the number of the next record.
            let mut logs: Vec<PathBuf> = std::fs::read_dir(at.join("wal"))?.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
            logs.sort();
            let log = logs.pop().expect("a log file");
            assert_eq!(std::fs::metadata(&log)?.len(), 0, "the newest log file of a closed store is empty");
            let seq: u64 = log.file_stem().unwrap().to_str().unwrap().parse().unwrap();
            let delete = DeleteTraces::Filter(TraceFilter { service: Some("checkout".into()), ..Default::default() });
            let mut bytes = record(seq, &format!(r#"{{"Delete":{}}}"#, serde_json::to_string(&delete).unwrap()));
            bytes.extend(record(seq + 1, &format!(r#"{{"Spans":{{"replace":false,"spans":{}}}}}"#, serde_json::to_string(&trace(12)).unwrap())));
            std::fs::write(&log, bytes)?;
        }
        // The expected answers: of a copy (an open of the fixture itself would change it).
        let copy = temp(case);
        copy_dir(&at, &copy);
        let st = Store::open(&copy, opts(case))?;
        let (spans, traces) = answers(&st)?;
        st.close()?;
        std::fs::remove_dir_all(&copy)?;
        let next = spans.lines().filter(|l| l.contains(NEXT)).count();
        std::fs::write(at.join("expected.jsonl"), spans)?;
        std::fs::write(at.join("expected-traces.jsonl"), traces)?;
        let what = match case {
            "apart-drop" => "stopped between the two commits of a drop",
            "apart-delete" => "stopped between the two commits of a delete by user id",
            "nolog" => "Durability::None with pieces, stopped with writes that no commit holds",
            "pieces" => "a store with pieces, closed clean",
            _ => "closed clean, then a delete by filter that matches and a record of spans put at the end of the write log by hand: a process that stopped inside the call of the delete",
        };
        let seed = json!({"case": case, "format": "v14", "what": what, "next": next, "maker": "crates/core/tests/more_maker/mod.rs, built at the tag v0.1.0"});
        std::fs::write(at.join("seed.json"), format!("{seed:#}\n"))?;
        let n: u64 = files(&at).values().flatten().map(|b| b.len() as u64).sum();
        assert!(n <= MAX_FIXTURE_BYTES, "{case}: {n} bytes, more than {MAX_FIXTURE_BYTES}");
    }
    Ok(())
}
