//! The upgrade in place, gate R (docs/DESIGN-UPGRADE.md B12; ANU-118): the rebuild of a store to the format of this
//! build (`magpiedb::upgrade::rebuild_same`), with `finalize` and `undo`.
//!
//! What these tests prove, each through the public calls: a rebuilt store answers as its source; the source is not
//! changed by one byte until `finalize`; a kill or an error at every step leaves a store that opens with every
//! accepted write; a source that stopped between its two commits is rebuilt as its open would repair it; the tail
//! of the write log is applied as an open applies it; a rebuild masks nothing and prices nothing; a generation
//! folder is never a store folder; the ways out (`finalize`, `undo`, a purge).
//!
//! The layouts: a run of the suite in the generation layout (`MAGPIE_TESTING_GEN_LAYOUT`) makes the source of each
//! test a generation store (then the rebuild is generation 2 to 3). The decoy of mode 1 is an old copy, and an
//! upgrade refuses a store with an old copy, so mode 1 runs here as mode 2 (a generation and no old store).

mod folder;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use folder::{changes, copy_dir, files};
use magpiedb::upgrade::{finalize, rebuild_same, rebuild_same_with, undo, UpgradeProgress};
use magpiedb::{
    testing, DeleteTraces, Durability, ExportQuery, Filter, GroupBy, MaskPolicy, MaskRule, Metric, Options, Result, Score, ScoreExportQuery, Span, Store, Text, TraceQuery,
};

const T0: i64 = 1_764_000_000_000;
const HOUR: i64 = 3_600_000;

/// A new empty folder for one test, with a name no other run has. Sets the layout of the thread (see the top).
fn fresh(tag: &str) -> PathBuf {
    if testing::GEN_LAYOUT.get() == 1 {
        testing::GEN_LAYOUT.set(2);
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-upgrade-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&d).unwrap();
    d
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Options::default() }
}

fn read_only() -> Options {
    Options { read_only: true, ..Options::default() }
}

/// Span `j` of trace `i`.
fn span(i: usize, j: usize) -> Span {
    let mut s = Span::new(&format!("t{i:04}"), &format!("s{j}"), if j == 0 { "agent_run" } else { "llm_call" }, T0 + (i as i64 % 5) * HOUR + (i * 10 + j) as i64);
    s.parent_span_id = (j > 0).then(|| "s0".into());
    s.input = format!("question w{i} of span {j}: where is the invoice of order {i}");
    s.output = format!("answer {i}.{j}: the invoice is in the mail");
    (s.input_tokens, s.output_tokens) = (7, 3);
    s.ended_at = Some(s.started_at + 5);
    s.session_id = Some(format!("sess{}", i % 3));
    s.user_id = Some(format!("user{}", i % 4));
    s.model = (j > 0).then(|| "model-a".into());
    s.cost = (j > 0).then_some(0.000_000_123 * (i + 1) as f64);
    s.attributes = Some(serde_json::json!({"k": i, "deep": {"a": [1, 2, {"b": j}]}}));
    s
}

fn trace(i: usize) -> Vec<Span> {
    (0..3).map(|j| span(i, j)).collect()
}

/// A store of a few commits, closed: traces `from..to`, a score on each, a score on a session, one deleted trace
/// and two copies of one span.
fn small(dir: &Path, from: usize, to: usize) -> Result<()> {
    let st = Store::open(dir, opts())?;
    for i in from..to {
        st.write(trace(i))?;
        st.write_scores(vec![Score::new(&format!("t{i:04}"), "quality", 0.25 * (i % 4) as f64, T0 + i as i64)])?;
        if i % 3 == 2 {
            st.commit()?;
        }
    }
    let mut on_session = Score::new("", "csat", 4.0, T0);
    (on_session.trace_id, on_session.session_id) = (String::new(), Some("sess1".into()));
    st.write_scores(vec![on_session])?;
    st.write(vec![span(from, 1)])?; // a second copy of one span
    st.commit()?;
    st.delete_trace(&format!("t{:04}", from + 1))?;
    st.close()
}

/// Every answer of a store, as text: the spans and the scores (the lines of the exports, sorted), the traces with
/// their previews (200 and 201 characters), the sums, the counts.
fn answers(st: &Store) -> Result<String> {
    let mut lines: Vec<String> = Vec::new();
    for chunk in st.export(&ExportQuery::default())?.chain(st.export_scores(&ScoreExportQuery::default())?) {
        lines.extend(chunk?.lines().map(String::from));
    }
    lines.sort();
    let mut out = lines.join("\n");
    for preview in [200, 201] {
        let mut traces = st.find_traces(&TraceQuery { limit: 100_000, preview_chars: Some(preview), ..Default::default() })?.traces;
        traces.sort_by(|a, b| a.trace_id.cmp(&b.trace_id));
        for t in traces {
            out.push_str(&format!("\n{preview} {}", serde_json::to_string(&t).unwrap()));
        }
    }
    out.push_str(&format!("\n{:?}", st.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens, Metric::CostNanos, Metric::DurationMs])?));
    out.push_str(&format!("\nspans {} traces {}", st.span_count(), st.trace_count()));
    Ok(out)
}

fn answers_of(dir: &Path) -> Result<String> {
    let st = Store::open(dir, read_only())?;
    answers(&st)
}

/// The generation folders of a store folder, by number.
fn gens(dir: &Path) -> Vec<String> {
    let mut g: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("gen-")).collect();
    g.sort();
    g
}

fn record(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("store.json")).unwrap()
}

/// The files of the old copy of a store after one upgrade: everything of the store folder but the record, the
/// writer lock and the new generation folder.
fn old_files(dir: &Path, new_gen: &str) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    files(dir).into_iter().filter(|(p, _)| !p.starts_with(new_gen) && p != Path::new("store.json") && p != Path::new(".magpie-writer.lock")).collect()
}

/// Every answer of the two release fixtures is the same after a rebuild, and after a second one (a generation to
/// the next). `v15-damaged` stopped between its two commits and has a cut record at the end of its log.
#[test]
fn a_rebuild_gives_the_same_store() -> Result<()> {
    for case in ["clean", "damaged"] {
        let root = fresh(case);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(format!("v15-{case}"));
        let (control, dir) = (root.join("control"), root.join("store"));
        for to in [&control, &dir] {
            copy_dir(&fixture, to);
            for f in ["expected.jsonl", "expected-traces.jsonl", "seed.json"] {
                std::fs::remove_file(to.join(f)).unwrap();
            }
        }
        // The control: the fixture opened as every build opens it. (A build of a later format than the fixture
        // upgrades it at the open.)
        let upgrade = magpiedb::Upgrade::Auto;
        let st = Store::open(&control, Options { pieces: false, upgrade, ..opts() })?;
        let want = answers(&st)?;
        st.close()?;
        assert!(want.contains("spans ") && !want.contains("spans 0 "), "{case}: the fixture is empty");
        let report = rebuild_same(&dir, &Options { pieces: false, ..opts() })?;
        assert_eq!((report.kind.as_str(), report.generation, report.from, report.to), ("rebuild", 2, 15, magpiedb::internals::SCHEMA_VERSION), "{report:?}");
        assert_eq!(report.apart.is_some(), case == "damaged", "{report:?}");
        assert!(record(&dir).contains(r#""generation":2"#));
        assert_eq!(answers_of(&dir)?, want, "{case}: after the rebuild");
        // A writer open, a write, a close: the store is a store.
        let st = Store::open(&dir, opts())?;
        assert_eq!(answers(&st)?, want, "{case}: the writer after the rebuild");
        st.close()?;
        // Generation 2 to 3.
        finalize(&dir)?;
        let report = rebuild_same(&dir, &opts())?;
        assert_eq!((report.generation, report.apart.clone(), report.tail_records), (3, None, 0), "{report:?}");
        assert_eq!(gens(&dir), ["gen-0000000002", "gen-0000000003"]);
        assert_eq!(answers_of(&dir)?, want, "{case}: after the second rebuild");
        finalize(&dir)?;
        assert_eq!(gens(&dir), ["gen-0000000003"]);
        assert_eq!(answers_of(&dir)?, want, "{case}: after the finalize");
        std::fs::remove_dir_all(&root).unwrap();
    }
    Ok(())
}

/// Every old file is the same, byte for byte, after publish, and after 100 writes, a delete, a drop and a merge in
/// the new generation. `finalize` removes the old files and nothing else; `undo` then refuses.
#[test]
fn the_source_is_untouched_until_finalize() -> Result<()> {
    let dir = fresh("untouched");
    small(&dir, 0, 12)?;
    let source = Store::open(&dir, read_only()).map(|st| answers(&st))??;
    let before = files(&dir);
    let report = rebuild_same(&dir, &opts())?;
    let new_gen = gens(&dir).pop().unwrap();
    assert_eq!(report.generation, new_gen.trim_start_matches("gen-").parse::<u64>().unwrap());
    let old: BTreeMap<_, _> = before.iter().filter(|(p, _)| *p != Path::new("store.json") && *p != Path::new(".magpie-writer.lock")).map(|(p, v)| (p.clone(), v.clone())).collect();
    assert_eq!(changes(&old, &old_files(&dir, &new_gen)), Vec::<String>::new(), "after publish");
    assert!(report.old_copy_bytes > 0 && report.spans == 3 * 12 + 1 - 3, "{report:?}");
    // The new generation lives: writes, a delete, a drop, merges.
    let st = Store::open(&dir, opts())?;
    assert_eq!(st.old_copy()?.map(|c| c.0), Some(report.old_copy_bytes));
    for i in 100..200 {
        st.write(trace(i))?;
        if i % 10 == 0 {
            st.commit()?;
        }
    }
    st.delete_traces(&DeleteTraces::TraceIds(vec!["t0003".into()]))?;
    st.drop_before(T0 + HOUR)?;
    st.close()?;
    assert_eq!(changes(&old, &old_files(&dir, &new_gen)), Vec::<String>::new(), "after writes, a delete, a drop and merges in the new generation");
    let now = answers_of(&dir)?;
    assert_ne!(now, source);
    // Finalize: only the old files go.
    let live_before = files(&dir.join(&new_gen));
    let report = finalize(&dir)?;
    assert!(report.old_copy_bytes > 0, "{report:?}");
    assert_eq!(changes(&live_before, &files(&dir.join(&new_gen))), Vec::<String>::new());
    let left: Vec<PathBuf> = files(&dir).into_keys().filter(|p| !p.starts_with(&new_gen)).collect();
    assert_eq!(left, [PathBuf::from(".magpie-writer.lock"), PathBuf::from("store.json")], "what a finalize leaves in the store folder");
    assert_eq!(answers_of(&dir)?, now);
    assert!(undo(&dir, true).unwrap_err().to_string().contains("old copy of the store is gone"));
    assert_eq!(finalize(&dir)?.old_copy_bytes, 0, "a second finalize has nothing to do");
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// `undo` puts the record of the old generation back and removes the new one: the store is the source, byte for
/// byte. With a write after the publish it refuses, unless the caller says that the writes may be lost.
#[test]
fn undo_puts_the_source_back() -> Result<()> {
    let dir = fresh("undo");
    small(&dir, 0, 9)?;
    let before = files(&dir);
    let want = answers_of(&dir)?;
    let had = gens(&dir);
    rebuild_same(&dir, &opts())?;
    assert_eq!(gens(&dir).len(), had.len() + 1);
    // A reader open and a writer open with no write change nothing that an undo counts.
    assert_eq!(answers_of(&dir)?, want);
    Store::open(&dir, opts())?.close()?;
    let report = undo(&dir, false)?;
    assert_eq!((report.kind.as_str(), report.writes_lost), ("undo", 0), "{report:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "after the undo the folder is the source");
    assert_eq!(answers_of(&dir)?, want);
    assert!(undo(&dir, true).unwrap_err().to_string().contains("no upgrade to undo") || had.len() == 1, "a second undo");
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

#[test]
fn undo_refuses_after_a_write_without_the_flag() -> Result<()> {
    let dir = fresh("undo-write");
    small(&dir, 0, 9)?;
    let before = files(&dir);
    let want = answers_of(&dir)?;
    rebuild_same(&dir, &opts())?;
    let st = Store::open(&dir, opts())?;
    st.write(trace(50))?;
    st.write_scores(vec![Score::new("t0050", "quality", 1.0, T0)])?;
    st.close()?;
    let now = files(&dir);
    let e = undo(&dir, false).unwrap_err().to_string();
    assert!(e.contains("2 writes were accepted after the upgrade") && e.contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&now, &files(&dir)), Vec::<String>::new(), "a refused undo changes nothing");
    // A write that is only in the log (a kill before its commit) counts too: a copy of the folder made while the
    // writer is open is the folder after a kill.
    let st = Store::open(&dir, opts())?;
    st.write(trace(51))?;
    let killed = dir.with_extension("killed");
    copy_dir(&dir, &killed);
    st.close()?;
    std::fs::remove_file(killed.join(".magpie-writer.lock")).unwrap();
    let e = undo(&killed, false).unwrap_err().to_string();
    assert!(e.contains("3 writes were accepted after the upgrade"), "{e}");
    std::fs::remove_dir_all(&killed).unwrap();
    // With the flag: the writes are lost, and the store is the source.
    let report = undo(&dir, true)?;
    assert_eq!(report.writes_lost, 3, "{report:?}");
    // The source, and the mark of an undo that lost writes (for a log sink: gate C).
    assert_eq!(changes(&before, &files(&dir)), [".magpie-undo.json is new"]);
    assert_eq!(answers_of(&dir)?, want);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

// ---------------------------------------------------------------- stores after a crash

/// The newest log file of a store that holds bytes.
fn last_log(dir: &Path) -> PathBuf {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(testing::live(dir).join("wal")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    logs.into_iter().rev().find(|p| std::fs::metadata(p).unwrap().len() > 0).expect("a log file with records")
}

/// A store folder as a kill leaves it, with a tail in its write log: a delete by filter and a delete by ids that
/// matched nothing, spans, scores (one replaces a committed score), a delete of one trace, and a last record that
/// is cut.
fn crashed(tag: &str) -> Result<PathBuf> {
    crashed_with(tag, serde_json::from_str(r#"{"filter": {"anySpan": [{"userId": "nobody"}]}}"#).unwrap())
}

/// `crashed`, with this delete (it must match nothing) as the first record of the tail.
fn crashed_with(tag: &str, none: DeleteTraces) -> Result<PathBuf> {
    let dir = fresh(tag);
    let (live, copy) = (dir.join("live"), dir.join("store"));
    small(&live, 0, 9)?;
    let st = Store::open(&live, opts())?;
    // Nothing is pending: a delete that matches nothing leaves its record in the log, and commits nothing. (A
    // second delete would commit first, and that commit would hold the record of the first.)
    assert_eq!(st.delete_traces(&none)?.traces_deleted, 0);
    st.write(trace(20))?;
    st.write(trace(21))?;
    st.write_scores(vec![Score::new("t0002", "quality", 0.99, T0 + 7), Score::new("t0020", "quality", 0.5, T0)])?;
    st.delete_trace("t0004")?;
    st.write(trace(22))?;
    // The folder now is the folder after a kill: nothing of the above is in a commit.
    copy_dir(&live, &copy);
    st.close()?;
    std::fs::remove_dir_all(&live).unwrap();
    // The last record (the spans of trace 22) is cut.
    let log = last_log(&copy);
    let len = std::fs::metadata(&log)?.len();
    std::fs::OpenOptions::new().write(true).open(&log)?.set_len(len - 3)?;
    Ok(copy)
}

/// The oracle of every test of a store after a crash: the rebuild of a copy of the folder answers as a normal open
/// of another copy. Returns the report and the answers; the rebuilt copy is at `<crash>.rebuilt`.
fn same_as_open(crash: &Path, when: &str) -> Result<(magpiedb::upgrade::UpgradeReport, String)> {
    let (a, b) = (crash.with_extension("open"), crash.with_extension("rebuilt"));
    copy_dir(crash, &a);
    copy_dir(crash, &b);
    let st = Store::open(&a, opts())?;
    let want = answers(&st)?;
    st.close()?;
    let report = rebuild_same(&b, &opts())?;
    assert_eq!(answers_of(&b)?, want, "{when}: the rebuilt store against the open of the source");
    let st = Store::open(&b, opts())?;
    assert_eq!(answers(&st)?, want, "{when}: a writer of the rebuilt store");
    st.close()?;
    std::fs::remove_dir_all(&a).unwrap();
    Ok((report, want))
}

/// The tail of the write log is applied as an open of the source applies it: spans, scores, a delete of a trace,
/// deletes that matched nothing (by filter, by ids), and a cut last record.
#[test]
fn the_tail_is_applied_as_an_open_applies_it() -> Result<()> {
    for (case, filters) in [("filter", 1), ("ids", 0)] {
        let crash = match case {
            "filter" => crashed("tail")?,
            _ => crashed_with("tail-ids", DeleteTraces::TraceIds(vec!["no-such-trace".into()]))?,
        };
        let (report, want) = same_as_open(&crash, case)?;
        // The delete and its outcome (ANU-149), two records of spans, the scores, the delete of a trace. Not the cut
        // record.
        assert!(report.tail_records == 6 && report.deletes_by_filter == filters && report.tail_bytes > 0 && report.apart.is_none(), "{case}: {report:?}");
        // The writes of the tail are in the answers, and the cut record is not.
        assert!(want.contains("t0020") && want.contains("t0021") && !want.contains("t0022") && !want.contains("t0004"), "{case}: the tail of the test is not what it says");
        assert!(want.contains("0.99"));
        std::fs::remove_dir_all(crash.parent().unwrap()).unwrap();
    }
    Ok(())
}

/// The child half of the tests that stop a process. Does nothing unless a test started it.
#[test]
fn upgrade_child() -> Result<()> {
    let Ok(job) = std::env::var("MAGPIE_UPGRADE_CHILD") else { return Ok(()) };
    if testing::GEN_LAYOUT.get() == 1 {
        testing::GEN_LAYOUT.set(2);
    }
    let [job, dir, arg]: [&str; 3] = job.split('|').collect::<Vec<_>>().try_into().unwrap();
    let dir = Path::new(dir);
    match job {
        // A store that stops between the two commits of a commit.
        // A store with a log sink that stops while `keep` waits for a record that a commit holds: its log file
        // stays for the sink (ANU-122). `arg`: the folder of the copy.
        "sink-held" => {
            small(dir, 0, 6)?;
            let sink = CopySink::on(Path::new(arg));
            let st = Store::open(dir, Options { log_sink: Some(sink.clone()), ..opts() })?;
            st.write(trace(40))?;
            st.commit()?;
            sink.hold.store(true, Relaxed);
            std::thread::scope(|s| {
                s.spawn(|| st.write(trace(41)));
                while !sink.waits.load(Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                st.commit().unwrap(); // the commit holds the record; `keep` still waits for it
                st.write(trace(42)).ok(); // never returns: behind the held call
            });
        }
        "apart-plain" | "apart-drop" | "apart-delete" | "apart-plain-none" => {
            small(dir, 0, 12)?;
            let st = Store::open(dir, Options { durability: if job == "apart-plain-none" { Durability::None } else { Durability::Os }, ..opts() })?;
            match job {
                "apart-plain-none" => {
                    // No write log: the commit that stops is taken back, and nothing applies it again. Its scores
                    // (one replaces a committed score, one is new) must go, and the replaced score must come back.
                    st.write(trace(32))?;
                    st.write_scores(vec![Score::new("t0002", "quality", 0.77, T0 + 9), Score::new("t0003", "other", 0.5, T0)])?;
                    testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
                    let _ = st.commit();
                }
                "apart-plain" => {
                    // Pending writes, then a drop: the drop commits the writes first, and that commit stops. The
                    // tail holds the spans, the scores (one replaces a committed score, one is new) and the drop.
                    st.write(trace(32))?;
                    st.write_scores(vec![Score::new("t0002", "quality", 0.77, T0 + 9), Score::new("t0032", "quality", 0.5, T0)])?;
                    testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
                    let _ = st.drop_before(T0 + HOUR);
                }
                "apart-drop" => {
                    testing::ABORT_IN_DROP.store(true, Relaxed);
                    let _ = st.drop_before(T0 + 2 * HOUR);
                }
                _ => {
                    st.write(trace(31))?;
                    testing::ABORT_IN_DELETE.store(true, Relaxed);
                    let _ = st.delete_traces(&DeleteTraces::UserId("user1".into()));
                }
            }
            unreachable!("{job}: the store did not stop the process");
        }
        "rebuild" => {
            testing::UPGRADE_ABORT_AT.store(arg.parse().unwrap(), Relaxed);
            rebuild_same(dir, &opts())?;
        }
        "rebuild-auto" => {
            testing::UPGRADE_ABORT_AT.store(arg.parse().unwrap(), Relaxed);
            rebuild_auto(dir, &UpgradeProgress::new())?;
        }
        // Two records that no commit holds, the first one a delete that matches nothing.
        "tail-no-sink" => {
            let st = Store::open(dir, opts())?;
            let none: DeleteTraces = serde_json::from_str(r#"{"filter": {"anySpan": [{"userId": "nobody-at-all"}]}}"#).unwrap();
            st.delete_traces(&none)?;
            st.write(trace(50))?;
            std::process::abort();
        }
        "finalize" => {
            testing::UPGRADE_ABORT_AT.store(arg.parse().unwrap(), Relaxed);
            finalize(dir)?;
        }
        "undo" => {
            testing::UPGRADE_ABORT_AT.store(arg.parse().unwrap(), Relaxed);
            undo(dir, false)?;
        }
        // A read-only store that is held open over an upgrade and its finalize. It answers when the parent makes
        // the file `ask-<n>`, into the file `answer-<n>`.
        "reader" => {
            let st = Store::open(dir, read_only())?;
            let at = Path::new(arg);
            std::fs::write(at.join("ready"), b"")?;
            for n in 1..=2 {
                while !at.join(format!("ask-{n}")).exists() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                // The read first: nothing but the read itself may find the new generation.
                let got = answers(&st).unwrap_or_else(|e| format!("ERROR {e}"));
                let refresh = st.refresh().map_or_else(|e| e.to_string(), |()| "ok".to_string());
                std::fs::write(at.join(format!("answer-{n}.tmp")), format!("{refresh}\n{got}"))?;
                std::fs::rename(at.join(format!("answer-{n}.tmp")), at.join(format!("answer-{n}")))?;
            }
            return Ok(());
        }
        other => panic!("no such job: {other}"),
    }
    unreachable!("{job} did not stop the process at step {arg}");
}

fn child(job: &str, dir: &Path, arg: &str) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["upgrade_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_UPGRADE_CHILD", format!("{job}|{}|{arg}", dir.display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

/// Runs a child that must stop its process (an abort).
fn stopped(job: &str, dir: &Path, arg: &str) {
    let out = child(job, dir, arg).wait_with_output().unwrap();
    assert!(!out.status.success(), "{job} {arg}: the child did not stop");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "{job} {arg}: the child failed in another way:\n{err}");
}

/// A source that stopped between the two commits of a commit: a plain commit (taken back; the tail then applies
/// it again, with a drop after it), a drop and a delete (finished). The rebuild of the folder against a normal
/// open of a copy of it.
#[test]
fn rebuild_of_a_store_apart_equals_its_open() -> Result<()> {
    for case in ["plain", "drop", "delete", "plain-none"] {
        let root = fresh(&format!("apart-{case}"));
        let crash = root.join("store");
        stopped(&format!("apart-{case}"), &crash, "-");
        let (report, want) = same_as_open(&crash, case)?;
        assert_eq!(report.apart.as_deref(), Some(case.trim_end_matches("-none")), "{report:?}");
        match case {
            // No log: the commit is taken back, and stays so.
            "plain-none" => assert!(report.tail_records == 0 && !want.contains("0.77") && !want.contains("t0032") && !want.contains(r#""name":"other""#) && want.contains("t0002"), "{report:?}"),
            // The tail: the spans, the scores, the drop. The replaced score has its new value after the replay.
            "plain" => assert!(report.tail_records == 3 && want.contains("0.77") && want.contains("t0032") && !want.contains("t0005"), "{report:?}"),
            // The reader finishes the drop and the delete, and the new generation is at the commit of the traces
            // index: the record of the drop or the delete is not in the tail (it is not applied a second time).
            "drop" => assert!(report.tail_records == 0 && !want.contains("t0000") && want.contains("t0002"), "the drop is finished: {report:?}"),
            _ => assert!(report.tail_records == 0 && !want.contains("user1") && want.contains("user2") && want.contains("t0031") == (31 % 4 != 1), "the delete is finished: {report:?}"),
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
    Ok(())
}

/// The steps of a whole rebuild, by name.
const STEPS: [&str; 14] = [
    "inspect",
    "prepare",
    "build",
    "verify",
    "copy-tail",
    "recover",
    "publish-flush-files",
    "publish-flush-traces-folder",
    "publish-flush-log-folder",
    "publish-flush-generation-folder",
    "publish-flush-store-folder",
    "publish-write-temporary-record",
    "publish-rename-record",
    "publish-flush-store-folder-again",
];
/// The number of the step that makes the new generation the store.
const RENAME: usize = 13;

/// A kill (the process ends, nothing is cleaned up) after each step of a rebuild, on a store with a tail. After
/// each: the store opens with every accepted write; before the rename it is the source (and the open removes what
/// the upgrade left), from the rename on it is the new generation; the next rebuild finishes with the same answers.
#[test]
fn a_kill_at_every_step_leaves_a_store_that_opens() -> Result<()> {
    let crash = crashed("kill")?;
    let (report, want) = same_as_open(&crash, "no kill")?;
    assert_eq!(report.steps, STEPS);
    let (had, old_record) = (gens(&crash), record(&crash));
    for (k, name) in (1..=STEPS.len()).zip(STEPS) {
        let dir = crash.with_extension(format!("at-{k}"));
        copy_dir(&crash, &dir);
        stopped("rebuild", &dir, &k.to_string());
        if k < RENAME {
            assert_eq!(record(&dir), old_record, "step {k} ({name}): the record before the rename");
        } else {
            assert_ne!(record(&dir), old_record, "step {k} ({name}): the record after the rename");
        }
        assert!(answers_of(&dir).is_ok(), "step {k} ({name}): a read-only open");
        let st = Store::open(&dir, opts())?;
        assert_eq!(answers(&st)?, want, "step {k} ({name}): the store after the kill");
        st.close()?;
        assert_eq!(gens(&dir).len(), had.len() + usize::from(k >= RENAME), "step {k} ({name}): a writer open removes what the upgrade left, and never the live generation");
        assert!(!dir.join(".store.json.tmp").exists() || k == RENAME - 1, "step {k} ({name}): a temporary record");
        // The next rebuild finishes.
        finalize(&dir)?;
        rebuild_same(&dir, &opts())?;
        assert_eq!(answers_of(&dir)?, want, "step {k} ({name}): the rebuild after the kill");
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::remove_dir_all(crash.parent().unwrap()).unwrap();
    Ok(())
}

/// The order of publish (B4): every file that the upgrade wrote, the folders from the inside out, the store folder,
/// the temporary record, the rename, the store folder again. And an error at each step: before the rename the store
/// is the source and nothing of the upgrade is left; an error of the rename or after it removes nothing.
#[test]
fn publish_flushes_in_order() -> Result<()> {
    let root = fresh("publish");
    let source = root.join("store");
    small(&source, 0, 9)?;
    let want = answers_of(&source)?;
    let (before, had, old_record) = (files(&source), gens(&source), record(&source));
    for k in 0..=STEPS.len() as u64 {
        let dir = root.join(format!("at-{k}"));
        copy_dir(&source, &dir);
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        testing::UPGRADE_FLUSHED.with_borrow_mut(|s| *s = Some(vec![]));
        testing::UPGRADE_FAIL_AT.set(k);
        let res = rebuild_same(&dir, &opts());
        testing::UPGRADE_FAIL_AT.set(0);
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        let flushed = testing::UPGRADE_FLUSHED.with_borrow_mut(|s| s.take().unwrap());
        if k == 0 {
            assert_eq!(steps, STEPS, "the steps of a rebuild, in order");
            let report = res?;
            // What the upgrade flushed itself, in order: the folder of the new generation at its making (the store
            // folder), each copied log file, its own file, the folders from the inside out, the store folder, the
            // temporary record, and after the rename the store folder again.
            let (store, generation) = (dir.file_name().unwrap().to_string_lossy().into_owned(), format!("gen-{:010}", report.generation));
            let logs = flushed.iter().filter(|f| f.ends_with(".log")).count();
            assert!(logs >= 1, "{flushed:?}");
            let mut want = vec![store.clone()];
            want.extend(flushed.iter().filter(|f| f.ends_with(".log")).cloned());
            want.extend(["upgrade.json", "traces", "wal", generation.as_str(), store.as_str(), ".store.json.tmp", store.as_str()].map(String::from));
            assert_eq!(flushed, want, "what publish flushes, in order");
            continue;
        }
        let e = res.unwrap_err().to_string();
        assert!(e.contains("UPGRADE_FAIL_AT") && steps == STEPS[..k as usize], "step {k}: {e}; {steps:?}");
        if (k as usize) < RENAME {
            assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "step {k}: an error before the rename leaves the source and nothing else");
        } else {
            // Nothing is removed: both generations are whole.
            assert_eq!(gens(&dir).len(), had.len() + 1, "step {k}");
            assert_eq!(record(&dir) == old_record, k as usize == RENAME, "step {k}: the record");
        }
        let st = Store::open(&dir, opts())?;
        assert_eq!(answers(&st)?, want, "step {k}");
        st.close()?;
        assert_eq!(gens(&dir).len(), had.len() + usize::from(k as usize > RENAME), "step {k}: after a writer open");
    }
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A kill after each step of a finalize and of an undo: the store opens with the same answers, and the same call
/// again finishes.
#[test]
fn a_kill_in_finalize_and_in_undo() -> Result<()> {
    let root = fresh("kill-out");
    let source = root.join("store");
    small(&source, 0, 9)?;
    let want = answers_of(&source)?;
    let had = gens(&source);
    rebuild_same(&source, &opts())?;
    let new_gen = gens(&source).pop().unwrap();
    for (job, steps) in [("finalize", 3), ("undo", 5)] {
        for k in 1..=steps {
            let dir = root.join(format!("{job}-{k}"));
            copy_dir(&source, &dir);
            stopped(job, &dir, &k.to_string());
            if job == "finalize" {
                // From the first step on the old copy is not a store any more (its `meta.json` went first, flushed):
                // an undo after a finalize that stopped anywhere refuses, and changes nothing.
                let before = files(&dir);
                let e = undo(&dir, true).expect_err("an undo after a finalize that stopped").to_string();
                assert!(e.contains("the old copy of the store is gone"), "finalize, step {k}: {e}");
                assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "finalize, step {k}: the refused undo");
            }
            assert_eq!(answers_of(&dir)?, want, "{job}, step {k}: a read-only open");
            let st = Store::open(&dir, opts())?;
            assert_eq!(answers(&st)?, want, "{job}, step {k}");
            st.close()?;
            if job == "finalize" {
                finalize(&dir)?;
                let left: Vec<PathBuf> = files(&dir).into_keys().filter(|p| !p.starts_with(&new_gen)).collect();
                assert_eq!(left, [PathBuf::from(".magpie-writer.lock"), PathBuf::from("store.json")], "finalize, step {k}: the finalize after the kill");
                assert!(undo(&dir, true).is_err());
            } else if k == 1 {
                // The record was not moved: the store is the new generation, and the undo runs again.
                assert_eq!(gens(&dir).len(), had.len() + 1);
                undo(&dir, false)?;
                assert_eq!(gens(&dir), had);
            } else {
                // The record names the old generation: the writer open above removed the new one.
                assert_eq!(gens(&dir), had, "undo, step {k}");
            }
            assert_eq!(answers_of(&dir)?, want, "{job}, step {k}: at the end");
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A generation folder is never a store folder (U10): an open of it, for writing or read-only, is refused during
/// the build, after a stop before the publish, and after the publish, and it changes no byte. No record and no
/// writer lock is ever in it.
#[test]
fn a_generation_folder_is_not_a_store() -> Result<()> {
    let dir = fresh("not-a-store");
    small(&dir, 0, 9)?;
    let new_gen = dir.join(format!("gen-{:010}", gens(&dir).len() + 2));
    let folder = new_gen.clone();
    let refused = move |when: &str| {
        let new_gen = &folder;
        let before = files(new_gen);
        assert!(!before.is_empty(), "{when}: the generation folder is empty");
        for o in [opts(), read_only()] {
            let read_only = o.read_only;
            assert!(Store::open(new_gen, o).is_err(), "{when}: an open of the generation folder (read-only: {read_only})");
        }
        // The upgrade calls too: they take no writer lock in a generation folder.
        assert!(rebuild_same(new_gen, &opts()).is_err() && finalize(new_gen).is_err() && undo(new_gen, true).is_err(), "{when}: an upgrade call on the generation folder");
        assert_eq!(changes(&before, &files(new_gen)), Vec::<String>::new(), "{when}: a refused open changed the generation folder");
        for name in ["store.json", ".magpie-writer.lock"] {
            assert!(!new_gen.join(name).exists(), "{when}: {name} in a generation folder");
        }
    };
    // During the build: from the hook of the steps that come after it.
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let (seen, check) = (calls.clone(), refused.clone());
    testing::UPGRADE_HOOK.with_borrow_mut(|h| {
        *h = Some(std::rc::Rc::new(move |step: &str| {
            if ["verify", "recover", "publish-flush-files", "publish-rename-record"].contains(&step) {
                check(step);
                seen.set(seen.get() + 1);
            }
        }))
    });
    // A stop before the publish: the rename fails, and nothing is removed.
    testing::UPGRADE_FAIL_AT.set(RENAME as u64);
    assert!(rebuild_same(&dir, &opts()).is_err());
    testing::UPGRADE_FAIL_AT.set(0);
    testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
    assert_eq!(calls.get(), 4);
    refused("after a stop before the publish");
    // After the publish (the writer open removes the leftover, and the rebuild makes the folder again).
    Store::open(&dir, opts())?.close()?;
    assert!(!new_gen.exists());
    rebuild_same(&dir, &opts())?;
    refused("after the publish");
    assert!(answers_of(&dir).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A read-only store of this build that is open over an upgrade, and over an undo: its refresh fails and says that
/// the store moved (it would answer from the old files with no word), and it goes on answering what it had.
#[test]
fn a_reader_fails_loudly_when_the_generation_changes() -> Result<()> {
    let dir = fresh("reader");
    small(&dir, 0, 9)?;
    let reader = Store::open(&dir, read_only())?;
    let want = answers(&reader)?;
    reader.refresh()?;
    rebuild_same(&dir, &opts())?;
    let e = reader.refresh().unwrap_err().to_string();
    assert!(e.contains("the store moved to another generation: open it again"), "{e}");
    // Gate C, must 1: a read fails by itself too (it once answered the store before the upgrade, for ever).
    let e = answers(&reader).err().expect("a read of a reader of the source, after the publish").to_string();
    assert!(e.contains("the store moved to another generation: open it again"), "{e}");
    let lists = [reader.find_traces(&TraceQuery::default()).err(), reader.find_trace_ids(&TraceQuery::default()).err()];
    assert!(lists.iter().flatten().filter(|e| e.to_string().contains("open it again")).count() == 2, "{lists:?}");
    // A write in the new generation: a new reader sees it, the old one does not.
    let st = Store::open(&dir, opts())?;
    st.write(trace(40))?;
    st.close()?;
    let second = Store::open(&dir, read_only())?;
    assert!(answers(&second)?.contains("t0040") && answers(&reader).is_err());
    second.refresh()?;
    undo(&dir, true)?;
    let e = second.refresh().unwrap_err().to_string();
    assert!(e.contains("the store moved to another generation: open it again"), "{e}");
    assert!(answers(&second).unwrap_err().to_string().contains("moved to another generation"));
    // The first reader is in the live generation again.
    reader.refresh()?;
    assert_eq!(answers(&reader)?, want);
    assert_eq!(answers_of(&dir)?, want);
    drop((reader, second));
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A read-only store in another process, held open over the publish and the finalize, with NO call of `refresh`
/// before its reads: from the publish on every read fails and says "open it again" (gate C, must 1). It never
/// answers the store as it was before the upgrade, and never another answer.
#[test]
fn a_reader_of_the_source_answers_until_finalize() -> Result<()> {
    let root = fresh("reader-child");
    let (dir, talk) = (root.join("store"), root.join("talk"));
    std::fs::create_dir(&talk).unwrap();
    small(&dir, 0, 9)?;
    let want = answers_of(&dir)?;
    #[allow(clippy::zombie_processes)] // the end of the test waits for it; a test that fails ends the process
    let mut reader = child("reader", &dir, talk.to_str().unwrap());
    let wait = |name: &str| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !talk.join(name).exists() {
            assert!(std::time::Instant::now() < until, "the reader did not make {name}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::read_to_string(talk.join(name)).unwrap()
    };
    wait("ready");
    rebuild_same(&dir, &opts())?;
    let st = Store::open(&dir, opts())?;
    st.write(trace(41))?;
    st.close()?;
    std::fs::write(talk.join("ask-1"), b"")?;
    let (refresh, got) = wait("answer-1").split_once('\n').map(|(a, b)| (a.to_string(), b.to_string())).unwrap();
    assert!(refresh.contains("moved to another generation"), "the refresh after the publish: {refresh}");
    assert!(got.starts_with("ERROR ") && got.contains("moved to another generation: open it again"), "the reader of the source after the publish: {got}");
    assert_ne!(got, want);
    finalize(&dir)?;
    std::fs::write(talk.join("ask-2"), b"")?;
    let (refresh, got) = wait("answer-2").split_once('\n').map(|(a, b)| (a.to_string(), b.to_string())).unwrap();
    assert!(refresh.contains("moved to another generation"), "the refresh after the finalize: {refresh}");
    assert!(got.starts_with("ERROR ") && got.contains("moved to another generation: open it again"), "the reader of the source after the finalize: {got}");
    assert!(reader.wait().unwrap().success());
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A purge of a store with an old copy removes the copy first, and says so: the copy holds the text that was
/// deleted since the upgrade.
#[test]
fn a_purge_removes_the_go_back_copy_and_says_so() -> Result<()> {
    let dir = fresh("purge");
    small(&dir, 0, 9)?;
    rebuild_same(&dir, &opts())?;
    let new_gen = gens(&dir).pop().unwrap();
    let st = Store::open(&dir, opts())?;
    let old = st.old_copy()?.expect("an old copy after the upgrade");
    assert!(old.0 > 0 && old.1.is_some());
    assert_eq!(st.delete_traces(&DeleteTraces::UserId("user2".into()))?.traces_deleted, 2);
    let report = st.purge_deleted()?;
    assert_eq!(report.old_copy_bytes_removed, old.0, "{report:?}");
    assert_eq!(st.old_copy()?, None);
    let left: Vec<PathBuf> = files(&dir).into_keys().filter(|p| !p.starts_with(&new_gen)).collect();
    assert_eq!(left, [PathBuf::from(".magpie-writer.lock"), PathBuf::from("store.json")]);
    assert_eq!(st.purge_deleted()?.old_copy_bytes_removed, 0);
    st.close()?;
    assert!(undo(&dir, true).unwrap_err().to_string().contains("old copy of the store is gone"));
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A second upgrade while the old copy of the first is there is refused: a store keeps one old copy at most.
#[test]
fn undo_refuses_after_finalize_and_a_second_upgrade_needs_a_finalize() -> Result<()> {
    let dir = fresh("one-copy");
    small(&dir, 0, 6)?;
    rebuild_same(&dir, &opts())?;
    let before = files(&dir);
    let e = rebuild_same(&dir, &opts()).unwrap_err().to_string();
    assert!(e.contains("one old copy at most") && e.contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    finalize(&dir)?;
    let before = files(&dir);
    let e = undo(&dir, true).unwrap_err().to_string();
    assert!(e.contains("old copy of the store is gone") && e.contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    // No store, and a store that a writer has open.
    assert!(rebuild_same(dir.join("no-such"), &opts()).unwrap_err().to_string().contains("no store at"));
    assert!(!dir.join("no-such").exists());
    let st = Store::open(&dir, opts())?;
    for e in [rebuild_same(&dir, &opts()).unwrap_err(), finalize(&dir).unwrap_err(), undo(&dir, false).unwrap_err()] {
        assert!(e.to_string().contains("another writer has this store open"), "{e}");
    }
    st.close()?;
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// The mask policy and the price table of the options of an upgrade change no byte of a span or a score: the text
/// of the source is carried as it is, and a span with no cost gets none.
#[test]
fn a_rebuild_masks_nothing_and_prices_nothing() -> Result<()> {
    let dir = fresh("mask");
    small(&dir, 0, 6)?;
    let st = Store::open(&dir, opts())?;
    let mut free = span(60, 1);
    (free.cost, free.model, free.input) = (None, Some("made-up-large".into()), "mail ann@example.com about the invoice".into());
    st.write(vec![free])?;
    let mut note = Score::new("t0060", "note", 1.0, T0);
    note.comment = Some("mail ann@example.com".into());
    st.write_scores(vec![note])?;
    st.close()?;
    let want = answers_of(&dir)?;
    assert!(want.contains("ann@example.com"));
    let with = Options {
        mask: Some(MaskPolicy { rules: vec![MaskRule::builtin("email"), MaskRule::pattern("invoice", "invoice")], drop_attributes: vec!["k".into(), "deep".into()] }),
        prices: Some(serde_json::from_str(r#"{"perMillionTokens": {"made-up-large": {"input": 30, "output": 150}, "model-a": {"input": 1, "output": 1}}}"#).unwrap()),
        ..opts()
    };
    // The options do what they say for a write: the test would prove nothing with a policy that masks nothing.
    let other = dir.with_extension("written");
    let st = Store::open(&other, with.clone())?;
    let mut same = span(60, 1);
    (same.cost, same.model, same.input) = (None, Some("made-up-large".into()), "mail ann@example.com about the invoice".into());
    st.write(vec![same])?;
    st.commit()?;
    let written = st.get_span("t0060", "s1")?.unwrap();
    assert!(!written.input.contains("ann@example.com") && !written.input.contains("invoice") && written.cost.is_some() && written.attributes == Some(serde_json::json!({})), "{written:?}");
    st.close()?;
    std::fs::remove_dir_all(&other).unwrap();
    rebuild_same(&dir, &with)?;
    assert_eq!(answers_of(&dir)?, want);
    let st = Store::open(&dir, read_only())?;
    let carried = st.get_span("t0060", "s1")?.unwrap();
    assert!(carried.input == "mail ann@example.com about the invoice" && carried.cost.is_none() && !carried.cost_computed && carried.attributes.is_some(), "{carried:?}");
    drop(st);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// `next_piece` of the last commit of the span index of a store.
fn next_piece(dir: &Path) -> u64 {
    let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(testing::live(dir).join("meta.json")).unwrap()).unwrap();
    let payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().unwrap()).unwrap();
    payload["next_piece"].as_u64().unwrap()
}

/// A chat: each call sends the whole history and a new message (the shape of `tests/pointers.rs`): with pieces on,
/// the later inputs are pointers to pieces of the earlier spans.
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
            s
        })
        .collect()
}

/// A store with pieces is rebuilt whole: every text with a pointer comes back as its whole text, and the new store
/// has pieces again, whatever the options of the caller say. A store with no pieces gets none.
#[test]
fn a_store_with_pieces_is_rebuilt_whole() -> Result<()> {
    for (source_pieces, caller_pieces) in [(true, true), (true, false), (false, true)] {
        let dir = fresh("pieces");
        let st = Store::open(&dir, Options { pieces: source_pieces, ..opts() })?;
        for t in 0..4 {
            st.write(chat(&format!("chat{t}"), T0 + t * HOUR, 6, 600))?;
            st.commit()?;
        }
        st.write(trace(1))?;
        if source_pieces {
            st.commit()?;
            assert!(testing::pieces_of(&st)?.iter().any(|p| p.texts.iter().any(|t| t.has_recipe)), "the source has no text with a pointer: the test proves nothing");
        }
        st.close()?;
        assert_eq!(next_piece(&dir) > 0, source_pieces);
        let want = answers_of(&dir)?;
        let found = |dir: &Path| -> Result<Vec<u64>> {
            let st = Store::open(dir, read_only())?;
            ["chat2q3w17", "chat0a5w599", "chat1q0w0"].iter().map(|w| st.count(&Filter { text: Some(Text::words(*w)), ..Default::default() })).collect()
        };
        let counts = found(&dir)?;
        assert_eq!(counts, [3, 1, 6], "the spans that hold a word of the chats");
        let longest = want.lines().map(str::len).max().unwrap();
        assert!(longest > 30_000, "the longest line of the source has {longest} bytes");
        rebuild_same(&dir, &Options { pieces: caller_pieces, ..opts() })?;
        assert_eq!(answers_of(&dir)?, want, "pieces of the source: {source_pieces}, of the caller: {caller_pieces}");
        assert_eq!(found(&dir)?, counts, "the spans that hold a word, after the rebuild");
        assert_eq!(next_piece(&dir) > 0, source_pieces, "the new store has pieces when the source has them (the caller: {caller_pieces})");
        let st = Store::open(&dir, Options { pieces: source_pieces, ..opts() })?;
        if source_pieces {
            assert!(testing::pieces_of(&st)?.iter().any(|p| p.texts.iter().any(|t| t.has_recipe)), "the new store has no text with a pointer");
        }
        for text in ["chat2q3w17", "chat0a5w599"] {
            assert!(!st.search(&Filter { text: Some(Text::words(text)), ..Default::default() }, Default::default(), 10)?.is_empty(), "{text} is not found after the rebuild");
        }
        st.close()?;
        std::fs::remove_dir_all(&dir).unwrap();
    }
    Ok(())
}

/// A volume with no room for the rebuild: refused before a byte is written, with the numbers.
#[test]
fn no_room_refuses_before_a_byte() -> Result<()> {
    let dir = fresh("room");
    small(&dir, 0, 6)?;
    let before = files(&dir);
    testing::FREE_BYTES.set(Some(4096));
    let e = rebuild_same(&dir, &opts()).unwrap_err();
    testing::FREE_BYTES.set(None);
    assert!(e.to_string().contains("DISK_FULL: the upgrade of") && e.to_string().contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    rebuild_same(&dir, &opts())?;
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// The room that an upgrade asks for at its start is enough for all of it, also for texts that take 20 times less on the disk
/// than in memory. (The build store once asked for the room of accepted writes, 3 times the text that waits for its
/// commit: a volume with more than the asked room stopped the upgrade in the middle, after most of its work. Seen on a
/// real volume, `results/anu118-finish`.) And a volume that another program fills meanwhile: the error says so.
#[test]
fn the_room_that_an_upgrade_asks_for_is_enough() -> Result<()> {
    let dir = fresh("enough");
    let opts = Options { min_free_bytes: Some(1 << 20), ..opts() };
    let st = Store::open(&dir, opts.clone())?;
    for i in 0..60 {
        st.write(vec![Span { input: format!("number{i} {}", "the same words again and again ".repeat(33_000)), ..Span::new(&format!("t{i}"), "s", "llm_call", T0 + i) }])?;
    }
    st.close()?;
    let before = files(&dir);
    // "DISK_FULL: the upgrade of .. needs 4 MB on the volume": so many are there then.
    testing::FREE_BYTES.set(Some(0));
    let refused = rebuild_same(&dir, &opts).unwrap_err().to_string();
    let need = refused.split_once(" needs ").and_then(|(_, t)| t.split(' ').next()?.parse::<u64>().ok()).unwrap_or_else(|| panic!("{refused}")) << 20;
    assert!(need < 20 << 20, "the store needs {need} bytes: its texts do not compress, the test proves nothing");
    // Another program: the volume has the room at the check, and a half of it when the build begins.
    testing::FREE_BYTES.set(Some(need));
    testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = Some(std::rc::Rc::new(|step: &str| if step == "build" { testing::FREE_BYTES.set(Some(1 << 19)) })));
    let e = rebuild_same(&dir, &opts).unwrap_err().to_string();
    testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
    assert!(e.contains("DISK_FULL: the volume of the store ran out of room while the upgrade wrote the new files") && !e.contains("writes are taken again"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    // With the room that it asks for.
    testing::FREE_BYTES.set(Some(need));
    let done = rebuild_same(&dir, &opts);
    testing::FREE_BYTES.set(None);
    assert_eq!(done?.spans, 60);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A damaged file of the source (one byte of a stored-documents file) stops the upgrade at its first step: the
/// checksum of Tantivy. Nothing is changed.
#[test]
fn a_damaged_source_file_stops_the_upgrade() -> Result<()> {
    let dir = fresh("damaged");
    small(&dir, 0, 6)?;
    let live = testing::live(&dir);
    let file = std::fs::read_dir(&live)?.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "store")).max_by_key(|p| std::fs::metadata(p).unwrap().len()).unwrap();
    let mut bytes = std::fs::read(&file)?;
    let at = bytes.len() / 2;
    bytes[at] ^= 0x55;
    std::fs::write(&file, bytes)?;
    let before = files(&dir);
    let e = rebuild_same(&dir, &opts()).unwrap_err().to_string();
    assert!(e.contains("the checksum of") && e.contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// Puts one more record at the end of the write log of a closed store: `body` with the next number. (After a close
/// the newest log file is empty, and its name is the number of the next record.)
fn append_record(dir: &Path, body: &[u8]) {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(testing::live(dir).join("wal")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    let log = logs.pop().unwrap();
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0, "the newest log file of a closed store is empty");
    let seq: u64 = log.file_stem().unwrap().to_str().unwrap().parse().unwrap();
    let mut record = Vec::new();
    record.extend((body.len() as u32).to_le_bytes());
    record.extend(crc32fast::hash(body).to_le_bytes());
    record.extend(seq.to_le_bytes());
    record.extend(body);
    std::fs::write(&log, record).unwrap();
}

/// Puts these records at the end of the write log of a closed store, in order, with the next numbers.
fn append_records(dir: &Path, bodies: &[String]) {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(testing::live(dir).join("wal")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    let log = logs.pop().unwrap();
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0, "the newest log file of a closed store is empty");
    let seq: u64 = log.file_stem().unwrap().to_str().unwrap().parse().unwrap();
    let mut bytes = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(crc32fast::hash(body.as_bytes()).to_le_bytes());
        bytes.extend((seq + i as u64).to_le_bytes());
        bytes.extend(body.as_bytes());
    }
    std::fs::write(&log, bytes).unwrap();
}

fn spans_record(spans: &[Span]) -> String {
    format!(r#"{{"Spans":{{"replace":false,"spans":{}}}}}"#, serde_json::to_string(spans).unwrap())
}

/// Every byte of the log files of a live folder.
fn log_bytes(live: &Path) -> Vec<u8> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(live.join("wal")).unwrap().map(|e| e.unwrap().path()).collect();
    logs.sort();
    logs.iter().flat_map(|p| std::fs::read(p).unwrap()).collect()
}

fn has(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// The record that takes the number of a delete that is not carried (B7) is a delete of an empty list of trace
/// ids. An open applies it as nothing: the record after it is applied, and no trace goes.
#[test]
fn the_record_that_does_nothing_is_applied_as_nothing() -> Result<()> {
    let dir = fresh("nothing");
    let (with, without) = (dir.join("with"), dir.join("without"));
    small(&with, 0, 6)?;
    copy_dir(&with, &without);
    append_records(&with, &[r#"{"Delete":{"traceIds":[]}}"#.to_string(), spans_record(&trace(30))]);
    append_records(&without, &[spans_record(&trace(30))]);
    let (a, b) = (Store::open(&with, opts())?, Store::open(&without, opts())?);
    let (got, want) = (answers(&a)?, answers(&b)?);
    assert!(want.contains("t0030") && want.contains("t0002"), "the test store is not what the test says");
    assert_eq!(got, want, "the store with the record that does nothing");
    a.close()?;
    b.close()?;
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A delete in a tail (a process stopped inside the call) and a step that changes what a query means (B7): the
/// delete is NOT run from its old record. Its number goes to a record that does nothing (the record after it is
/// applied), the report counts it, and its text is not in the log of the new generation. Without the change the
/// delete runs, as an open of the source runs it. By a user id, a session id, trace ids and a filter.
#[test]
fn a_delete_in_a_tail_is_not_run_when_queries_change() -> Result<()> {
    let cases = [
        ("user", r#"{"userId":"user2"}"#, "t0002"),
        ("session", r#"{"sessionId":"sess2"}"#, "t0002"),
        ("ids", r#"{"traceIds":["t0003","t0005"]}"#, "t0003"),
        ("filter", r#"{"filter":{"anySpan":[{"userId":"user3"}]}}"#, "t0003"),
    ];
    for (case, delete, gone) in cases {
        let dir = fresh(&format!("queries-{case}"));
        let (run, kept) = (dir.join("run"), dir.join("kept"));
        small(&run, 0, 6)?;
        append_records(&run, &[format!(r#"{{"Delete":{delete}}}"#), spans_record(&trace(31))]);
        copy_dir(&run, &kept);

        // The step changes no query: the tail is copied, and the delete runs.
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let report = rebuild_same(&run, &opts())?;
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        assert!(steps.contains(&"copy-tail".to_string()) && report.deletes_not_run == 0 && report.tail_records == 2, "{case}: {report:?}");
        let got = answers_of(&run)?;
        assert!(!got.contains(gone) && got.contains("t0031"), "{case}: the delete of the tail did not run");

        // The step changes what a query means: the delete is not run.
        testing::QUERIES_CHANGE.set(true);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let (seen2, gen) = (seen.clone(), testing::live(&kept).parent().unwrap().join(&kept).join(next_gen(&kept)));
        testing::UPGRADE_HOOK.with_borrow_mut(|h| {
            *h = Some(std::rc::Rc::new(move |step: &str| {
                if step == "recover" {
                    *seen2.borrow_mut() = log_bytes(&gen);
                }
            }))
        });
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let report = rebuild_same(&kept, &opts());
        testing::QUERIES_CHANGE.set(false);
        testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        let report = report?;
        assert!(steps.contains(&"write-tail-again".to_string()) && !steps.contains(&"copy-tail".to_string()), "{case}: {steps:?}");
        assert!(report.deletes_not_run == 1 && report.tail_records == 2, "{case}: {report:?}");
        let got = answers_of(&kept)?;
        assert!(got.contains(gone) && got.contains("t0031"), "{case}: the delete of the tail ran, or the record after it was not applied");
        // The log of the new generation before the open that applies it: the record that does nothing, the
        // spans, and no word of the delete.
        let log = seen.borrow();
        assert!(has(&log, r#"{"Delete":{"traceIds":[]}}"#) && has(&log, "t0031"), "{case}: the new log has no record that does nothing");
        for word in ["\"Delete\":{\"userId", "\"Delete\":{\"sessionId", "\"t0005\"", "anySpan"] {
            assert!(!has(&log, word), "{case}: the new log holds {word:?} of the delete");
        }
        // A writer of the upgraded store goes on with the next number.
        let st = Store::open(&kept, opts())?;
        st.write(trace(32))?;
        st.close()?;
        assert!(answers_of(&kept)?.contains("t0032"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    Ok(())
}

/// The folder name of the generation that the next upgrade of the store in `dir` makes.
fn next_gen(dir: &Path) -> String {
    let live = testing::live(dir);
    let n = if live == dir { 1 } else { live.file_name().unwrap().to_str().unwrap()[4..].parse::<u64>().unwrap() };
    format!("gen-{:010}", n + 1)
}

/// A span that an older build took and that the rules of this build refuse (B2 `rules_change`, B6): the rebuild
/// carries it as it is from the index. In the TAIL such a span stops the upgrade at the open that applies the
/// tail, and the store is the source, with no byte changed.
#[test]
fn an_old_span_that_the_new_rules_refuse_is_carried_as_it_is() -> Result<()> {
    struct Off;
    impl Drop for Off {
        fn drop(&mut self) {
            testing::RULES_CHANGE.store(false, Relaxed);
        }
    }
    let dir = fresh("rules");
    small(&dir, 0, 6)?;
    let mut old = span(50, 0);
    old.kind = testing::RULES_CHANGE_KIND.into();
    let st = Store::open(&dir, opts())?;
    st.write(vec![old.clone()])?;
    st.close()?;
    let want = answers_of(&dir)?;
    let _off = Off;
    testing::RULES_CHANGE.store(true, Relaxed);
    let scratch = fresh("rules-scratch");
    let st = Store::open(&scratch, opts())?;
    assert!(st.write(vec![old.clone()]).unwrap_err().to_string().contains("testing::RULES_CHANGE"), "the test needs rules that refuse the span");
    st.close()?;
    std::fs::remove_dir_all(&scratch).unwrap();
    rebuild_same(&dir, &opts())?;
    assert_eq!(answers_of(&dir)?, want, "the store after the rebuild with the new rules");
    assert_eq!(Store::open(&dir, read_only())?.get_span("t0050", "s0")?, Some(old.clone()));
    finalize(&dir)?;
    // The same span in the tail.
    let mut late = span(51, 0);
    late.kind = testing::RULES_CHANGE_KIND.into();
    append_records(&dir, &[spans_record(&[late])]);
    let before = files(&dir);
    testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
    let e = rebuild_same(&dir, &opts()).unwrap_err().to_string();
    let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
    assert!(e.contains("testing::RULES_CHANGE") && steps.last().map(String::as_str) == Some("recover"), "{e}\n{steps:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "after the failed upgrade the folder is the source");
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// The tail must pass the recovery of the new generation before the publish. A record that the replay refuses (a
/// span that breaks a rule of `Span`, under a good checksum): the upgrade fails at the step `recover`, and the
/// store is the source, with not one byte changed. And a whole record that cannot be read stops it at the first step.
#[test]
fn the_tail_passes_the_recovery_before_publish() -> Result<()> {
    for case in ["refused", "unreadable"] {
        let dir = fresh(&format!("recover-{case}"));
        small(&dir, 0, 6)?;
        let mut bad = span(70, 0);
        bad.ended_at = Some(bad.started_at - 1);
        let body = match case {
            "refused" => format!(r#"{{"Spans":{{"replace":false,"spans":[{}]}}}}"#, serde_json::to_string(&bad).unwrap()),
            _ => r#"{"Spans":{"replace":false,"spans":[{"no_such_field":1}]}}"#.to_string(),
        };
        append_record(&dir, body.as_bytes());
        // The source does not open for writing with this record either: the test compares the two errors. (That
        // open leaves a new empty log file.)
        let open = Store::open(&dir, opts()).err().expect("the record must stop an open").to_string();
        let before = files(&dir);
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let e = rebuild_same(&dir, &opts()).unwrap_err().to_string();
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        match case {
            "refused" => {
                assert!(e.contains("ended_at is before started_at") && open.contains("ended_at is before started_at"), "{e}\n{open}");
                assert_eq!(steps.last().map(String::as_str), Some("recover"), "{steps:?}");
            }
            _ => {
                assert!(e.contains("is whole but cannot be read") && open.contains("is whole but cannot be read"), "{e}\n{open}");
                assert_eq!(steps, ["inspect"]);
            }
        }
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "{case}: after the failed upgrade the folder is the source");
        std::fs::remove_dir_all(&dir).unwrap();
    }
    Ok(())
}

/// The check of the new generation finds a span that is not the span of the source: one changed span, and two
/// equal copies of a span that changed in the same way (a check that adds the hashes with XOR, or that counts
/// only, or that reads the source two times, passes them). The upgrade fails, and the store is the source.
#[test]
fn verify_finds_a_span_that_changed_on_the_way() -> Result<()> {
    let dir = fresh("verify");
    small(&dir, 0, 6)?;
    let before = files(&dir);
    let copies = answers_of(&dir)?.lines().filter(|l| l.contains(r#""t0000""#) && l.contains(r#""s1""#) && l.contains("answer 0.1")).count();
    assert_eq!(copies, 2, "the store of the test has two equal copies of one span");
    for change in [1, 2] {
        testing::UPGRADE_CHANGE.set(change);
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let res = rebuild_same(&dir, &opts());
        testing::UPGRADE_CHANGE.set(0);
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        let e = res.expect_err("a rebuild that changed a span must fail").to_string();
        assert!(e.contains("the sums of their lines differ") && steps.last().map(String::as_str) == Some("verify"), "change {change}: {e}; {steps:?}");
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "change {change}: after the failed upgrade the folder is the source");
    }
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A log sink of these tests (ANU-122): each `keep` call becomes a file `<first record>.log` of its folder (a
/// temporary file, then a rename). With `hold`, a `keep` call says that it waits and then ends the process: the
/// state of a kill while the sink has not kept a record.
struct CopySink {
    dir: PathBuf,
    hold: std::sync::atomic::AtomicBool,
    waits: std::sync::atomic::AtomicBool,
}

impl CopySink {
    fn on(dir: &Path) -> std::sync::Arc<CopySink> {
        std::fs::create_dir_all(dir).unwrap();
        std::sync::Arc::new(CopySink { dir: dir.to_path_buf(), hold: false.into(), waits: false.into() })
    }
}

impl magpiedb::LogSink for CopySink {
    fn start(&self) -> std::io::Result<magpiedb::SinkHolds> {
        let recs = log_records(&self.dir);
        if let Some(w) = recs.windows(2).find(|w| w[1].0 != w[0].0 + 1) {
            return Err(std::io::Error::other(format!("the copy has record {} after {}", w[1].0, w[0].0)));
        }
        Ok(recs.last().map_or(magpiedb::SinkHolds::Nothing, |r| magpiedb::SinkHolds::UpTo(r.0)))
    }
    fn keep(&self, first: u64, _last: u64, records: &magpiedb::LogRecords<'_>) -> std::io::Result<()> {
        if self.hold.load(Relaxed) {
            self.waits.store(true, Relaxed);
            // The commit of the main thread, then the end of the process, as a kill.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            std::process::abort();
        }
        use std::io::Write;
        let tmp = self.dir.join(format!("{first:020}.tmp"));
        let mut f = std::fs::File::create(&tmp)?;
        records.blocks().try_for_each(|b| f.write_all(b))?;
        std::fs::rename(&tmp, self.dir.join(format!("{first:020}.log")))
    }
}

/// The whole records of the `*.log` files of a folder, in name order: (number, bytes). The header of a record is
/// `len u32 | crc32 u32 | seq u64` (wal.rs).
fn log_records(dir: &Path) -> Vec<(u64, Vec<u8>)> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir).map_or(Vec::new(), |d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect());
    names.sort();
    let mut out = Vec::new();
    for bytes in names.iter().map(|f| std::fs::read(f).unwrap()) {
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

/// The folder of the live files of a store: the generation that its record names, or the store folder.
fn live_of(dir: &Path) -> PathBuf {
    match record(dir).split(r#""generation":"#).nth(1) {
        Some(n) => dir.join(format!("gen-{:010}", n.trim_end_matches('}').trim().parse::<u64>().unwrap())),
        None => dir.to_path_buf(),
    }
}

/// A store that stopped while its sink had not kept a record that a commit holds (the child `sink-held`): the
/// store, the folder of the copy, and the numbers of the records that the log has and the copy lacks.
fn held_by_the_sink(root: &Path) -> (PathBuf, PathBuf, Vec<u64>) {
    let (store, copy) = (root.join("store"), root.join("copy"));
    stopped("sink-held", &store, copy.to_str().unwrap());
    let has: Vec<u64> = log_records(&copy).iter().map(|r| r.0).collect();
    let lacks: Vec<u64> = log_records(&live_of(&store).join("wal")).iter().map(|r| r.0).filter(|q| !has.contains(q)).collect();
    assert!(!has.is_empty() && !lacks.is_empty(), "the test is wrong: the copy has {has:?} and lacks {lacks:?}");
    (store, copy, lacks)
}

/// The log sink and the rebuild (ANU-122 with ANU-118). A log file that a commit covers stays while the sink has
/// not kept its records. A rebuild with the sink in its options carries those files, and its open of the new
/// generation gives the sink every record that it lacks: the copy is then the copy that a normal open of the store
/// would have made, byte for byte, with no gap. After a finalize the store opens with the same sink and goes on.
#[test]
fn a_rebuild_gives_the_sink_the_records_that_it_lacks() -> Result<()> {
    let root = fresh("sink");
    let (store, copy, lacks) = held_by_the_sink(&root);
    // The control: a copy of the store and of the sink's folder, opened the normal way with the sink.
    let (control, control_copy) = (root.join("control"), root.join("control-copy"));
    copy_dir(&store, &control);
    copy_dir(&copy, &control_copy);
    let st = Store::open(&control, Options { log_sink: Some(CopySink::on(&control_copy)), ..opts() })?;
    let want = answers(&st)?;
    st.close()?;
    let want_copy = log_records(&control_copy);
    assert!(lacks.iter().all(|q| want_copy.iter().any(|r| r.0 == *q)) && want.contains("t0041"), "the test is wrong: the normal open did not give the sink {lacks:?}");

    let report = rebuild_same(&store, &Options { log_sink: Some(CopySink::on(&copy)), ..opts() })?;
    assert_eq!(report.steps, STEPS);
    assert_eq!(answers_of(&store)?, want, "the store after the rebuild");
    assert!(log_records(&copy) == want_copy, "the copy of the sink after the rebuild is not the copy after a normal open: it has {:?}", log_records(&copy).iter().map(|r| r.0).collect::<Vec<_>>());
    finalize(&store)?;
    let st = Store::open(&store, Options { log_sink: Some(CopySink::on(&copy)), ..opts() })?;
    st.write(trace(50))?;
    st.close()?;
    let recs = log_records(&copy);
    assert!(recs.len() > want_copy.len() && recs.windows(2).all(|w| w[1].0 == w[0].0 + 1), "the copy after a new write: {:?}", recs.iter().map(|r| r.0).collect::<Vec<_>>());
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A rebuild WITHOUT the sink in its options is an open without the sink (docs/guide/log-sink.md, "The copy has a
/// gap"): the new generation does not keep the log file for the sink. It is never silent: the next open with the
/// sink is refused and says so, and it changes nothing. Until the finalize the old copy still has the file: an
/// undo puts the store back, and an open with the sink then gives it the record.
#[test]
fn a_rebuild_without_the_sink_is_loud_at_the_next_open_and_undo_gets_the_records_back() -> Result<()> {
    let root = fresh("sink-none");
    let (store, copy, lacks) = held_by_the_sink(&root);
    let old_log = log_records(&live_of(&store).join("wal"));
    rebuild_same(&store, &opts())?;
    let (before, copy_before) = (files(&store), files(&copy));
    let e = Store::open(&store, Options { log_sink: Some(CopySink::on(&copy)), ..opts() }).err().expect("an open with a sink whose copy has a gap").to_string();
    assert!(e.contains("no longer has record") && e.contains("new copy"), "{e}");
    let mut after = files(&store);
    after.remove(Path::new(".magpie-writer.lock"));
    let mut want = before;
    want.remove(Path::new(".magpie-writer.lock"));
    assert!(after == want && files(&copy) == copy_before, "the refused open changed the store or the copy");
    // The way back, before a finalize.
    undo(&store, false)?;
    assert!(log_records(&live_of(&store).join("wal")) == old_log, "after the undo the log is not the log of the source");
    let st = Store::open(&store, Options { log_sink: Some(CopySink::on(&copy)), ..opts() })?;
    assert!(answers(&st)?.contains("t0041"));
    st.close()?;
    let recs = log_records(&copy);
    assert!(lacks.iter().all(|q| recs.iter().any(|r| r.0 == *q)) && recs.windows(2).all(|w| w[1].0 == w[0].0 + 1), "the copy after the undo and an open: {:?}", recs.iter().map(|r| r.0).collect::<Vec<_>>());
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// An undo loses the writes after the upgrade in the store, and the sink has kept them: the copy is then ahead of
/// the store, and the next open with the sink is refused and says to restore from the copy (the writes are not
/// lost: the copy has them).
#[test]
fn an_undo_after_writes_that_the_sink_kept_leaves_a_copy_that_is_ahead() -> Result<()> {
    let root = fresh("sink-undo");
    let (store, copy) = (root.join("store"), root.join("copy"));
    small(&store, 0, 6)?;
    let with_sink = || Options { log_sink: Some(CopySink::on(&copy) as std::sync::Arc<dyn magpiedb::LogSink>), ..opts() };
    Store::open(&store, with_sink())?.close()?;
    rebuild_same(&store, &with_sink())?;
    let st = Store::open(&store, with_sink())?;
    st.write(trace(60))?;
    st.close()?;
    let kept = log_records(&copy);
    assert!(!kept.is_empty());
    assert!(undo(&store, false).is_err(), "an undo with a later write and no flag");
    assert_eq!(undo(&store, true)?.writes_lost, 1);
    assert!(store.join(".magpie-undo.json").exists(), "an undo that loses writes leaves its mark");
    let refused = |when: &str| {
        let before = files(&store);
        let e = Store::open(&store, with_sink()).err().unwrap_or_else(|| panic!("{when}: an open with a copy that holds lost writes")).to_string();
        // Both ways out (the undo changed no format, so the restore holds too).
        assert!(e.contains("the copy holds lost writes") && e.contains("Two ways out") && e.contains("a new, empty copy") && e.contains("restore the store from the copy"), "{when}: {e}");
        assert_eq!(changes(&before, &files(&store)), Vec::<String>::new(), "{when}: the refused open changed the store");
        assert!(log_records(&copy) == kept, "{when}: the refused open changed the copy");
    };
    refused("right after the undo");
    // Gate C, the first must of the sink: the operator goes around the refusal with an open WITHOUT the sink, and
    // the store takes exactly as many new records as the undo lost. The numbers of the copy and of the log are
    // then equal again, and their records are not: the open with the sink must still be refused. (Before the
    // mark it was accepted, and the copy held the lost record under the number of the new one.)
    let st = Store::open(&store, opts())?;
    st.write(trace(61))?;
    st.close()?;
    refused("after as many new records as were lost");
    // An upgrade with that copy is refused in its first step, before a byte is written.
    let before = files(&store);
    let e = rebuild_same(&store, &with_sink()).unwrap_err().to_string();
    assert!(e.contains("the copy holds lost writes"), "{e}");
    assert_eq!(changes(&before, &files(&store)), Vec::<String>::new(), "the refused upgrade changed the store");
    // The way out that leaves the writes lost: a new, empty copy. The open takes it, and the mark goes.
    let copy2 = root.join("copy2");
    Store::open(&store, Options { log_sink: Some(CopySink::on(&copy2) as std::sync::Arc<dyn magpiedb::LogSink>), ..opts() })?.close()?;
    assert!(!store.join(".magpie-undo.json").exists(), "the open with a new copy removes the mark");
    Store::open(&store, Options { log_sink: Some(CopySink::on(&copy2) as std::sync::Arc<dyn magpiedb::LogSink>), ..opts() })?.close()?;
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// Gate C, the second must of the sink: a state of the sink that the open of the new generation refuses (a copy
/// ahead of the log, a copy with a gap, a sink with no write log) stops the upgrade in its first step. Before, the
/// whole new generation was written first. Nothing is changed, and no folder is made.
#[test]
fn a_bad_sink_stops_the_upgrade_before_a_byte() -> Result<()> {
    let root = fresh("sink-inspect");
    let (store, copy) = (root.join("store"), root.join("copy"));
    small(&store, 0, 6)?;
    let with_sink = |copy: &Path| Options { log_sink: Some(CopySink::on(copy) as std::sync::Arc<dyn magpiedb::LogSink>), ..opts() };
    Store::open(&store, with_sink(&copy))?.close()?;
    // The steps that ran: the upgrade must stop in `inspect`.
    let stops = |dir: &Path, o: &Options, text: &str| {
        let before = files(dir);
        testing::UPGRADE_STEPS.set(Some(Vec::new()));
        let e = rebuild_same(dir, o).err().unwrap_or_else(|| panic!("{text}: the upgrade ran")).to_string();
        let steps = testing::UPGRADE_STEPS.take().unwrap();
        assert!(e.contains(text), "{text}: {e}");
        assert_eq!(steps, ["inspect"], "{text}: the upgrade went on after its first step");
        assert_eq!(changes(&before, &files(dir)), Vec::<String>::new(), "{text}: the refused upgrade changed the store");
    };
    // A sink with no write log.
    stops(&store, &Options { durability: Durability::None, ..with_sink(&copy) }, "needs a write log");
    // A copy ahead: the store folder as it was, and a copy that got one more record since.
    let older = root.join("older");
    copy_dir(&store, &older);
    let st = Store::open(&store, with_sink(&copy))?;
    st.write(trace(70))?;
    st.close()?;
    stops(&older, &with_sink(&copy), "the copy is ahead of this store");
    // A copy with a gap: the store ran without the sink, and a commit and an open removed records that the copy
    // never got.
    let st = Store::open(&store, opts())?;
    st.write(trace(71))?;
    st.close()?;
    Store::open(&store, opts())?.close()?;
    stops(&store, &with_sink(&copy), "no longer has record");
    // A good sink: the upgrade runs.
    let copy2 = root.join("copy2");
    rebuild_same(&store, &with_sink(&copy2))?;
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// `upgrade::check` only reads: no lock (it runs while a writer has the store open), no file. It names the old
/// copy of an upgrade and the folder that an upgrade which did not finish left; `finalize` and `undo` remove such
/// a folder, as a writer open does (gate C, must 2).
#[test]
fn check_only_reads_and_every_command_removes_a_leftover() -> Result<()> {
    let dir = fresh("check");
    small(&dir, 0, 6)?;
    let this = magpiedb::internals::SCHEMA_VERSION;
    let st = Store::open(&dir, opts())?;
    let before = files(&dir);
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert_eq!((c.from, c.to, c.needed, c.kind.as_str(), c.old_copy_bytes, c.leftovers.len()), (this, this, false, "none", 0, 0));
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "check changed the store");
    st.write(trace(80))?;
    st.close()?;
    let live_gen = c.generation;
    rebuild_same(&dir, &opts())?;
    // A folder as a killed upgrade leaves it.
    let left = dir.join(format!("gen-{:010}", live_gen + 2));
    let leave = || {
        std::fs::create_dir(&left).unwrap();
        std::fs::write(left.join("text-of-a-span"), b"a copy of text of the store").unwrap();
    };
    leave();
    let before = files(&dir);
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert_eq!((c.generation, c.needed, c.leftovers.clone()), (live_gen + 1, false, vec![left.clone()]));
    assert!(c.old_copy_bytes > 0 && c.old_copy_since_ms.is_some());
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "check changed the store");
    // An undo that is refused (nothing to lose here, so it runs): the folder goes first.
    undo(&dir, false)?;
    assert!(!left.exists(), "undo left the folder of a killed upgrade");
    rebuild_same(&dir, &opts())?;
    leave();
    finalize(&dir)?;
    assert!(!left.exists(), "finalize left the folder of a killed upgrade");
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert_eq!((c.old_copy_bytes, c.leftovers.len()), (0, 0));
    // A folder that cannot be removed: the command fails and names it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        leave();
        std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o500)).unwrap();
        let e = finalize(&dir).unwrap_err().to_string();
        std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(e.contains(left.to_str().unwrap()) && e.contains("cannot be removed"), "{e}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A rebuild that fails and then cannot remove its generation folder says BOTH: the cause first, then the folder
/// that stays (before, the error of the clean-up took the place of the cause). The next writer open removes the
/// folder (the leftover rule).
#[test]
fn a_cleanup_that_fails_does_not_hide_the_cause() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = fresh("cleanup");
    small(&dir, 0, 6)?;
    let new_gen = dir.join(format!("gen-{:010}", gens(&dir).len() + 2));
    let stuck = new_gen.clone();
    testing::UPGRADE_HOOK.with_borrow_mut(|h| {
        *h = Some(std::rc::Rc::new(move |step: &str| {
            if step == "verify" {
                std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();
            }
        }))
    });
    testing::UPGRADE_FAIL_AT.set(4); // verify
    let res = rebuild_same(&dir, &opts());
    testing::UPGRADE_FAIL_AT.set(0);
    testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
    let could_write = std::fs::write(new_gen.join("probe"), b"").is_ok(); // a user who may write everywhere (root)
    std::fs::set_permissions(&new_gen, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = res.expect_err("the rebuild must fail").to_string();
    if !could_write {
        assert!(e.contains("testing::UPGRADE_FAIL_AT: step 4 (verify)") && e.contains("cannot be removed") && e.find("UPGRADE_FAIL_AT") < e.find("cannot be removed"), "{e}");
        assert!(new_gen.exists());
    }
    Store::open(&dir, opts())?.close()?;
    assert!(!new_gen.exists(), "the writer open removes the leftover");
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// A store that a person does not stand next to: the upgrade of an open (`Upgrade::Auto`), here of a store that has
/// the format of this build already.
fn rebuild_auto(dir: &Path, progress: &UpgradeProgress) -> Result<magpiedb::upgrade::UpgradeReport> {
    rebuild_same_with(dir, &opts(), false, progress)
}

/// The rebuild of a larger store reads it on several threads and builds its segments side by side (groups, bulk.rs).
/// The answers, the order of the export and the order of the copies of a span are those of one thread; a span that is
/// larger than a part of the walk, and scores, come through; and each new segment covers one stretch of time.
#[test]
fn a_rebuild_on_many_threads_gives_the_store_of_one_thread() -> Result<()> {
    let root = fresh("threads");
    let source = root.join("store");
    let st = Store::open(&source, opts())?;
    // Segments that all cover the same time: the walk takes its rows from all of them.
    for part in 0..5 {
        for i in (part..400).step_by(5) {
            st.write(trace(i))?;
            st.write_scores(vec![Score::new(&format!("t{i:04}"), "quality", 0.25 * (i % 4) as f64, T0 + i as i64)])?;
        }
        st.commit()?;
    }
    let mut huge = span(7, 9);
    huge.input = "a huge text ".repeat(500_000); // 6 MB: over one part
    st.write(vec![huge, span(7, 1), span(7, 1)])?; // and two more copies of one span
    st.commit()?;
    st.delete_trace("t0011")?;
    st.close()?;
    let lines = |dir: &Path| -> Result<String> { Store::open(dir, read_only())?.export(&ExportQuery::default())?.collect() };
    let (want, want_lines) = (answers_of(&source)?, lines(&source)?);
    let limits = testing::BulkLimits { workers: 3, text_bytes: 16 << 10, held_bytes: 1 << 30, heap_bytes: 64 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 };
    for threads in [1, 4] {
        let dir = root.join(format!("with-{threads}"));
        copy_dir(&source, &dir);
        testing::UPGRADE_WORKERS.store(threads, Relaxed);
        testing::BULK.set((threads > 1).then_some(limits));
        let report = rebuild_same(&dir, &opts());
        testing::BULK.set(None);
        testing::UPGRADE_WORKERS.store(0, Relaxed);
        let report = report?;
        assert_eq!(report.spans, 399 * 3 + 3, "{threads} threads");
        assert!(lines(&dir)? == want_lines, "{threads} threads: the export in its order");
        assert!(answers_of(&dir)? == want, "{threads} threads: the answers");
        if threads > 1 {
            let st = Store::open(&dir, read_only())?;
            let mut times: Vec<(i64, i64)> = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| (s.from.unwrap(), s.to.unwrap())).collect();
            times.sort();
            assert!(times.len() > 5, "the rebuild made {} segments: no groups", times.len());
            assert!(times.windows(2).all(|w| w[0].1 <= w[1].0), "segments that cover the same time: {times:?}");
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// `UpgradeProgress`: the steps that a person sees come in order with a share that grows, and a stop ends the
/// upgrade at once with the store as it was. A stop in the last moment, after the publish, changes nothing.
#[test]
fn an_upgrade_says_how_far_it_is_and_stops_when_asked() -> Result<()> {
    let root = fresh("progress");
    let source = root.join("store");
    small(&source, 0, 9)?;
    let want = answers_of(&source)?;
    let (before, had) = (files(&source), gens(&source).len());
    let hook = |h: Option<std::rc::Rc<dyn Fn(&str)>>| testing::UPGRADE_HOOK.with_borrow_mut(|s| *s = h);
    for step in ["inspect", "prepare", "build", "verify", "copy-tail", "recover", "publish-rename-record"] {
        let dir = root.join(step);
        copy_dir(&source, &dir);
        let progress = std::sync::Arc::new(UpgradeProgress::new());
        assert_eq!(progress.now(), None);
        let (p, seen) = (progress.clone(), std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
        let s = seen.clone();
        hook(Some(std::rc::Rc::new(move |name: &str| {
            s.borrow_mut().extend(p.now().map(|n| n.step));
            if name == step {
                p.stop();
            }
        })));
        let res = rebuild_same_with(&dir, &opts(), true, &progress);
        hook(None);
        let steps = seen.borrow().clone();
        assert!(steps.windows(2).all(|w| w[0] <= w[1]), "{step}: {steps:?}");
        let now = progress.now().unwrap();
        assert!(now.steps == 5 && !now.what.is_empty() && now.percent <= 100, "{now:?}");
        if step == "publish-rename-record" {
            assert_eq!((res?.generation, now.step), (had as u64 + 2, 5));
        } else {
            let e = res.expect_err("a stopped upgrade");
            assert!(matches!(&e, magpiedb::Error::Io(io) if io.kind() == std::io::ErrorKind::Interrupted), "{step}: {e}");
            assert!(e.to_string().contains("was stopped in step") && e.to_string().contains("as it was before"), "{step}: {e}");
            assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "{step}: the store after a stop");
        }
        assert_eq!(answers_of(&dir)?, want, "{step}");
    }
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// An upgrade that runs by itself and never comes to its end (a kill each time: a limit on the time of a start, no
/// memory) does not start again for ever: after three starts the call says so, names the command and changes
/// nothing. A stop and an error after the work began count, what the first step refuses does not, an upgrade by a
/// person always runs, and its end clears the count.
#[test]
fn an_upgrade_by_itself_that_never_ends_is_not_started_for_ever() -> Result<()> {
    let root = fresh("starts with a space");
    let dir = root.join("my store");
    small(&dir, 0, 6)?;
    let want = answers_of(&dir)?;
    let starts = dir.join(".magpie-upgrade-starts.json");
    let fails_at = |step: u64| {
        testing::UPGRADE_FAIL_AT.set(step);
        let e = rebuild_auto(&dir, &UpgradeProgress::new()).expect_err("a failed step").to_string();
        testing::UPGRADE_FAIL_AT.set(0);
        assert!(e.contains("UPGRADE_FAIL_AT"), "{e}");
    };
    // What the first step refuses is for a person to fix, and cost no work: it does not count.
    for _ in 0..4 {
        fails_at(1);
        assert!(!starts.exists());
    }
    let stop = UpgradeProgress::new();
    stop.stop();
    assert!(rebuild_auto(&dir, &stop).is_err() && starts.exists(), "a stop counts");
    stopped("rebuild-auto", &dir, "3"); // a kill counts
    fails_at(1);
    fails_at(4); // an error after the work began counts
    let before = files(&dir);
    let e = rebuild_auto(&dir, &UpgradeProgress::new()).expect_err("the fourth start").to_string();
    assert!(e.contains("was started 3 times") && e.contains(&format!("`magpie-server upgrade --dir '{}'`", dir.display())) && e.contains(".magpie-upgrade-starts.json"), "{e}");
    let mut left = files(&dir);
    left.remove(Path::new(".magpie-writer.lock"));
    // (The folder that the last kill left is gone: every call under the lock removes it first.)
    assert!(left.iter().all(|(p, b)| before.get(p) == Some(b)), "the refused start changed the store");
    assert_eq!(answers_of(&dir)?, want);
    // A person runs it: it ends, and the count is gone.
    rebuild_same(&dir, &opts())?;
    assert!(!starts.exists(), "the count after an upgrade that ended");
    finalize(&dir)?;
    rebuild_auto(&dir, &UpgradeProgress::new())?;
    assert_eq!(answers_of(&dir)?, want);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// Point 2 of the last review: an upgrade with no old copy that stops between its publish and the removal of the old
/// files left them until a finalize by hand, when the next open did not say `Upgrade::Auto` (a server opens the
/// stores of its tenants with `Never`). Every open for writing removes them now. An old copy that a person keeps
/// stays.
#[test]
fn any_writer_open_removes_the_old_files_of_an_upgrade_with_no_old_copy() -> Result<()> {
    let root = fresh("finish");
    let source = root.join("store");
    small(&source, 0, 9)?;
    let want = answers_of(&source)?;
    for step in RENAME..RENAME + 4 {
        let dir = root.join(format!("at-{step}"));
        copy_dir(&source, &dir);
        stopped("rebuild-auto", &dir, &step.to_string());
        let new_gen = gens(&dir).pop().unwrap();
        assert_eq!(answers_of(&dir)?, want, "step {step}: a read-only open");
        let st = Store::open(&dir, opts())?; // `Upgrade::Never`, the default
        assert_eq!(answers(&st)?, want, "step {step}");
        st.close()?;
        assert!(old_files(&dir, &new_gen).is_empty(), "step {step}: the old files after a writer open: {:?}", old_files(&dir, &new_gen).keys().collect::<Vec<_>>());
    }
    let kept = root.join("kept");
    copy_dir(&source, &kept);
    rebuild_same(&kept, &opts())?;
    Store::open(&kept, opts())?.close()?;
    assert!(!old_files(&kept, &gens(&kept).pop().unwrap()).is_empty(), "the old copy that a person keeps");
    undo(&kept, false)?;
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// Point 7: the counts of a read-only store cannot fail, so a store that moved to other files since would give its old
/// numbers with no word. `check_live` says so, and both packages ask it first.
#[test]
fn a_reader_of_a_moved_store_can_ask_before_it_counts() -> Result<()> {
    let dir = fresh("counts");
    small(&dir, 0, 6)?;
    let reader = Store::open(&dir, read_only())?;
    reader.check_live()?;
    let had = reader.span_count();
    rebuild_same(&dir, &opts())?;
    let st = Store::open(&dir, opts())?;
    st.write(trace(40))?;
    st.commit()?;
    st.check_live()?; // a writer is always in its own files
    assert_eq!((reader.span_count(), st.span_count()), (had, had + 3), "the counts of the two");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let e = loop {
        match reader.check_live() {
            Err(e) => break e.to_string(),
            Ok(()) => assert!(std::time::Instant::now() < until, "the reader does not say that its store moved"),
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(e.contains("moved to another generation: open it again"), "{e}");
    st.close()?;
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// Point 10: after a finalize that stopped in the middle, the old copy is there and is no store any more: an undo
/// refuses. Nothing may say "go back with undo" then: not `check`, not the refusal of the next upgrade.
#[test]
fn after_a_finalize_that_stopped_nothing_offers_an_undo() -> Result<()> {
    let dir = fresh("half-finalized");
    small(&dir, 0, 9)?;
    rebuild_same(&dir, &opts())?;
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert!(c.old_copy_bytes > 0 && c.can_undo, "{c:?}");
    let e = rebuild_same(&dir, &opts()).expect_err("an old copy").to_string();
    assert!(e.contains("--finalize") && e.contains("--undo"), "{e}");
    stopped("finalize", &dir, "1");
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert!(c.old_copy_bytes > 0 && !c.can_undo, "{c:?}");
    let e = rebuild_same(&dir, &opts()).expect_err("an old copy").to_string();
    assert!(e.contains("--finalize") && !e.contains("--undo"), "{e}");
    assert!(undo(&dir, false).is_err());
    finalize(&dir)?;
    let c = magpiedb::upgrade::check(&dir, &opts())?;
    assert!(c.old_copy_bytes == 0 && !c.can_undo, "{c:?}");
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// Point 11: a step that changes what a query means writes the tail of the log again, with a record that does nothing
/// in the place of a delete. A sink that lacked that delete got the changed record from the NEW generation, before the
/// publish: a stop there left the source, whose log has the delete, and a copy with another record under its number.
/// Such a sink is refused now, before a byte is written. After an open with the sink the upgrade runs.
#[test]
fn a_step_that_changes_queries_never_gives_the_sink_a_changed_record() -> Result<()> {
    let root = fresh("sink-changed");
    let (store, copy) = (root.join("store"), root.join("copy"));
    small(&store, 0, 6)?;
    let with_sink = || Options { log_sink: Some(CopySink::on(&copy) as std::sync::Arc<dyn magpiedb::LogSink>), ..opts() };
    Store::open(&store, with_sink())?.close()?;
    // A delete that matches nothing and a write, in the log and in no commit, made without the sink; then a kill.
    let crash = root.join("crash");
    copy_dir(&store, &crash);
    stopped("tail-no-sink", &crash, "-");
    let has = |dir: &Path| log_records(dir).into_iter().map(|(n, b)| (n, String::from_utf8_lossy(&b[16..]).into_owned())).collect::<Vec<_>>();
    let log = has(&live_of(&crash).join("wal"));
    assert!(log.iter().any(|(_, r)| r.contains("nobody-at-all")), "the test is wrong: no delete in the tail: {log:?}");
    let (before, copy_before) = (files(&crash), files(&copy));
    testing::QUERIES_CHANGE.set(true);
    testing::UPGRADE_FAIL_AT.set(7); // the first step after `recover`
    let res = rebuild_same(&crash, &with_sink());
    testing::UPGRADE_FAIL_AT.set(0);
    let e = res.expect_err("an upgrade with a sink that lacks the tail").to_string();
    assert_eq!(files(&copy), copy_before, "the sink got records of a generation that never was the store: {:?}", has(&copy));
    assert!(e.contains("the sink must have all of the old one first") && e.contains("Open the store once with the sink"), "{e}");
    assert_eq!(changes(&before, &files(&crash)), Vec::<String>::new());
    testing::QUERIES_CHANGE.set(false);
    Store::open(&crash, with_sink())?.close()?;
    testing::QUERIES_CHANGE.set(true);
    let res = rebuild_same(&crash, &with_sink());
    testing::QUERIES_CHANGE.set(false);
    res?;
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}
