//! D322: a delete of traces whose query is refused (the word limit of `contains` and `prefix`, contains.rs) is an
//! answer of the delete, never a failure of the store. The store takes writes after it and opens again, and no later
//! open applies a delete that a caller was told is refused (docs/agent-storage.md, "A delete whose query is refused").
//!
//! The first test is the reproduction, ported from `tests/limit.rs` of the branch `t3/gate-5` (there ignored). It and
//! the other tests above the line "the test switch" use the real word limit and the public calls only. Five of them
//! failed on `main` at `40d2831` (`results/d322/on-main-the-tests.txt`, by `results/d322/fail-first.sh`);
//! `no_value_of_a_filter_fails_the_writer` passes on both, as a control (docs/FINDINGS.md, F97).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use magpiedb::*;

mod folder;
use folder::copy_dir;

/// One test of this file at a time: two of them start a child process, and a child gets a copy of every open file
/// of this process, also of the writer lock of a store that another test has open (crates/core/AGENTS.md, "Tests").
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(tag: &str) -> PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-refused-delete-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// The public message of the limit (contains.rs `limit_error`).
const LIMIT: &str = "text: the pieces of a `contains` or `prefix` text match more than 16384 different words in one segment. Make the first or the last piece longer, or search one piece alone";

fn limit() -> String {
    Error::InvalidQuery(LIMIT.into()).to_string()
}

fn sp(trace: &str, id: &str, at: i64, user: &str, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at, s.user_id) = (input.to_string(), output.to_string(), Some(at + 1), Some(user.to_string()));
    s
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// `n` made-up words `<tag><i><end>`, each followed by a space.
fn family(tag: &str, n: usize, end: &str) -> String {
    (0..n).map(|i| format!("{tag}{i}{end} ")).collect()
}

/// A span whose input alone has 17,000 different words that end in `x`, then the word `stop`: in every segment
/// that holds it, the filter of `too_wide` is over the word limit.
fn wide(trace: &str, at: i64) -> Span {
    sp(trace, "s", at, "u", &format!("{}stop", family("k", 17_000, "x")), "bye")
}

/// A delete by a filter of two short pieces: every trace with a span whose text has a word that ends in `x` right
/// before a word that starts with `stop`. It matches the trace of `wide`, when the limit lets the query run.
fn too_wide() -> DeleteTraces {
    DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() })
}

/// The write-log number in the commit payloads of the span index and of the traces index.
fn commit_seqs(d: &Path) -> (u64, u64) {
    let seq = |p: PathBuf| {
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        let payload: serde_json::Value = serde_json::from_str(m["payload"].as_str().expect("a commit")).unwrap();
        payload["wal_seq"].as_u64().unwrap()
    };
    (seq(magpiedb::testing::live(&d).join("meta.json")), seq(magpiedb::testing::live(&d).join("traces").join("meta.json")))
}

/// The files of `wal/` with their bytes.
fn log_files(d: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> =
        std::fs::read_dir(magpiedb::testing::live(&d).join("wal")).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap())).collect();
    out.sort();
    out
}

/// The numbers of the whole records in `wal/`.
fn log_records(d: &Path) -> Vec<u64> {
    let mut seqs = Vec::new();
    for (name, b) in log_files(d) {
        if !name.ends_with(".log") {
            continue;
        }
        let mut at = 0;
        while at + 16 <= b.len() {
            let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            seqs.push(u64::from_le_bytes(b[at + 8..at + 16].try_into().unwrap()));
            at += 16 + len;
        }
    }
    seqs.sort_unstable();
    seqs
}

/// A copy of the folder of an open store, as a stop of the process right now leaves it, checked: both indexes at
/// one commit, and no record of the log beyond that commit. Returns the copy and the number of its commit.
fn stopped_now(d: &Path, tag: &str) -> (PathBuf, u64) {
    let copy = dir(tag);
    copy_dir(d, &copy);
    let _ = std::fs::remove_file(copy.join(".magpie-writer.lock"));
    let (spans, traces) = commit_seqs(&copy);
    assert_eq!(spans, traces, "{tag}: both indexes at one commit");
    let records = log_records(&copy);
    assert!(records.iter().all(|s| *s <= spans), "{tag}: records {records:?} are beyond the commit {spans}: a later open applies them again");
    (copy, spans)
}

fn ids(st: &Store) -> Result<Vec<String>> {
    let mut ids: Vec<String> = st.find_traces(&TraceQuery { limit: 100, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort();
    Ok(ids)
}

/// The reproduction of D322. A delete by filter was put in the write log BEFORE the writer ran its query. A query
/// that is refused for the word limit then failed the writer (no write was taken after it), and the next open
/// applied the record again and was refused by the same error: the store did not open. Pieces off too.
#[test]
fn a_refused_delete_by_filter_leaves_a_store_that_opens() -> Result<()> {
    let _one = one();
    let d = dir("refused-delete");
    let opts = Options { pieces: false, durability: Durability::Disk, ..manual() };
    let st = Store::open(&d, opts.clone())?;
    st.write(vec![sp("t", "s", 1_000, "u", &format!("{}stop", family("k", 17_000, "x")), "bye")])?;
    st.commit()?;
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() });
    assert!(matches!(st.delete_traces(&gone), Err(Error::InvalidQuery(_))));
    let after = st.write(vec![sp("t2", "s", 2_000, "u", "hello", "bye")]).and_then(|_| st.commit());
    let _ = st.close();
    let reopened = Store::open(&d, opts).map(|st| st.span_count());
    std::fs::remove_dir_all(&d)?;
    assert!(after.is_ok() && reopened.is_ok(), "a write after the refused delete: {after:?}; the open after it: {reopened:?}");
    Ok(())
}

/// A refusal at the call: the last commit already has the segment that is over the limit. The error reaches the
/// caller, NOTHING goes into the write log and no commit is made, and the store is as it was: it takes a write, a
/// commit and a reopen. (On `main` the record was written, and the writer failed.)
#[test]
fn a_filter_refused_at_the_call_puts_nothing_in_the_log() -> Result<()> {
    let _one = one();
    for (durability, pieces) in [(Durability::Disk, false), (Durability::Os, false), (Durability::Disk, true)] {
        let ctx = format!("{durability:?}, pieces {pieces}");
        let d = dir("at-the-call");
        let opts = Options { pieces, durability, ..manual() };
        let st = Store::open(&d, opts.clone())?;
        st.write(vec![wide("t", 1_000)])?;
        st.commit()?;
        assert_eq!(st.count(&text(Text::contains("x stop"))).map_err(|e| e.to_string()), Err(limit()), "{ctx}: a query with the text of the filter");
        let before = (log_files(&d), commit_seqs(&d));
        let got = st.delete_traces(&too_wide());
        assert_eq!(got.map_err(|e| e.to_string()), Err(limit()), "{ctx}");
        let after = (log_files(&d), commit_seqs(&d));
        let sizes = |files: &[(String, Vec<u8>)]| files.iter().map(|f| (f.0.clone(), f.1.len())).collect::<Vec<_>>();
        assert!(before == after, "{ctx}: the refused call changed the write log or made a commit: commits {:?} -> {:?}, log files {:?} -> {:?}", before.1, after.1, sizes(&before.0), sizes(&after.0));
        st.write(vec![sp("t2", "s", 2_000, "u", "hello", "bye")])?;
        st.commit()?;
        assert_eq!((st.span_count(), ids(&st)?), (2, vec!["t".to_string(), "t2".to_string()]), "{ctx}");
        st.close()?;
        let st = Store::open(&d, opts)?;
        assert_eq!((st.span_count(), ids(&st)?), (2, vec!["t".to_string(), "t2".to_string()]), "{ctx}: after a reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A filter that passes at the call and is refused at its turn: the span that puts a segment over the limit is
/// accepted and not yet in a commit when the delete is called, so the check at the call does not see it, and the
/// delete commits it first. The error reaches the caller. The delete changed nothing, the write before it is
/// committed, and a commit holds the number of the record when the call returns: a copy of the folder made right
/// then has nothing to apply again. The store takes writes after it, closes clean and opens again. With a log on
/// disk, a log in the page cache, and no log.
#[test]
fn a_delete_refused_at_its_turn_is_an_answer_and_is_behind_a_commit() -> Result<()> {
    let _one = one();
    for (durability, pieces) in [(Durability::Disk, false), (Durability::Os, false), (Durability::None, false), (Durability::Disk, true)] {
        let ctx = format!("{durability:?}, pieces {pieces}");
        let d = dir("at-its-turn");
        let opts = Options { pieces, durability, ..manual() };
        let st = Store::open(&d, opts.clone())?;
        st.write(vec![sp("keep", "s", 500, "u", "hello", "bye")])?;
        st.commit()?;
        let first = commit_seqs(&d).0;
        st.write(vec![wide("t", 1_000)])?; // accepted, in no commit: the last commit is under the limit
        let got = st.delete_traces(&too_wide());
        assert_eq!(got.map_err(|e| e.to_string()), Err(limit()), "{ctx}");
        let (copy, seq) = stopped_now(&d, "at-its-turn-copy");
        // Three records since the first commit: the span, the delete and its outcome (ANU-149; with no log, no
        // outcome). The commit holds the number of the outcome: it came right after the delete.
        let records = if durability == Durability::None { 2 } else { 3 };
        assert_eq!(seq, first + records, "{ctx}: the delete did not reach the writer, or its record is not committed past");
        assert_eq!((st.span_count(), ids(&st)?), (2, vec!["keep".to_string(), "t".to_string()]), "{ctx}: the refused delete changed something");
        st.write(vec![sp("t2", "s", 2_000, "u", "hello", "bye")])?;
        st.commit()?;
        assert_eq!(st.span_count(), 3, "{ctx}");
        st.close().unwrap_or_else(|e| panic!("{ctx}: the store failed: {e}"));
        let c = Store::open(&copy, opts.clone())?;
        assert_eq!((c.span_count(), ids(&c)?), (2, vec!["keep".to_string(), "t".to_string()]), "{ctx}: the copy");
        c.close()?;
        let st = Store::open(&d, opts)?;
        assert_eq!((st.span_count(), ids(&st)?), (3, vec!["keep".to_string(), "t".to_string(), "t2".to_string()]), "{ctx}: after a reopen");
        st.close()?;
        std::fs::remove_dir_all(&copy)?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Sets `release` on every way out: a writer thread that waits keeps its store from closing.
struct LetGo(Arc<testing::Hold>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.release.store(true, Relaxed);
    }
}

fn wait_for(hold: &testing::Hold, what: &str) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !hold.waiting.load(Relaxed) {
        assert!(std::time::Instant::now() < until, "{what}: the writer thread did not come to its commit");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// What an open must find after a stop between the record of the delete and its turn (the two tests below): the log
/// holds the wide span, then the delete, then one more span. The open applies the three in order. The delete is
/// refused there, at its turn (the span before it is committed first, and its segment is over the limit): the open
/// must pass, nothing is deleted, and the span AFTER the delete is applied too. And a second open has nothing left.
fn opens_with_everything(d: &Path, opts: &Options, ctx: &str) -> Result<()> {
    for open in 0..2 {
        let st = Store::open(d, opts.clone()).unwrap_or_else(|e| panic!("{ctx}: open {open} failed: {e}"));
        assert_eq!((st.span_count(), ids(&st)?), (2, vec!["later".to_string(), "t".to_string()]), "{ctx}: open {open}");
        assert_eq!(st.count(&text(Text::words("hello")))?, 1, "{ctx}: open {open}");
        st.write(vec![sp(&format!("more{open}"), "s", 3_000, "u", "again", "bye")])?;
        st.commit()?;
        assert_eq!(st.delete_trace(&format!("more{open}")).and_then(|_| st.commit()).map(|_| st.span_count())?, 2, "{ctx}: open {open}");
        st.close()?;
        let (spans, traces) = commit_seqs(d);
        assert!(spans == traces && log_records(d).iter().all(|s| *s <= spans), "{ctx}: open {open} left records beyond its commit");
    }
    Ok(())
}

/// A stop between the log and the turn, and a delete that is refused when the open applies it again. The writer
/// thread is held at the commit of the writes before the delete: the record of the delete is in the log, and nothing
/// of it is done. A copy of the folder at that moment is the store that a stop leaves. (On `main` the copy did not
/// open: the replay stopped by the error of the limit.) The first run then goes on and gives its caller the error.
#[test]
fn a_delete_in_the_log_that_is_refused_when_it_is_applied_again() -> Result<()> {
    let _one = one();
    for (durability, pieces) in [(Durability::Disk, false), (Durability::Os, false), (Durability::Disk, true)] {
        let ctx = format!("{durability:?}, pieces {pieces}");
        let (d, copy) = (dir("in-the-log"), dir("in-the-log-copy"));
        let opts = Options { pieces, durability, ..manual() };
        let hold = Arc::new(testing::Hold::default());
        let _let_go = LetGo(hold.clone());
        testing::HOLD.set(Some((1, hold.clone())));
        let st = Store::open(&d, opts.clone())?;
        st.write(vec![wide("t", 1_000)])?;
        let got = std::thread::scope(|s| -> Result<_> {
            let _let_go = LetGo(hold.clone()); // before the scope waits for the call
            let call = s.spawn(|| st.delete_traces(&too_wide()));
            wait_for(&hold, &ctx);
            st.write(vec![sp("later", "s", 2_000, "u", "hello", "bye")])?; // behind the delete in the log
            copy_dir(&d, &copy);
            hold.release.store(true, Relaxed);
            Ok(call.join().expect("the call"))
        })?;
        assert_eq!(got.map_err(|e| e.to_string()), Err(limit()), "{ctx}: the first run");
        let _ = std::fs::remove_file(copy.join(".magpie-writer.lock"));
        let records = log_records(&copy);
        assert!(records.len() == 3 && records[0] > commit_seqs(&copy).0, "{ctx}: the copy must hold the three records in its tail: {records:?}, commit {:?}", commit_seqs(&copy));
        opens_with_everything(&copy, &opts, &format!("{ctx}, the copy"))?;
        st.commit()?;
        assert_eq!((st.span_count(), ids(&st)?), (2, vec!["later".to_string(), "t".to_string()]), "{ctx}: the first run");
        st.close()?;
        std::fs::remove_dir_all(&copy)?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The child half of `a_process_killed_between_the_log_and_the_turn_opens_again`. Does nothing unless that test
/// started it.
#[test]
fn killed_between_the_log_and_the_turn_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_REFUSED_CHILD_DIR") else { return Ok(()) };
    testing::CUT_ALL.set(true); // as `dir`
    let durability = if std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() == Ok("os") { Durability::Os } else { Durability::Disk };
    let hold = Arc::new(testing::Hold::default());
    testing::HOLD.set(Some((1, hold.clone())));
    let st = Store::open(&d, Options { pieces: false, durability, ..manual() })?;
    st.write(vec![wide("t", 1_000)])?;
    std::thread::scope(|s| -> Result<()> {
        s.spawn(|| st.delete_traces(&too_wide()));
        wait_for(&hold, "the child");
        st.write(vec![sp("later", "s", 2_000, "u", "hello", "bye")])?;
        std::process::abort();
    })
}

/// The same stop with a real end of the process: a child writes the wide span, calls the delete, and is ended
/// (an abort) while its writer thread waits before the turn of the delete. The store must open.
#[test]
fn a_process_killed_between_the_log_and_the_turn_opens_again() -> Result<()> {
    let _one = one();
    for durability in ["disk", "os"] {
        let d = dir(&format!("killed-{durability}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["killed_between_the_log_and_the_turn_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_REFUSED_CHILD_DIR", &d)
            .env("MAGPIE_CHILD_DURABILITY", durability)
            .output()?;
        assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        let records = log_records(&d);
        assert!(records.len() == 3 && records[0] > commit_seqs(&d).0, "{durability}: the child must leave the three records in the tail: {records:?}, commit {:?}; its output: {}", commit_seqs(&d), String::from_utf8_lossy(&out.stderr));
        let opts = Options { pieces: false, durability: if durability == "os" { Durability::Os } else { Durability::Disk }, ..manual() };
        opens_with_everything(&d, &opts, &format!("{durability}, after the kill"))?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Every answer of a delete by a filter that a caller can make is `Ok` or an `InvalidQuery`, and the store takes a
/// write after it: no value of a filter makes an error of another kind when its query RUNS (such an error is a
/// failure of the writer, and at an open it would stop the replay). Values at the ends of their types, empty
/// values, ranges with the ends the wrong way round, numbers that are not numbers.
#[test]
fn no_value_of_a_filter_fails_the_writer() -> Result<()> {
    let _one = one();
    let d = dir("values");
    let opts = Options { durability: Durability::Disk, ..manual() };
    let st = Store::open(&d, opts.clone())?;
    // Two segments of spans and of summaries, with scores, attributes and an error text: every kind of query has
    // documents to run on.
    for k in 0..2i64 {
        let mut a = sp(&format!("a{k}"), "r", 1_000 + k, "ann", "refund policy denied", "ok then");
        (a.attributes, a.error, a.session_id) = (Some(serde_json::json!({"k": {"n": 1, "s": "v", "b": true}})), Some("boom failed".into()), Some("s1".into()));
        st.write(vec![a, sp(&format!("b{k}"), "r", 2_000 + k, "bob", "hello there", "bye")])?;
        st.write_scores(vec![Score::new(format!("a{k}"), "quality", 0.5, 3_000 + k)])?;
        st.commit()?;
    }
    let span = |f: Filter| TraceFilter { any_span: vec![f], ..Default::default() };
    let score = |s: ScoreFilter| TraceFilter { any_score: vec![s], ..Default::default() };
    let attr = |path: &str, v: serde_json::Value| span(Filter { attributes: vec![(path.to_string(), v)], ..Default::default() });
    let range = |min, max| Some(NumRange { min, max });
    let long_word = "w".repeat(300);
    let filters: Vec<(&str, TraceFilter)> = vec![
        ("score min NaN", score(ScoreFilter { name: "quality".into(), min: Some(f64::NAN), ..Default::default() })),
        ("score max NaN", score(ScoreFilter { name: "quality".into(), max: Some(f64::NAN), ..Default::default() })),
        ("score both NaN", score(ScoreFilter { name: "quality".into(), min: Some(f64::NAN), max: Some(f64::NAN), ..Default::default() })),
        ("score infinite", score(ScoreFilter { name: "quality".into(), min: Some(f64::NEG_INFINITY), max: Some(f64::INFINITY), ..Default::default() })),
        ("score min above max", score(ScoreFilter { name: "quality".into(), min: Some(2.0), max: Some(-2.0), ..Default::default() })),
        ("score -0.0", score(ScoreFilter { name: "quality".into(), min: Some(-0.0), max: Some(-0.0), ..Default::default() })),
        ("score with no name", score(ScoreFilter::default())),
        ("score times at the ends", score(ScoreFilter { name: "quality".into(), from: Some(i64::MIN), to: Some(i64::MAX), ..Default::default() })),
        ("score from above to", score(ScoreFilter { name: "quality".into(), from: Some(i64::MAX), to: Some(i64::MIN), ..Default::default() })),
        ("times at the ends", TraceFilter { from: Some(i64::MIN), to: Some(i64::MAX), not: Some(Box::new(TraceFilter { from: Some(i64::MIN), ..Default::default() })), ..Default::default() }),
        ("from above to", TraceFilter { from: Some(i64::MAX), to: Some(i64::MIN), ..Default::default() }),
        ("span times at the ends", span(Filter { from: Some(i64::MAX), to: Some(i64::MIN), ..Default::default() })),
        ("totals at the ends", TraceFilter { span_count: range(Some(u64::MAX), Some(0)), error_count: range(Some(0), Some(u64::MAX)), total_tokens: range(None, None), cost_nanos: range(Some(u64::MAX), None), duration_ms: range(None, Some(u64::MAX)), ..Default::default() }),
        ("empty ids", TraceFilter { trace_id: Some(String::new()), user_id: Some(String::new()), session_id: Some(String::new()), name: Some(String::new()), tag: Some(String::new()), service: Some(String::new()), environment: Some(String::new()), ..Default::default() }),
        ("empty ids of a span", span(Filter { trace_id: Some(String::new()), kind: Some(String::new()), model: Some(String::new()), user_id: Some(String::new()), tag: Some(String::new()), ..Default::default() })),
        ("a text of signs", span(text(Text::words("!!! --- ...")))),
        ("an empty text", span(text(Text::contains("")))),
        ("a word too long to index", span(text(Text::phrase(format!("refund {long_word} denied"))))),
        ("only a word too long to index", span(text(Text::prefix(long_word.clone())))),
        ("one letter inside a word", span(text(Text::contains("e")))),
        ("two letters, two pieces", span(text(Text::contains("d p")))),
        ("a prefix of Han", span(text(Text::prefix("日本")))),
        ("an error text", span(Filter { error_text: Some(Text::contains("oo fa")), ..Default::default() })),
        ("a NUL in a text", span(text(Text::words("a\u{0}b")))),
        ("attribute: an empty path", attr("", serde_json::json!("v"))),
        ("attribute: dots only", attr("...", serde_json::json!(1))),
        ("attribute: the largest number", attr("k.n", serde_json::json!(u64::MAX))),
        ("attribute: the least number", attr("k.n", serde_json::json!(i64::MIN))),
        ("attribute: a float", attr("k.n", serde_json::json!(1.0e308))),
        ("attribute: a bool", attr("k.b", serde_json::json!(true))),
        ("attribute: an empty text", attr("k.s", serde_json::json!(""))),
        ("attribute: a list", attr("k", serde_json::json!([1, 2]))),
        ("attribute: an object", attr("k", serde_json::json!({"n": 1}))),
        ("attribute: null", attr("k", serde_json::Value::Null)),
        ("or of nothing", TraceFilter { or: Some(vec![]), ..Default::default() }),
        ("not of or of nothing", TraceFilter { not: Some(Box::new(TraceFilter { or: Some(vec![]), ..Default::default() })), user_id: Some("nobody".into()), ..Default::default() }),
        ("a root with a text", TraceFilter { root: Some(text(Text::contains("fund pol"))), has_error: Some(false), user_id: Some("nobody".into()), ..Default::default() }),
        ("a span tree", span(Filter { or: Some(vec![]), not: Some(Box::new(Filter { root_only: true, ..Default::default() })), and: vec![Filter::default()], ..Default::default() })),
    ];
    let mut answers = [0usize; 2];
    for (i, (name, tf)) in filters.into_iter().enumerate() {
        // With the id of a trace that is not there: every query of the filter is built and run, and no trace goes,
        // so the next filter has the same documents.
        let tf = TraceFilter { trace_id: Some("no-such-trace".into()), and: vec![tf], ..Default::default() };
        let got = st.delete_traces(&DeleteTraces::Filter(tf));
        match &got {
            Ok(report) => {
                assert_eq!(report.traces_deleted, 0, "{name}");
                answers[0] += 1;
            }
            Err(Error::InvalidQuery(_)) => answers[1] += 1,
            Err(e) => panic!("{name}: the delete gave an error that is not of the query: {e:?}"),
        }
        st.write(vec![sp(&format!("after{i}"), "r", 5_000 + i as i64, "carl", "still here", "yes")]).unwrap_or_else(|e| panic!("{name}: the store takes no write after it ({got:?}): {e}"));
    }
    assert!(answers[0] >= 10 && answers[1] >= 5, "the list must have filters of both answers: {answers:?} (ok, refused)");
    st.commit()?;
    st.close()?;
    Store::open(&d, opts)?.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Not a test: makes the store that `main` at `40d2831` left after the bug, for the test below. Run it WITH THE
/// BUILD OF THAT COMMIT (`results/d322/fail-first.sh` does): `REFUSED_DELETE_MAKE=<a new folder> cargo test --release
/// -p magpiedb --test refused_delete leave_the_store_of_the_bug -- --ignored`. There the delete is written to the
/// log, its query is refused, and the writer fails: the record stays in the tail. (This build refuses the delete at
/// the call: it leaves no record, and the test below says so.)
#[test]
#[ignore]
fn leave_the_store_of_the_bug() -> Result<()> {
    let d = PathBuf::from(std::env::var("REFUSED_DELETE_MAKE").expect("REFUSED_DELETE_MAKE=<a new folder>"));
    let st = Store::open(&d, Options { pieces: false, durability: Durability::Disk, ..manual() })?;
    st.write(vec![wide("t", 1_000)])?;
    st.commit()?;
    let got = st.delete_traces(&too_wide());
    let closed = st.close();
    println!("the delete: {got:?}; the close: {closed:?}; commits {:?}, records in the log {:?}", commit_seqs(&d), log_records(&d));
    Ok(())
}

/// Not a test of this build alone: `REFUSED_DELETE_STORE=<a copy of a store folder that another build left with a
/// delete by filter in the tail of its log whose query is refused> cargo test --release -p magpiedb --test
/// refused_delete a_store_of_another_build_with_such_a_record_opens -- --ignored --nocapture`. The store must open,
/// with every span, and take a write. F97 has the run on a store that `main` at `40d2831` wrote and could not open.
#[test]
#[ignore]
fn a_store_of_another_build_with_such_a_record_opens() -> Result<()> {
    let d = PathBuf::from(std::env::var("REFUSED_DELETE_STORE").expect("REFUSED_DELETE_STORE=<store folder>"));
    let opts = Options { pieces: false, durability: Durability::Disk, ..manual() };
    let (before, tail) = (commit_seqs(&d), log_records(&d));
    let st = Store::open(&d, opts.clone())?;
    println!("commits before the open {before:?}, records in the log {tail:?}; after the open: {} spans, traces {:?}, commits {:?}", st.span_count(), ids(&st)?, commit_seqs(&d));
    assert!(tail.iter().any(|s| *s > before.0), "the store has no record in its tail: nothing was applied again");
    assert_eq!(st.count(&text(Text::contains("x stop"))).map_err(|e| e.to_string()), Err(limit()), "the store has no segment over the limit");
    assert!(ids(&st)?.contains(&"t".to_string()), "the trace of the refused delete is gone");
    st.write(vec![sp("after", "s", 9_000, "u", "hello", "bye")])?;
    st.commit()?;
    st.close()?;
    Store::open(&d, opts)?.close()
}

// ------------------------------------------------------------ a restore from a copy of the log (ANU-149)
//
// A log sink (`Options::log_sink`) gets the record of a delete before the writer knows its outcome. A restore runs
// the log of the copy on the segments of ITS replay, and the word limit depends on the segments: so the record alone
// can give the other outcome (the review of ANU-77, section 5). Both directions, with the real limit.

/// A log sink that keeps every record in memory (its bytes, in order).
#[derive(Default)]
struct CopyLog(std::sync::Mutex<Vec<Vec<u8>>>);

impl LogSink for CopyLog {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(match self.0.lock().unwrap().len() {
            0 => SinkHolds::Nothing,
            n => SinkHolds::UpTo(n as u64),
        })
    }
    fn keep(&self, _: u64, _: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let mut copy = self.0.lock().unwrap();
        for r in records.iter() {
            assert_eq!(r.seq(), copy.len() as u64 + 1, "the sink got a record out of order");
            copy.push(r.blocks().flatten().copied().collect());
        }
        Ok(())
    }
}

impl CopyLog {
    /// "Get the writes back" (docs/guide/log-sink.md): the records of the copy as the log files of the store `d` (a
    /// backup), then the open of a restore.
    fn restore(&self, d: &Path, opts: &Options) -> Result<Store> {
        let wal = testing::live(d).join("wal");
        std::fs::create_dir_all(&wal)?;
        for (n, bytes) in self.0.lock().unwrap().iter().enumerate() {
            std::fs::write(wal.join(format!("{:020}.log", n + 1)), bytes)?;
        }
        Store::open(d, Options { strict_log: true, ..opts.clone() })
    }
}

/// The options of a store whose commits come only from the size of what waits (`max_queued_bytes`) and from the
/// calls: so the segments of a replay follow the queue, not the commits of the first run.
fn by_size(queue: usize, pieces: bool) -> Options {
    Options { durability: Durability::Os, max_queued_bytes: queue, pieces, ..manual() }
}

/// A span with 8,500 different words that end in `x`, then `stop`: under the limit of `too_wide` alone, over it
/// with a second one in the same segment.
fn half(trace: &str, at: i64) -> Span {
    sp(trace, "s", at, "u", &format!("{}stop", family(trace, 8_500, "x")), "bye")
}

/// What the store shows: the number of spans, and the traces.
fn shown(st: &Store) -> Result<(u64, Vec<String>)> {
    Ok((st.span_count(), ids(st)?))
}

/// Refused, then run. The store gets the two halves with no commit between them, so the commit before the delete
/// puts both in one segment, and the delete is refused at its turn. A restore from the backup made before them and
/// the copy of the log: its replay commits by size after `a` (the long span before it fills the queue), so `a` and
/// `b` are in two segments, and the same record passes there. It must not: the caller was told the traces stay.
/// With a queue of 1 MiB the replay puts all three in one segment, and the record is refused again (the control).
#[test]
fn a_restore_does_not_run_a_delete_that_the_store_refused() -> Result<()> {
    let _one = one();
    for pieces in [false, true] {
        let ctx = format!("pieces {pieces}");
        const QUEUE: usize = 150 << 10;
        let (d, big, same) = (dir("restore-refused"), dir("restore-refused-big"), dir("restore-refused-same"));
        let sink = Arc::new(CopyLog::default());
        let st = Store::open(&d, Options { log_sink: Some(sink.clone()), ..by_size(QUEUE, pieces) })?;
        assert_eq!(st.backup(&big)?.wal_seq, 0, "{ctx}");
        assert_eq!(st.backup(&same)?.wal_seq, 0, "{ctx}");
        st.write(vec![sp("lead", "s", 500, "u", &"lead ".repeat(21_000), "bye")])?;
        st.commit()?;
        st.write(vec![half("a", 1_000)])?;
        st.write(vec![half("b", 2_000)])?;
        assert_eq!(st.delete_traces(&too_wide()).map_err(|e| e.to_string()), Err(limit()), "{ctx}: the store must refuse the delete at its turn");
        let want = shown(&st)?;
        assert_eq!(want.0, 3, "{ctx}");
        st.close()?;
        for (restore, queue) in [(&same, QUEUE), (&big, 1 << 20)] {
            let r = sink.restore(restore, &by_size(queue, pieces))?;
            let got = shown(&r)?;
            r.close()?;
            assert_eq!(got, want, "{ctx}, a restore with a queue of {queue} bytes: the store refused the delete, and the restore ran it");
        }
        for f in [&d, &big, &same] {
            std::fs::remove_dir_all(f)?;
        }
    }
    Ok(())
}

/// Run, then refused. The store commits after `a`, so the two halves are in two segments when the delete comes, and
/// it deletes both. A restore from the backup and the copy of the log: its replay commits only at the delete (the
/// queue of 1 MiB holds both), so the two are in one segment, and the same record is refused there. It must not
/// be: the caller was told the traces are gone.
#[test]
fn a_restore_runs_a_delete_that_the_store_ran() -> Result<()> {
    let _one = one();
    for pieces in [false, true] {
        let ctx = format!("pieces {pieces}");
        let (d, base) = (dir("restore-ran"), dir("restore-ran-base"));
        let sink = Arc::new(CopyLog::default());
        let opts = by_size(1 << 20, pieces);
        let st = Store::open(&d, Options { log_sink: Some(sink.clone()), ..opts.clone() })?;
        assert_eq!(st.backup(&base)?.wal_seq, 0, "{ctx}");
        st.write(vec![sp("keep", "s", 500, "u", "hello", "bye")])?;
        st.write(vec![half("a", 1_000)])?;
        st.commit()?;
        st.write(vec![half("b", 2_000)])?;
        let report = st.delete_traces(&too_wide()).unwrap_or_else(|e| panic!("{ctx}: the store must run the delete: {e}"));
        assert_eq!(report.traces_deleted, 2, "{ctx}");
        let want = shown(&st)?;
        assert_eq!(want, (1, vec!["keep".to_string()]), "{ctx}");
        st.close()?;
        let r = sink.restore(&base, &opts)?;
        let got = shown(&r)?;
        r.close()?;
        assert_eq!(got, want, "{ctx}: the store ran the delete, and the restore did not");
        for f in [&d, &base] {
            std::fs::remove_dir_all(f)?;
        }
    }
    Ok(())
}

/// The traces of a store, each with the ids of its spans.
fn spans_of(st: &Store) -> Result<Vec<(String, Vec<String>)>> {
    ids(st)?.into_iter().map(|t| Ok((t.clone(), st.get_trace(&t)?.into_iter().map(|s| s.span_id).collect()))).collect()
}

/// The decision of an open (the review of ANU-149). The process stops after the record of a delete and before its
/// outcome: here the writer waits at the commit before the delete (`testing::HOLD`), and the test copies the folder
/// and the log sink there. The open of that copy decides the delete: its replay commits the span before it, so `a`
/// and `b` are in two segments, and the delete runs. Then a new span of trace `a`, and the same delete again: it
/// matches nothing (an answer, and an outcome "ran"). A restore from the first backup and the copy of the log has
/// both halves in one segment. With no outcome of the open in the log, it refused the first delete and then ran
/// the second one with no word limit: the whole trace `a` went, with the new span that the store had accepted.
#[test]
fn a_restore_gives_the_decision_of_an_open() -> Result<()> {
    let _one = one();
    for pieces in [false, true] {
        let ctx = format!("pieces {pieces}");
        let (d, stopped, base) = (dir("open-decides"), dir("open-decides-stopped"), dir("open-decides-base"));
        let opts = Options { durability: Durability::Disk, ..by_size(1 << 20, pieces) };
        let with = |s: &Arc<CopyLog>| Options { log_sink: Some(s.clone()), ..opts.clone() };
        let sink = Arc::new(CopyLog::default());
        let st = Store::open(&d, with(&sink))?;
        assert_eq!(st.backup(&base)?.wal_seq, 0, "{ctx}");
        st.write(vec![half("a", 1_000)])?;
        st.close()?;
        let hold = Arc::new(testing::Hold::default());
        testing::HOLD.set(Some((1, hold.clone())));
        let st = Store::open(&d, with(&sink))?;
        st.write(vec![half("b", 2_000)])?;
        let copy = std::thread::scope(|s| -> Result<CopyLog> {
            let go = LetGo(hold.clone());
            let call = s.spawn(|| st.delete_traces(&too_wide()));
            wait_for(&hold, &ctx);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while sink.0.lock().unwrap().len() < 3 {
                assert!(std::time::Instant::now() < until, "{ctx}: the sink did not get the record of the delete");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert_eq!(commit_seqs(&d), (1, 1), "{ctx}: the writer must wait before the commit of `b`");
            copy_dir(&d, &stopped);
            let copy = CopyLog(std::sync::Mutex::new(sink.0.lock().unwrap().clone()));
            drop(go);
            assert_eq!(call.join().unwrap()?.traces_deleted, 2, "{ctx}: the first store runs the delete");
            Ok(copy)
        })?;
        st.close()?;
        let copy = Arc::new(copy);
        let r = Store::open(&stopped, with(&copy))?;
        assert_eq!(r.span_count(), 0, "{ctx}: the open of the stopped copy runs the delete");
        r.write(vec![sp("a", "fresh", 3_000, "u", "hello again", "bye")])?;
        assert_eq!(r.delete_traces(&too_wide())?.traces_deleted, 0, "{ctx}");
        let want = spans_of(&r)?;
        assert_eq!(want, [("a".to_string(), vec!["fresh".to_string()])], "{ctx}");
        r.close()?;
        let restored = copy.restore(&base, &opts)?;
        let got = spans_of(&restored)?;
        restored.close()?;
        assert_eq!(got, want, "{ctx}: a restore from the first backup and the copy of the log must give the store, with the span that it accepted after the open");
        for f in [&d, &stopped, &base] {
            std::fs::remove_dir_all(f)?;
        }
    }
    Ok(())
}

/// A stop of an open after it appended the outcome of a delete that it decided, and before its commit (the review
/// of ANU-149): the next open must make the same decision. The first run: the search of the delete fails
/// (`testing::fail_deletes`), so its record is in the log with no outcome, as after a stop. Open 1 decides it as
/// refused (`testing::REFUSE_AT_OPEN`) and appends the outcome: the sink has it when the open returns, before the
/// write that comes next. The disk after a stop of open 1 before its commit: the folder of before open 1, with that
/// outcome in its log. Two opens of it with no switch (a replay with no switch runs the delete) keep the trace, as
/// two opens in a row that each stop before their commit would.
#[test]
fn an_open_after_a_stop_gives_the_decision_of_the_open_before() -> Result<()> {
    let _one = one();
    let (d, stopped, again) = (dir("open-stops"), dir("open-stops-stopped"), dir("open-stops-again"));
    let opts = Options { durability: Durability::Disk, ..manual() };
    let sink = Arc::new(CopyLog::default());
    let with = Options { log_sink: Some(sink.clone()), ..opts.clone() };
    let st = Store::open(&d, with.clone())?;
    st.write(vec![sp("a", "s1", 1_000, "ann", "hello", "bye"), sp("b", "s2", 2_000, "bob", "hello", "bye")])?;
    st.commit()?;
    assert_eq!(testing::fail_deletes(&st, 1), 0);
    assert!(st.delete_user("ann").is_err(), "testing::fail_deletes did not fail the delete");
    let _ = st.close(); // the store failed: its close gives that error
    let delete = *log_records(&d).last().expect("the record of the delete");
    assert!(commit_seqs(&d).0 < delete, "the delete must be in the tail of the log");
    copy_dir(&d, &stopped);
    testing::REFUSE_AT_OPEN.set(1);
    let st = Store::open(&d, with.clone())?;
    assert_eq!(testing::REFUSE_AT_OPEN.replace(0), 0, "the open did not decide the delete");
    let outcome = delete + 1;
    assert_eq!(sink.0.lock().unwrap().len() as u64, outcome, "the sink must have the outcome of the open when the open returns");
    st.write(vec![sp("c", "s3", 3_000, "cy", "hello", "bye")])?;
    assert_eq!(sink.0.lock().unwrap().len() as u64, outcome + 1, "the write after the open must come after the outcome");
    st.commit()?;
    assert_eq!(ids(&st)?, ["a", "b", "c"], "the open refused the delete");
    st.close()?;
    let bytes = sink.0.lock().unwrap()[outcome as usize - 1].clone();
    std::fs::write(testing::live(&stopped).join("wal").join(format!("{outcome:020}.log")), bytes)?;
    for i in 0..2 {
        let _ = std::fs::remove_dir_all(&again);
        copy_dir(&stopped, &again);
        let st = Store::open(&again, opts.clone())?;
        assert_eq!(ids(&st)?, ["a", "b"], "open {i} after a stop of the open before: the log says the delete was refused");
        st.close()?;
    }
    for f in [&d, &stopped, &again] {
        std::fs::remove_dir_all(f)?;
    }
    Ok(())
}

/// A number of a delete filter that is not finite (the review of ANU-149). `serde_json` writes infinity and NaN as
/// `null`, and the log record then reads back as "no bound": the first store deleted nothing, and an open or a
/// restore that applies the record deleted the trace and its score. Such a delete is refused at the call, with
/// nothing in the log.
#[test]
fn a_delete_with_a_number_that_is_not_finite_is_refused() -> Result<()> {
    let _one = one();
    for (min, max) in [(Some(f64::INFINITY), None), (None, Some(f64::NEG_INFINITY)), (Some(f64::NAN), None), (None, Some(f64::NAN))] {
        let ctx = format!("min {min:?}, max {max:?}");
        let (d, base) = (dir("not-finite"), dir("not-finite-base"));
        let opts = Options { durability: Durability::Disk, ..manual() };
        let sink = Arc::new(CopyLog::default());
        let st = Store::open(&d, Options { log_sink: Some(sink.clone()), ..opts.clone() })?;
        st.backup(&base)?;
        st.write(vec![sp("a", "s", 1_000, "u", "hello", "bye")])?;
        st.write_scores([Score::new("a", "quality", 0.5, 1_001)])?;
        let what = DeleteTraces::Filter(TraceFilter { any_score: vec![ScoreFilter { name: "quality".into(), min, max, ..Default::default() }], ..Default::default() });
        let records = sink.0.lock().unwrap().len();
        let got = st.delete_traces(&what);
        assert!(matches!(got, Err(Error::InvalidQuery(_))), "{ctx}: the delete must be refused at the call, got {got:?}");
        assert_eq!(sink.0.lock().unwrap().len(), records, "{ctx}: the refused delete has a record in the log");
        st.close()?;
        let r = sink.restore(&base, &opts)?;
        let got = (r.span_count(), r.get_scores("a")?.len());
        r.close()?;
        assert_eq!(got, (1, 1), "{ctx}: a restore lost the trace or its score");
        for f in [&d, &base] {
            std::fs::remove_dir_all(f)?;
        }
    }
    Ok(())
}

/// Not a test: leaves a restore whose log has an outcome record (`Op::DeleteOutcome`) after its commit, not opened:
/// `REFUSED_DELETE_MAKE=<a new folder> cargo test --release -p magpiedb --test refused_delete
/// leave_a_restore_with_an_outcome -- --ignored --nocapture`. A build before ANU-149 must refuse to open it and
/// change no byte (D25). With `REFUSED_DELETE_OPENED=<a new folder>` too: a copy that this build opens and closes
/// once (the way back), which such a build must open. F180 has the run with v0.2.1.
#[test]
#[ignore]
fn leave_a_restore_with_an_outcome() -> Result<()> {
    let to = PathBuf::from(std::env::var("REFUSED_DELETE_MAKE").expect("REFUSED_DELETE_MAKE=<a new folder>"));
    let d = dir("leave-outcome");
    let sink = Arc::new(CopyLog::default());
    let st = Store::open(&d, Options { log_sink: Some(sink.clone()), pieces: false, durability: Durability::Disk, ..manual() })?;
    assert_eq!(st.backup(&to)?.wal_seq, 0);
    st.write(vec![sp("keep", "s", 500, "u", "hello", "bye"), sp("gone", "s", 600, "v", "hello", "bye")])?;
    assert_eq!(st.delete_user("v")?.traces_deleted, 1);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    let wal = testing::live(&to).join("wal");
    std::fs::create_dir_all(&wal)?;
    for (n, bytes) in sink.0.lock().unwrap().iter().enumerate() {
        std::fs::write(wal.join(format!("{:020}.log", n + 1)), bytes)?;
    }
    println!("commits {:?}, records in the log {:?}", commit_seqs(&to), log_records(&to));
    if let Ok(opened) = std::env::var("REFUSED_DELETE_OPENED") {
        let opened = PathBuf::from(opened);
        copy_dir(&to, &opened);
        let st = Store::open(&opened, Options { strict_log: true, pieces: false, durability: Durability::Disk, ..manual() })?;
        println!("opened by this build: {} spans, traces {:?}", st.span_count(), ids(&st)?);
        st.close()?;
        println!("after its close: commits {:?}, records in the log {:?}", commit_seqs(&opened), log_records(&opened));
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------- the test switch
//
// `testing::refuse_deletes`: the writer refuses a delete at its turn, as the word limit does, for a delete whose
// query would PASS at a later open. The real limit cannot show that case in a small test: a segment must lose
// words between the first run and the open (a merge that takes dead documents out).

/// A small store: trace `a` of ann in session `s-ann` with a score, trace `b` of bob. Closed clean.
fn two_traces(d: &Path, opts: &Options) -> Result<()> {
    let st = Store::open(d, opts.clone())?;
    let mut a = sp("a", "r", 1_000, "ann", "hello", "bye");
    a.session_id = Some("s-ann".into());
    st.write(vec![a, sp("b", "r", 2_000, "bob", "hello", "bye")])?;
    st.write_scores(vec![Score::new("a", "quality", 0.5, 3_000)])?;
    st.close()
}

fn kinds() -> Vec<DeleteTraces> {
    vec![
        DeleteTraces::UserId("ann".into()),
        DeleteTraces::SessionId("s-ann".into()),
        DeleteTraces::TraceIds(vec!["a".into()]),
        DeleteTraces::Filter(TraceFilter { any_span: vec![Filter { user_id: Some("ann".into()), ..Default::default() }], ..Default::default() }),
    ]
}

/// THE RULE OF D322: a caller that was told "refused" never loses the traces to a later open. The delete names a
/// trace that is there, and its query passes whenever it runs: only the switch refuses it, once, at its turn. A
/// copy of the folder made when the call returns is opened with no switch: the trace must be there (the record is
/// under the commit number, so the open does not run the delete). Then the same call again, not refused, deletes.
/// Every kind of delete: the writer's rule does not depend on the kind. (Every kind with the log on disk; one kind
/// with the log in the page cache and with no log: the commits of this test are slow.)
#[test]
fn a_delete_refused_at_its_turn_is_never_applied_by_a_later_open() -> Result<()> {
    let _one = one();
    for durability in [Durability::Disk, Durability::Os, Durability::None] {
        for what in kinds().into_iter().take(if durability == Durability::Disk { 4 } else { 1 }) {
            let ctx = format!("{durability:?}, {what:?}");
            let d = dir("never-applied");
            let opts = Options { durability, ..manual() };
            two_traces(&d, &opts)?;
            let st = Store::open(&d, opts.clone())?;
            st.write(vec![sp("pending", "r", 4_000, "carl", "hello", "bye")])?; // a write that no commit holds yet
            assert_eq!(testing::refuse_deletes(&st, 1), 0);
            let got = st.delete_traces(&what);
            assert!(matches!(got, Err(Error::InvalidQuery(_))), "{ctx}: the refusal must reach the caller, got {got:?}");
            assert_eq!(testing::refuse_deletes(&st, 0), 0, "{ctx}: the delete did not reach the writer");
            let (copy, _) = stopped_now(&d, "never-applied-copy");
            let all = vec!["a".to_string(), "b".to_string(), "pending".to_string()];
            assert_eq!((ids(&st)?, st.get_trace("a")?.len(), st.get_scores("a")?.len()), (all.clone(), 1, 1), "{ctx}: the refused delete changed something");
            let c = Store::open(&copy, opts.clone())?;
            assert_eq!((ids(&c)?, c.get_trace("a")?.len(), c.get_scores("a")?.len()), (all, 1, 1), "{ctx}: a later open ran the delete that was refused");
            c.close()?;
            let report = st.delete_traces(&what).unwrap_or_else(|e| panic!("{ctx}: the same delete, not refused: {e}"));
            assert_eq!((report.traces_deleted, report.spans_deleted, report.scores_deleted), (1, 1, 1), "{ctx}");
            st.close().unwrap_or_else(|e| panic!("{ctx}: the store failed: {e}"));
            let st = Store::open(&d, opts)?;
            assert_eq!((ids(&st)?, st.get_scores("a")?.len()), (vec!["b".to_string(), "pending".to_string()], 0), "{ctx}: after a reopen");
            st.close()?;
            std::fs::remove_dir_all(&copy)?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    Ok(())
}

/// The other side of the rule: ONLY an error of the query is a refusal. A read that fails in the search for the
/// traces (`testing::fail_deletes`) is a failure of the writer, as before (D68): the call gives that error, the store
/// takes no write after it, and the record stays in the log. The next open applies it: the delete is done there, not
/// dropped. (A rule that took every error of the search as a refusal would drop a delete whose record is written,
/// at the first read that fails.)
#[test]
fn a_read_that_fails_in_the_search_is_a_failure_and_the_next_open_does_the_delete() -> Result<()> {
    let _one = one();
    for durability in [Durability::Disk, Durability::Os] {
        for what in kinds().into_iter().take(if durability == Durability::Disk { 4 } else { 1 }) {
            let ctx = format!("{durability:?}, {what:?}");
            let d = dir("failed-read");
            let opts = Options { durability, ..manual() };
            two_traces(&d, &opts)?;
            let st = Store::open(&d, opts.clone())?;
            assert_eq!(testing::fail_deletes(&st, 1), 0);
            let got = st.delete_traces(&what);
            assert!(matches!(got, Err(Error::Io(_))), "{ctx}: the error of the read must reach the caller, got {got:?}");
            let after = st.write(vec![sp("after", "r", 4_000, "carl", "hello", "bye")]);
            assert!(after.is_err(), "{ctx}: the writer took a write after its search failed");
            assert!(st.close().is_err(), "{ctx}: the store closed clean after its writer failed");
            let st = Store::open(&d, opts)?;
            assert_eq!((ids(&st)?, st.get_trace("a")?.len(), st.get_scores("a")?.len()), (vec!["b".to_string()], 0, 0), "{ctx}: the open did not apply the record of the delete");
            st.close()?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    Ok(())
}

/// A stop after the writer refused the delete and BEFORE the commit past its record: no caller has an answer yet. The
/// writer thread is held at that commit, and a copy of the folder at that moment holds the record and its outcome
/// in its tail (ANU-149: the outcome comes before that commit). An open of the copy reads the outcome and does not
/// run the delete, also where nothing refuses it: the copy keeps the trace, as the first run does. (Before ANU-149
/// the copy ran the delete as a first run, and the two stores differed.)
#[test]
fn a_stop_before_the_commit_past_a_refused_delete() -> Result<()> {
    let _one = one();
    let (d, copy) = (dir("before-past"), dir("before-past-copy"));
    let opts = Options { durability: Durability::Disk, ..manual() };
    two_traces(&d, &opts)?;
    let hold = Arc::new(testing::Hold::default());
    let _let_go = LetGo(hold.clone());
    testing::HOLD.set(Some((1, hold.clone())));
    let st = Store::open(&d, opts.clone())?;
    assert_eq!(testing::refuse_deletes(&st, 1), 0);
    let what = DeleteTraces::UserId("ann".into());
    let got = std::thread::scope(|s| {
        let _let_go = LetGo(hold.clone()); // before the scope waits for the call
        let call = s.spawn(|| st.delete_traces(&what));
        // The only commit of the call is the commit past the record: the writer has refused the delete.
        wait_for(&hold, "the commit past the record");
        copy_dir(&d, &copy);
        hold.release.store(true, Relaxed);
        call.join().expect("the call")
    });
    assert!(matches!(got, Err(Error::InvalidQuery(_))), "the first run: {got:?}");
    assert_eq!((ids(&st)?, st.get_scores("a")?.len()), (vec!["a".to_string(), "b".to_string()], 1), "the first run");
    st.close()?;
    let _ = std::fs::remove_file(copy.join(".magpie-writer.lock"));
    let records = log_records(&copy);
    assert!(records.len() == 2 && records[0] > commit_seqs(&copy).0, "the copy must hold the record of the delete and its outcome in its tail: {records:?}, commit {:?}", commit_seqs(&copy));
    for open in 0..2 {
        let c = Store::open(&copy, opts.clone())?;
        assert_eq!((ids(&c)?, c.get_trace("a")?.len(), c.get_scores("a")?.len()), (vec!["a".to_string(), "b".to_string()], 1, 1), "the copy, open {open}");
        c.close()?;
    }
    std::fs::remove_dir_all(&copy)?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The child half of `a_stop_inside_the_commit_past_a_refused_delete`. Does nothing unless that test started it.
#[test]
fn stopped_inside_the_commit_past_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_PAST_CHILD_DIR") else { return Ok(()) };
    testing::CUT_ALL.set(true); // as `dir`
    let durability = match std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    let st = Store::open(&d, Options { durability, ..manual() })?;
    testing::refuse_deletes(&st, 1);
    // The only commit from here on is the commit past the record of the refused delete.
    testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
    let _ = st.delete_traces(&DeleteTraces::UserId("ann".into()));
    unreachable!("the commit did not stop the process");
}

/// A stop between the two commits of the commit past a refused delete: the traces index holds the number of the
/// outcome of the record (ANU-149), the span index does not, and no caller has an answer. The open takes the half
/// commit back (`repair`) and applies the record: with a log the outcome says "refused", and the delete does not run
/// (nothing refuses it here; before ANU-149 it ran, and the trace went); with no log there is no record. Either way
/// the store is as it was before the call.
#[test]
fn a_stop_inside_the_commit_past_a_refused_delete() -> Result<()> {
    let _one = one();
    for durability in ["disk", "os", "none"] {
        let d = dir(&format!("past-{durability}"));
        let opts = Options {
            durability: match durability {
                "none" => Durability::None,
                "os" => Durability::Os,
                _ => Durability::Disk,
            },
            ..manual()
        };
        two_traces(&d, &opts)?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["stopped_inside_the_commit_past_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_PAST_CHILD_DIR", &d)
            .env("MAGPIE_CHILD_DURABILITY", durability)
            .output()?;
        assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        let (spans, traces) = commit_seqs(&d);
        // The record of the delete, and with a log its outcome.
        let held = if durability == "none" { 1 } else { 2 };
        assert_eq!(traces, spans + held, "{durability}: the child must stop between the two commits; its output: {}", String::from_utf8_lossy(&out.stderr));
        for open in 0..2 {
            let st = Store::open(&d, opts.clone()).unwrap_or_else(|e| panic!("{durability}: open {open} failed: {e}"));
            let want = (vec!["a".to_string(), "b".to_string()], 1, 1, 2);
            assert_eq!((ids(&st)?, st.get_trace("a")?.len(), st.get_scores("a")?.len(), st.span_count()), want, "{durability}: open {open}");
            assert_eq!(st.find_sessions(&SessionQuery { limit: 10, ..Default::default() })?.sessions.len(), 1, "{durability}: open {open}");
            st.close()?;
        }
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}
