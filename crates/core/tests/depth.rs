//! The depth rule (D107) for a value that Rust code builds in memory: an error, never a stack overflow.
//!
//! JSON text cannot bring a very deep value (the reader of JSON stops at 128 levels), but a caller of the Rust API
//! can build one: a filter of 20,000 `not` in each other, a span with a list in a list 200,000 times. The store
//! must count the levels with a loop, before anything that calls itself for each level touches the value
//! (a `clone`, a serializer, the build of a query, a drop), and return its error. Before, each of these stopped the
//! process with "has overflowed its stack".
//!
//! Every deep call here runs on a thread with a SMALL STACK (`small_stack`), so a way that calls itself for each
//! level fails the test and does not pass by luck. (A stack overflow stops the whole test process: the run then
//! ends with a signal, not with a line "FAILED".)
//!
//! The two numbers of the rule: a span has at most 64 levels (`MAX_JSON_DEPTH`), a filter at most 32
//! (`MAX_FILTER_DEPTH`). With them no record of the write log is deeper than 100 levels of JSON, far under the 128
//! where the reader of JSON stops: measured here on the log files of a store, for the deepest value of each kind
//! of record, and each such record is applied again after a crash. A record that IS deeper (only an older build or
//! a file that somebody made has one) is an error of `open`, also on a thread with a small stack.
//!
//! This file runs in a debug build too (`cargo test -p magpiedb --test depth`): a debug build needs several times
//! the stack of a release build for the same text.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;
use serde_json::{json, Value};

/// As in `tests/references.rs`: a test that starts a child process does it while no other test of this file runs,
/// because the child holds a copy of the writer lock of every store that is open at its start, and a test that
/// opens its store a second time in that moment is refused.
static CHILDREN: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn together() -> std::sync::RwLockReadGuard<'static, ()> {
    CHILDREN.read().unwrap_or_else(|e| e.into_inner())
}

fn dir(tag: &str) -> PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-depth-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

/// A store with two traces of user `u` (one of them with an error), committed.
fn store(tag: &str) -> Result<(Store, PathBuf)> {
    let d = dir(tag);
    testing::READ_BACK.set(false);
    let st = Store::open(&d, Options { pieces: false, ..opts() })?;
    let mut spans = vec![Span::new("t1", "a", "tool_call", 1), Span::new("t1", "b", "tool_call", 2), Span::new("t2", "a", "model_generation", 3)];
    spans.iter_mut().for_each(|s| s.user_id = Some("u".into()));
    spans[1].error = Some("boom".into());
    st.write(spans)?;
    st.commit()?;
    Ok((st, d))
}

/// Runs `f` on a thread whose stack is `bytes`.
fn on_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(bytes).spawn_scoped(s, f).unwrap().join().unwrap())
}

/// Opens the store on a thread of its own with a stack of 1 MiB, with `Options::pieces` = `cut`. `READ_BACK` is set ON
/// that thread: a switch of `testing` belongs to one thread, and a new thread starts with its start value, not with
/// the value of the thread that made it. (The fifth review: the opens of these tests once ran with the cut switch of
/// the environment, whatever the case said.)
fn open_small(d: &Path, o: Options, cut: bool) -> Result<Store> {
    open_on_stack(1 << 20, d, o, cut)
}

fn open_on_stack(bytes: usize, d: &Path, o: Options, cut: bool) -> Result<Store> {
    on_stack(bytes, || {
        testing::READ_BACK.set(false);
        Store::open(d, Options { pieces: cut, ..o })
    })
}

/// Runs `f` on a thread whose stack is 192 KB: a few hundred calls deep is the most it holds.
fn small_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    on_stack(192 << 10, f)
}

fn span_filter() -> Filter {
    Filter { user_id: Some("u".into()), ..Default::default() }
}

fn trace_filter() -> TraceFilter {
    TraceFilter { user_id: Some("u".into()), ..Default::default() }
}

/// A span filter `levels` levels deep, by `not`, `and` or `or` in each other.
fn span_levels(kind: &str, levels: usize) -> Filter {
    (0..levels).fold(span_filter(), |f, _| match kind {
        "not" => Filter { not: Some(Box::new(f)), ..Default::default() },
        "and" => Filter { and: vec![f], ..Default::default() },
        _ => Filter { or: Some(vec![f]), ..Default::default() },
    })
}

/// A trace filter `levels` levels deep, by `not`, `and` or `or` in each other, or by a span condition (`anySpan`,
/// `root`) that is one level and holds a span filter of `levels - 1` levels.
fn trace_levels(kind: &str, levels: usize) -> TraceFilter {
    match kind {
        "anySpan" => TraceFilter { any_span: vec![span_levels("not", levels - 1)], ..Default::default() },
        "root" => TraceFilter { root: Some(span_levels("and", levels - 1)), ..Default::default() },
        _ => (0..levels).fold(trace_filter(), |f, _| match kind {
            "not" => TraceFilter { not: Some(Box::new(f)), ..Default::default() },
            "and" => TraceFilter { and: vec![f], ..Default::default() },
            _ => TraceFilter { or: Some(vec![f]), ..Default::default() },
        }),
    }
}

/// A JSON value `levels` levels deep: lists in lists around a number.
fn lists(levels: usize) -> Value {
    (0..levels).fold(json!(0), |v, _| Value::Array(vec![v]))
}

// The values of a test are let go level by level: their own drop calls itself for each level, and a caller that
// keeps a very deep value must take it apart itself (the docs of `MAX_JSON_DEPTH` say so).
fn undo_lists(mut v: Value) {
    while let Value::Array(mut list) = v {
        v = list.pop().unwrap_or(Value::Null);
    }
}

fn undo_trace(mut f: TraceFilter) {
    loop {
        f = match (f.not.take(), f.and.pop(), f.or.take().and_then(|mut v| v.pop())) {
            (Some(n), _, _) => *n,
            (_, Some(n), _) | (_, _, Some(n)) => n,
            _ => break,
        };
    }
}

fn undo_span(mut f: Filter) {
    for (_, v) in f.attributes.drain(..) {
        undo_lists(v);
    }
    loop {
        f = match (f.not.take(), f.and.pop(), f.or.take().and_then(|mut v| v.pop())) {
            (Some(n), _, _) => *n,
            (_, Some(n), _) | (_, _, Some(n)) => n,
            _ => break,
        };
    }
}

/// The call was refused by the depth rule of a filter (32 levels).
fn refused<T>(r: Result<T>, what: &str) {
    let e = match r {
        Ok(_) => panic!("{what}: taken"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("invalid query") && e.contains("the filter is nested deeper than 32 levels"), "{what}: {e}");
}

/// The call was refused by the depth rule of a span (64 levels).
fn refused_span<T>(r: Result<T>, what: &str) {
    let e = match r {
        Ok(_) => panic!("{what}: taken"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("invalid span") && e.contains("is nested deeper than 64 levels"), "{what}: {e}");
}

/// How deep the lists and objects of a JSON text are in each other, by a pass over its bytes (a text in quotes is
/// passed over). A loop: it does not go deeper with the text.
fn json_depth(text: &[u8]) -> usize {
    let (mut depth, mut deepest, mut in_text, mut escaped) = (0usize, 0usize, false, false);
    for &b in text {
        match b {
            _ if escaped => escaped = false,
            b'\\' if in_text => escaped = true,
            b'"' => in_text = !in_text,
            b'[' | b'{' if !in_text => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' if !in_text => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// The records of the log files in `sub` (`wal`, `spool`) of a store: the JSON of each. A file of the log is
/// `len u32 | crc32 u32 | seq u64 | JSON`, record after record.
fn records(d: &Path, sub: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(magpiedb::testing::live(&d).join(sub)).map(|l| l.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect()).unwrap_or_default();
    files.sort();
    for file in files {
        let bytes = std::fs::read(file).unwrap();
        let mut at = 0;
        while at + 16 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            let crc = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap());
            let Some(body) = bytes.get(at + 16..at + 16 + len) else { break };
            assert_eq!(crc32fast::hash(body), crc, "a record of the test store has a wrong checksum");
            out.push(body.to_vec());
            at += 16 + len;
        }
    }
    out
}

/// One record of the write log, as a store appends it.
fn log_record(seq: u64, json: &str) -> Vec<u8> {
    let mut rec = Vec::new();
    rec.extend_from_slice(&(json.len() as u32).to_le_bytes());
    rec.extend_from_slice(&crc32fast::hash(json.as_bytes()).to_le_bytes());
    rec.extend_from_slice(&seq.to_le_bytes());
    rec.extend_from_slice(json.as_bytes());
    rec
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, q) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_dir(&p, &q);
        } else {
            let _ = std::fs::copy(&p, &q); // a temporary file of Tantivy can be gone: it is not part of the store
        }
    }
}

/// The other rule of what comes in: a trace id or a span id of more than 65,530 bytes has no term in the index, so an
/// `upsert` would not find the stored span (three documents where two should be), `get_trace` would not find the trace, and
/// with pieces a text could lose its owner. It is refused before the log record. A record of an older build that has one
/// is applied, and the store opens.
#[test]
fn an_id_too_long_for_the_index_is_refused_and_an_old_record_opens() -> Result<()> {
    for pieces in [false, true] {
        let _together = together();
        let d = dir(&format!("long-id-{pieces}"));
        let o = Options { pieces, ..opts() };
        let st = Store::open(&d, o.clone())?;
        let log = || std::fs::read_dir(d.join("wal")).unwrap().flatten().map(|f| f.metadata().unwrap().len()).sum::<u64>();
        let text = "the same words again and again ".repeat(20);
        let of = |trace: String, id: String| {
            let mut s = Span::new(trace, id, "k", 5);
            (s.input, s.output) = (text.clone(), text.clone());
            s
        };
        let two = |n: usize| [of("t".repeat(n), "s".into()), of("t".into(), "s".repeat(n))];
        testing::OLD_IDS.set(false);
        let empty = log();
        for s in two(65_531) {
            for e in [st.write([of("t".into(), "ok".into()), s.clone()]).unwrap_err(), st.upsert([s.clone()]).unwrap_err(), s.validate().unwrap_err()] {
                let e = e.to_string();
                assert!(e.contains("invalid span") && e.contains("_id is longer than 65530 bytes (trace") && e.len() < 250, "{e}");
            }
        }
        assert_eq!((log(), st.commit().map(|_| st.span_count())?), (empty, 0), "pieces {pieces}: a refused batch left something");
        // The longest that are allowed: one document each, also after a second version.
        for _ in 0..2 {
            st.upsert(two(65_530))?;
            st.commit()?;
        }
        assert_eq!(st.span_count(), 2);
        assert_eq!((st.get_trace(&"t".repeat(65_530))?.len(), st.get_trace("t")?.len()), (1, 1));
        testing::OLD_IDS.set(true);
        st.write(two(65_531))?;
        testing::OLD_IDS.set(false);
        let stopped = d.with_extension("stopped");
        let _ = std::fs::remove_dir_all(&stopped);
        copy_dir(&d, &stopped);
        st.close()?;
        let again = Store::open(&stopped, o)?;
        assert_eq!(again.span_count(), 4, "pieces {pieces}: the records of the older build");
        again.close()?;
        [d, stopped].iter().for_each(|d| std::fs::remove_dir_all(d).unwrap());
    }
    Ok(())
}

/// The same rule for a score: its key (the target, the name, the source, the author and the eval id, with 3 or 6 bytes
/// between them) has at most 65,530 bytes. A longer one has no term in the index, so the same score written again was stored
/// next to the first. It is refused before the log record; a record of an older build that has one is applied.
#[test]
fn a_score_key_too_long_for_the_index_is_refused_and_an_old_record_opens() -> Result<()> {
    // The scores whose key has `n` bytes: each part of the key is the long one once, in both forms of the key.
    let of = |n: usize, value: f64| -> Vec<Score> {
        let x = |rest: usize| "x".repeat(n - rest);
        let t = || Score::new("t", "q", value, 5);
        vec![
            Score::new(x(4), "q", value, 5),
            Score::new("t", x(4), value, 5),
            Score { span_id: Some(x(5)), ..t() },
            Score { source: Some(x(5)), ..t() },
            Score { author_id: Some(x(8)), ..t() },
            Score { eval_id: Some(x(8)), ..t() },
            Score::on_session(x(7), "q", value, 5),
        ]
    };
    // Every stored score, by the export: it reads the documents and asks no key.
    let stored = |st: &Store| -> Result<Vec<f64>> {
        let text = st.export_scores(&ScoreExportQuery::default())?.collect::<Result<String>>()?;
        Ok(text.lines().map(|l| serde_json::from_str::<Score>(l).unwrap().value).collect())
    };
    for pieces in [false, true] {
        let _together = together();
        let d = dir(&format!("long-score-{pieces}"));
        let o = Options { pieces, ..opts() };
        let st = Store::open(&d, o.clone())?;
        let log = || std::fs::read_dir(d.join("wal")).unwrap().flatten().map(|f| f.metadata().unwrap().len()).sum::<u64>();
        testing::OLD_IDS.set(false);
        let empty = log();
        for s in of(65_531, 1.0) {
            let e = st.write_scores([Score::new("t", "ok", 1.0, 5), s]).unwrap_err().to_string();
            assert!(e.contains("invalid span: score") && e.ends_with("are longer than 65530 bytes together") && e.len() < 300, "{e}");
        }
        st.commit()?;
        assert_eq!((log(), stored(&st)?), (empty, vec![]), "pieces {pieces}: a refused batch left something");
        // The longest that are allowed: one version each, the last one, also after a reopen.
        st.write_scores(of(65_530, 1.0))?;
        st.commit()?;
        st.write_scores(of(65_530, 2.0))?;
        st.commit()?;
        assert_eq!(stored(&st)?, [2.0; 7]);
        st.close()?;
        let st = Store::open(&d, o.clone())?;
        st.write_scores(of(65_530, 3.0))?;
        st.commit()?;
        assert_eq!(stored(&st)?, [3.0; 7]);
        // A log of an older build, of a store that stopped before its commit: every record is applied. The rebuild of an
        // upgrade takes them too.
        testing::OLD_IDS.set(true);
        st.write_scores(of(65_531, 4.0))?;
        testing::OLD_IDS.set(false);
        let stopped = d.with_extension("stopped");
        let _ = std::fs::remove_dir_all(&stopped);
        copy_dir(&d, &stopped);
        st.close()?;
        let old = |st: &Store| stored(st).map(|v| (v.len(), v.iter().filter(|v| **v == 4.0).count()));
        let again = Store::open(&stopped, o.clone())?;
        assert_eq!(old(&again)?, (14, 7), "pieces {pieces}: the records of the older build");
        again.close()?;
        upgrade::rebuild_same(&stopped, &o)?;
        let again = Store::open(&stopped, o)?;
        assert_eq!(old(&again)?, (14, 7), "pieces {pieces}: after the rebuild of an upgrade");
        again.close()?;
        [d, stopped].iter().for_each(|d| std::fs::remove_dir_all(d).unwrap());
    }
    Ok(())
}

/// What the length of a score's key counts: bytes, not characters; nothing for an optional field that is `""`; and every
/// score of a batch, not only the last.
#[test]
fn the_key_of_a_score_is_counted_in_bytes_for_every_score_of_a_batch() -> Result<()> {
    let _together = together();
    let d = dir("score-key-bytes");
    let st = Store::open(&d, opts())?;
    testing::OLD_IDS.set(false);
    let of = |name: &str, value: f64| Score::new("t", name, value, 5);
    // The key is "t", three bytes and the name: 65,530 bytes in 32,767 characters, then one byte more.
    let fits = "\u{e9}".repeat(32_763);
    let long = format!("x{fits}");
    for at in 0..3 {
        let mut batch = vec![of("a", 1.0), of("b", 1.0)];
        batch.insert(at, of(&long, 1.0));
        let e = st.write_scores(batch).unwrap_err().to_string();
        assert!(e.ends_with("are longer than 65530 bytes together"), "place {at}: {e}");
    }
    let empty = || Some(String::new());
    for value in [1.0, 2.0] {
        st.write_scores([Score { span_id: empty(), session_id: empty(), source: empty(), author_id: empty(), eval_id: empty(), ..of(&fits, value) }])?;
        st.commit()?;
    }
    assert_eq!(st.get_scores("t")?.iter().map(|s| (s.name == fits, s.value)).collect::<Vec<_>>(), [(true, 2.0)]);
    st.close()?;
    std::fs::remove_dir_all(d).unwrap();
    Ok(())
}

/// The undo of a commit does not ask the rule: a store of an older build that stopped between the two commits of a commit
/// that deleted a trace opens, and the score with the long key is back (no write log here, which would delete it again).
#[test]
fn the_undo_of_a_commit_takes_an_old_score_with_a_long_key() -> Result<()> {
    struct Release(std::sync::Arc<testing::Hold>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release.store(true, Relaxed);
        }
    }
    let _together = together();
    let d = dir("score-key-undo");
    let stopped = d.with_extension("stopped");
    let _ = std::fs::remove_dir_all(&stopped);
    let o = Options { durability: Durability::None, ..opts() };
    let st = Store::open(&d, o.clone())?;
    st.write([Span::new("t", "s", "k", 5)])?;
    testing::OLD_IDS.set(true);
    st.write_scores([Score::new("t", "n".repeat(65_531), 4.0, 5)])?;
    testing::OLD_IDS.set(false);
    st.commit()?;
    st.delete_trace("t")?;
    let hold = std::sync::Arc::new(testing::Hold::default());
    testing::hold_between_commits(&st, hold.clone());
    std::thread::scope(|s| {
        let release = Release(hold.clone());
        let commit = s.spawn(|| st.commit());
        while !hold.waiting.load(Relaxed) {
            assert!(!commit.is_finished(), "the commit did not wait between its two commits");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        copy_dir(&d, &stopped);
        drop(release);
        commit.join().unwrap()
    })?;
    assert_eq!(st.get_scores("t")?.len(), 0);
    st.close()?;
    let again = Store::open(&stopped, o)?;
    assert_eq!((again.span_count(), again.get_scores("t")?.iter().map(|s| (s.name.len(), s.value)).collect::<Vec<_>>()), (1, vec![(65_531, 4.0)]));
    again.close()?;
    [d, stopped].iter().for_each(|d| std::fs::remove_dir_all(d).unwrap());
    Ok(())
}

/// A delete by a filter of 20,000 `not` in each other: `InvalidQuery`, and nothing in the log.
#[test]
fn a_delete_by_a_very_deep_filter_is_an_error() -> Result<()> {
    let _together = together();
    let (st, d) = store("delete")?;
    for kind in ["not", "and", "or"] {
        let what = DeleteTraces::Filter(trace_levels(kind, 20_000));
        small_stack(|| refused(st.delete_traces(&what), &format!("delete, 20,000 `{kind}`")));
        let DeleteTraces::Filter(f) = what else { unreachable!() };
        undo_trace(f);
    }
    assert_eq!(st.trace_count(), 2);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A query (never stored) with a filter of 20,000 levels: every call that takes a filter gives `InvalidQuery`.
#[test]
fn a_query_with_a_very_deep_filter_is_an_error() -> Result<()> {
    let _together = together();
    let (st, d) = store("query")?;
    for kind in ["not", "and", "or"] {
        let q = TraceQuery { filter: trace_levels(kind, 20_000), limit: 5, ..Default::default() };
        small_stack(|| refused(st.find_traces(&q), &format!("find_traces, 20,000 `{kind}`")));
        undo_trace(q.filter);
        let f = span_levels(kind, 20_000);
        small_stack(|| {
            refused(st.count(&f), &format!("count, 20,000 `{kind}`"));
            refused(st.search(&f, Sort::Newest, 5), "search");
            refused(st.aggregate(&f, GroupBy::All, &[Metric::InputTokens]), "aggregate");
        });
        undo_span(f);
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The query types that hold a filter: the same error, with the filter where each type has it.
#[test]
fn every_query_type_asks_the_depth_of_its_filter() -> Result<()> {
    let _together = together();
    let (st, d) = store("types")?;
    let deep = || span_levels("not", 20_000);
    let deep_trace = || trace_levels("not", 20_000);
    small_stack(|| {
        let q = SearchQuery { filter: deep(), limit: 5, ..Default::default() };
        refused(st.search_query(&q), "search_query");
        undo_span(q.filter);
        let q = AggregateQuery { filter: deep(), group_by: GroupBy::All, ..Default::default() };
        refused(st.aggregate_query(&q), "aggregate_query");
        undo_span(q.filter);
        let q = ExportQuery { filter: deep() };
        refused(st.export(&q).map(|_| ()), "export");
        undo_span(q.filter);
        let q = TraceQuery { filter: deep_trace(), ..Default::default() };
        refused(st.find_traces(&q), "find_traces: filter");
        undo_trace(q.filter);
        let mut q = TraceQuery { root: Some(deep()), ..Default::default() };
        refused(st.find_traces(&q), "find_traces: root");
        undo_span(q.root.take().unwrap());
        let mut q = TraceQuery { any_span: vec![deep()], ..Default::default() };
        refused(st.find_traces(&q), "find_traces: any_span");
        undo_span(q.any_span.pop().unwrap());
        let mut q = TraceQuery { filter: TraceFilter { any_span: vec![deep()], ..Default::default() }, ..Default::default() };
        refused(st.find_traces(&q), "find_traces: a span condition in the filter");
        undo_span(q.filter.any_span.pop().unwrap());
        let mut q = ScoreAggregateQuery { score: ScoreFilter { name: "quality".into(), ..Default::default() }, traces: Some(deep_trace()), ..Default::default() };
        refused(st.aggregate_scores(&q), "aggregate_scores");
        undo_trace(q.traces.take().unwrap());
    });
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A span with a list in a list 200,000 times, in its attributes or its events: `write` and `upsert` return
/// `InvalidSpan`. The store takes the span over, so it lets the refused value go level by level itself.
#[test]
fn a_write_of_a_very_deep_span_is_an_error() -> Result<()> {
    let _together = together();
    let (st, d) = store("span")?;
    for which in ["attributes", "events"] {
        for replace in [false, true] {
            let mut deep = Span::new("deep", "s", "k", 9);
            match which {
                // (Not `json!({"k": ..})`: the macro copies the value with a serializer, which calls itself.)
                "attributes" => deep.attributes = Some(Value::Object([("k".to_string(), lists(200_000))].into_iter().collect())),
                _ => deep.events = Some(lists(200_000)),
            }
            let batch = vec![Span::new("deep", "ok", "k", 8), deep];
            small_stack(|| refused_span(if replace { st.upsert(batch) } else { st.write(batch) }, &format!("{which}, 200,000 lists")));
        }
    }
    st.commit()?;
    assert_eq!(st.get_trace("deep")?.len(), 0, "a span of a refused batch is in the store");
    // `validate` only looks: the caller keeps the span, and takes it apart.
    let mut kept = Span::new("deep", "s", "k", 9);
    kept.events = Some(lists(200_000));
    small_stack(|| refused_span(kept.validate(), "validate"));
    undo_lists(kept.events.take().unwrap());
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A value of an attribute condition with a list in a list 200,000 times: in a query and in a delete.
#[test]
fn a_very_deep_value_in_an_attribute_filter_is_an_error() -> Result<()> {
    let _together = together();
    let (st, d) = store("value")?;
    let f = Filter { attributes: vec![("k".into(), lists(200_000))], ..Default::default() };
    small_stack(|| {
        refused(st.count(&f), "count");
        refused(st.search(&f, Sort::Newest, 5), "search");
    });
    let what = DeleteTraces::Filter(TraceFilter { any_span: vec![f], ..Default::default() });
    small_stack(|| refused(st.delete_traces(&what), "delete"));
    let DeleteTraces::Filter(mut tf) = what else { unreachable!() };
    undo_span(tf.any_span.pop().unwrap());
    assert_eq!(st.trace_count(), 2);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The edges, for a query and for a delete, with the same count: 32 levels are taken, 33 are refused. A level is
/// each `and`, `or`, `not` and each span condition of a trace filter (`anySpan`, `root`), counted on the filter
/// itself. (History: a delete first counted the levels of its JSON, where an `and` is two and the envelope three
/// more, and a query had no limit; then both had 64, and a delete by 64 `and` was a log record of 133 levels,
/// deeper than the reader of JSON reads.)
#[test]
fn a_filter_of_32_levels_is_taken_and_33_are_refused() -> Result<()> {
    let _together = together();
    assert_eq!((MAX_FILTER_DEPTH, MAX_JSON_DEPTH), (32, 64));
    let (st, d) = store("edges")?;
    // The filters are "user u" under an even number of `not`, or under `and` and `or` of one: both traces.
    for kind in ["not", "and", "or"] {
        assert_eq!(st.count(&span_levels(kind, 32))?, 3, "{kind}");
        refused(st.count(&span_levels(kind, 33)), &format!("count, 33 `{kind}`"));
        refused(st.search(&span_levels(kind, 33), Sort::Newest, 5), "search");
        refused(st.aggregate(&span_levels(kind, 33), GroupBy::All, &[]), "aggregate");
        refused(st.export(&ExportQuery { filter: span_levels(kind, 33) }).map(|_| ()), "export");
    }
    for kind in ["not", "and", "or", "anySpan", "root"] {
        let query = |levels: usize| TraceQuery { filter: trace_levels(kind, levels), limit: 5, ..Default::default() };
        assert!(st.find_traces(&query(32)).is_ok(), "find_traces, 32 `{kind}`: {:?}", st.find_traces(&query(32)).err());
        refused(st.find_traces(&query(33)), &format!("find_traces, 33 `{kind}`"));
        refused(st.delete_traces(&DeleteTraces::Filter(trace_levels(kind, 33))), &format!("delete, 33 `{kind}`"));
        // 64 was the limit of the code before.
        refused(st.find_traces(&query(64)), &format!("find_traces, 64 `{kind}`"));
        refused(st.delete_traces(&DeleteTraces::Filter(trace_levels(kind, 64))), &format!("delete, 64 `{kind}`"));
    }
    assert_eq!(st.find_traces(&TraceQuery { filter: trace_levels("not", 32), limit: 5, ..Default::default() })?.count, 2);
    // A span condition of the query itself is one level, as one in the filter.
    assert!(st.find_traces(&TraceQuery { any_span: vec![span_levels("not", 31)], ..Default::default() }).is_ok());
    refused(st.find_traces(&TraceQuery { any_span: vec![span_levels("not", 32)], ..Default::default() }), "find_traces, a span condition of 32 levels");
    refused(st.find_traces(&TraceQuery { root: Some(span_levels("or", 32)), ..Default::default() }), "find_traces, a root condition of 32 levels");
    // A mix: `or`, then a span condition, then `not`.
    let mixed = |nots: usize| TraceFilter { or: Some(vec![TraceFilter { any_span: vec![span_levels("not", nots)], ..Default::default() }]), ..Default::default() };
    assert!(st.find_traces(&TraceQuery { filter: mixed(30), ..Default::default() }).is_ok());
    refused(st.find_traces(&TraceQuery { filter: mixed(31), ..Default::default() }), "or, anySpan, 31 `not`");
    refused(st.delete_traces(&DeleteTraces::Filter(mixed(31))), "delete: or, anySpan, 31 `not`");
    // A value of an attribute condition counts on from the level of its filter.
    let value = |filter_levels: usize, value_levels: usize| {
        (0..filter_levels).fold(Filter { attributes: vec![("k".into(), lists(value_levels))], ..Default::default() }, |f, _| Filter { not: Some(Box::new(f)), ..Default::default() })
    };
    // (A value that is a list is no value of an attribute condition: the query is refused for THAT, after the
    // count of the levels. A number is a value.)
    assert!(st.count(&value(32, 0)).is_ok());
    for (f, v) in [(0, 32), (10, 22), (31, 1)] {
        let e = st.count(&value(f, v)).unwrap_err().to_string();
        assert!(!e.contains("nested deeper than"), "{f} levels of filter, {v} of value: {e}");
    }
    for (f, v) in [(0, 33), (10, 23), (32, 1)] {
        refused(st.count(&value(f, v)), &format!("{f} levels of filter, {v} of value"));
    }
    // The deletes of 32 levels, each kind: taken. (The last ones find nothing: the traces are gone.)
    for kind in ["not", "and", "or", "anySpan", "root"] {
        let report = st.delete_traces(&DeleteTraces::Filter(trace_levels(kind, 32))).map_err(|e| Error::InvalidQuery(format!("delete, 32 `{kind}`: {e}")))?;
        assert_eq!(report.traces_deleted, if kind == "not" { 2 } else { 0 }, "{kind}");
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The readers of JSON text keep their own limit and their own error: a text deeper than they read never comes to
/// the rule of the store. The spans of a package call, a filter of a query, a delete.
///
/// On a thread with a stack of 16 MiB: the reader of JSON calls itself for each level of a text, and in a debug
/// build 127 levels of `not` took more than 2 MiB of stack (a thread of a test has 2 MiB: this test stopped the
/// debug test process). What the stack of a caller must be for a JSON text is not the subject here.
#[test]
fn the_reader_of_json_stops_a_deeper_text_by_itself() {
    on_stack(16 << 20, || {
        let nested = |n: usize| format!("{}0{}", "[".repeat(n), "]".repeat(n));
        let e = internals::items::<Span>(&format!(r#"[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"events":{}}}]"#, nested(200)), "span").unwrap_err();
        assert!(e.contains("recursion limit exceeded"), "{e}");
        // 100 levels are read (the reader goes to 127), and the store then refuses the span by its rule.
        let read = internals::items::<Span>(&format!(r#"[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"events":{}}}]"#, nested(100)), "span").unwrap();
        assert!(read[0].validate().unwrap_err().to_string().contains("events is nested deeper than 64 levels"));
        let nots = |n: usize| format!("{}{{\"userId\":\"u\"}}{}", "{\"not\":".repeat(n), "}".repeat(n));
        let e = serde_json::from_str::<DeleteTraces>(&format!(r#"{{"filter":{}}}"#, nots(200))).map(|_| ()).unwrap_err();
        assert!(e.to_string().contains("recursion limit exceeded"), "{e}");
        let e = serde_json::from_str::<TraceQuery>(&format!(r#"{{"filter":{}}}"#, nots(200))).map(|_| ()).unwrap_err();
        assert!(e.to_string().contains("recursion limit exceeded"), "{e}");
        // 100 `not` are read, and the store then refuses the filter by its rule.
        let read = serde_json::from_str::<TraceFilter>(&nots(100)).unwrap();
        assert!(serde_json::from_str::<TraceFilter>(&nots(32)).is_ok());
        drop(read);
    });
}

/// THE DEPTH RULE COMES FIRST, before every other reason to return. A call that takes a span over (`write`,
/// `upsert`) lets a refused value go level by level whatever else is wrong: the store is read-only, the store has
/// failed, the span is invalid in another way. A call that takes a filter by reference asks the rule first too.
/// Each with a value of 200,000 levels, on a thread with a small stack.
///
/// Before: `write` and `upsert` on a READ-ONLY store answered `ReadOnly` first, and the drop of the span that
/// they had taken over ended the process (also on `main`).
///
/// A score has no value that nests (`write_scores`), and `delete_trace`, `delete_user`, `delete_session` and
/// `drop_before` take a text or a number: nothing there can be deep.
#[test]
fn the_depth_rule_comes_before_every_other_return() -> Result<()> {
    let _together = together();
    let deep_spans = || {
        let mut a = Span::new("deep", "a", "k", 9);
        a.attributes = Some(Value::Object([("k".to_string(), lists(200_000))].into_iter().collect()));
        let mut e = Span::new("deep", "e", "k", 9);
        e.events = Some(lists(200_000));
        [a, e]
    };
    // What each kind of store answers, for every call that takes a span or a filter.
    let all_calls = |st: &Store, what: &str| {
        for deep in deep_spans() {
            for replace in [false, true] {
                // A span that is invalid in another way (no trace id) is first in the batch, and a good one.
                let batch = vec![Span::new("", "s", "k", 1), Span::new("deep", "ok", "k", 8), deep.clone_shallow()];
                small_stack(|| refused_span(if replace { st.upsert(batch) } else { st.write(batch) }, &format!("{what}: replace {replace}")));
            }
            undo_span_values(deep);
        }
        // A span that is too deep AND invalid in another way (events that are no list, an end before the start).
        let mut both = Span::new("deep", "both", "k", 9);
        both.ended_at = Some(1);
        both.events = Some(Value::Object([("k".to_string(), lists(200_000))].into_iter().collect()));
        small_stack(|| refused_span(st.write(vec![both]), &format!("{what}: a span that is invalid in two ways")));
        for kind in ["not", "and", "or"] {
            // (`from` after `to` at the top: invalid in another way.)
            let mut f = trace_levels(kind, 20_000);
            (f.from, f.to) = (Some(9), Some(1));
            let delete = DeleteTraces::Filter(f);
            small_stack(|| refused(st.delete_traces(&delete), &format!("{what}: delete, 20,000 `{kind}`")));
            let DeleteTraces::Filter(f) = delete else { unreachable!() };
            let q = TraceQuery { filter: f, limit: 5, ..Default::default() };
            small_stack(|| refused(st.find_traces(&q), &format!("{what}: find_traces")));
            let mut q2 = ScoreAggregateQuery { score: ScoreFilter::default(), traces: Some(q.filter), ..Default::default() }; // no score name: invalid
            small_stack(|| refused(st.aggregate_scores(&q2), &format!("{what}: aggregate_scores")));
            undo_trace(q2.traces.take().unwrap());
            let f = span_levels(kind, 20_000);
            small_stack(|| {
                refused(st.count(&f), &format!("{what}: count"));
                refused(st.search(&f, Sort::Newest, 5), "search");
                refused(st.aggregate(&f, GroupBy::Time { bucket_ms: 0 }, &[]), "aggregate"); // a bucket of 0: invalid
            });
            let q = ExportQuery { filter: f };
            small_stack(|| refused(st.export(&q).map(|_| ()), "export"));
            undo_span(q.filter);
        }
        let value = Filter { attributes: vec![("k".into(), lists(200_000))], ..Default::default() };
        let delete = DeleteTraces::Filter(TraceFilter { any_span: vec![value], ..Default::default() });
        small_stack(|| refused(st.delete_traces(&delete), &format!("{what}: delete, a value of 200,000 lists")));
        let DeleteTraces::Filter(mut tf) = delete else { unreachable!() };
        undo_span(tf.any_span.pop().unwrap());
    };
    // 1. A store that writes.
    let (st, d) = store("first")?;
    all_calls(&st, "a store that writes");
    st.close()?;
    // 2. A read-only store. A good span gets `ReadOnly`, as before.
    let ro = Store::open(&d, Options { read_only: true, pieces: false, ..opts() })?;
    all_calls(&ro, "a read-only store");
    assert!(matches!(ro.write(vec![Span::new("t9", "s", "k", 1)]), Err(Error::ReadOnly)));
    assert!(matches!(ro.upsert(vec![Span::new("t9", "s", "k", 1)]), Err(Error::ReadOnly)));
    assert!(matches!(ro.delete_traces(&DeleteTraces::Filter(trace_levels("and", 32))), Err(Error::ReadOnly)));
    assert_eq!(ro.trace_count(), 2);
    drop(ro);
    std::fs::remove_dir_all(&d)?;
    // 3. A store that has failed (an append to its log failed): every write is refused from then on.
    let (st, d) = store("failed")?;
    testing::FAIL_APPEND.set(true);
    assert!(st.write(vec![Span::new("t9", "s", "k", 1)]).unwrap_err().to_string().contains("a part of the record can be in the file"));
    let failed = st.write(vec![Span::new("t9", "s", "k", 1)]).unwrap_err().to_string();
    assert!(!failed.contains("nested deeper"), "{failed}");
    all_calls(&st, "a store that has failed");
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A second span of the same shape, made new: a copy of a very deep value calls itself for each level.
trait Shallow {
    fn clone_shallow(&self) -> Self;
}

impl Shallow for Span {
    /// A new deep value of the same shape (the first is kept by the caller, who takes it apart).
    fn clone_shallow(&self) -> Span {
        let mut s = Span::new(self.trace_id.clone(), self.span_id.clone(), self.kind.clone(), self.started_at);
        if self.attributes.is_some() {
            s.attributes = Some(Value::Object([("k".to_string(), lists(200_000))].into_iter().collect()));
        }
        if self.events.is_some() {
            s.events = Some(lists(200_000));
        }
        s
    }
}

fn undo_span_values(mut s: Span) {
    if let Some(Value::Object(mut o)) = s.attributes.take() {
        o.remove("k").into_iter().for_each(undo_lists);
    }
    s.events.take().into_iter().for_each(undo_lists);
}

/// The deepest filter of each kind of nesting that the rule lets in (32 levels), each made so that it matches the
/// trace `gone` (user `u`, an attribute `k` of 1 in its span) and not the trace `kept`.
fn deepest_filters() -> Vec<(&'static str, TraceFilter)> {
    let f = MAX_FILTER_DEPTH;
    let span_leaf = || Filter { user_id: Some("u".into()), attributes: vec![("k".into(), json!(1))], text: Some(Text::Words("gone".into())), ..Default::default() };
    let span_and = |levels: usize| (0..levels).fold(span_leaf(), |c, i| if i % 2 == 0 { Filter { and: vec![c], ..Default::default() } } else { Filter { or: Some(vec![c]), ..Default::default() } });
    let around = |inner: TraceFilter, levels: usize, kinds: &[&str]| {
        (0..levels).fold(inner, |c, i| match kinds[i % kinds.len()] {
            "and" => TraceFilter { and: vec![c], ..Default::default() },
            "or" => TraceFilter { or: Some(vec![c]), ..Default::default() },
            _ => TraceFilter { not: Some(Box::new(c)), ..Default::default() },
        })
    };
    let score_leaf = || TraceFilter { user_id: Some("u".into()), span_count: Some(NumRange { min: Some(1), max: Some(9) }), ..Default::default() };
    vec![
        ("`and` in `and`", around(score_leaf(), f, &["and"])),
        ("`or` in `or`", around(score_leaf(), f, &["or"])),
        ("`not` in `not`", around(score_leaf(), f, &["not"])),
        ("`and` and `or` by turns", around(score_leaf(), f, &["and", "or"])),
        ("`and` down to a span condition", around(TraceFilter { any_span: vec![span_leaf()], ..Default::default() }, f - 1, &["and"])),
        ("`or` down to a root condition", around(TraceFilter { root: Some(span_leaf()), ..Default::default() }, f - 1, &["or"])),
        ("a span condition, then `and` and `or` of span filters", TraceFilter { any_span: vec![span_and(f - 1)], ..Default::default() }),
        ("half `and`, a span condition, half `and` of span filters", around(TraceFilter { any_span: vec![span_and(f - f / 2 - 1)], ..Default::default() }, f / 2, &["and", "or"])),
    ]
}

/// The deepest span that the rule lets in: 64 levels in its attributes and in its events, objects and lists.
fn deepest_span(id: &str) -> Span {
    let s = MAX_JSON_DEPTH;
    let mut span = Span::new("deep", id, "tool_call", 5);
    span.input = (0..90).map(|i| format!("w{i}deep ")).collect(); // long enough to be cut into pieces
    // (The outside of `attributes` is an object: the last turn, 63, makes one.)
    span.attributes = Some((1..s).fold(json!({"k": 1, "l": "a"}), |v, i| if i % 2 == 1 { json!({ "k": v }) } else { Value::Array(vec![v]) }));
    span.events = Some((2..s).fold(json!([{"name": "x"}]), |v, _| Value::Array(vec![v]))); // a list with an object: two levels
    assert!(span.validate().is_ok());
    let mut more = Span::new("deep", "more", "k", 5);
    more.events = Some(Value::Array(vec![span.events.clone().unwrap()]));
    assert!(more.validate().is_err(), "the test span is not the deepest that the rule takes");
    span
}

/// The child half of `the_deepest_record_of_each_kind_is_applied_again_after_a_crash`: a delete by filter, or a
/// drop by time, stops the process between its two commits. Its record is then in the log, and the next open
/// reads it.
#[test]
fn the_deepest_record_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_DEPTH_CHILD") else { return Ok(()) };
    testing::CUT_ALL.set(true); // as `dir`
    let (case, cut) = (std::env::var("MAGPIE_DEPTH_CASE").unwrap(), std::env::var("MAGPIE_DEPTH_CUT").unwrap() == "1");
    let st = Store::open(Path::new(&d), Options { durability: Durability::Disk, pieces: cut, ..opts() })?;
    let mut gone = Span::new("gone", "s", "k", 1);
    (gone.user_id, gone.attributes, gone.input) = (Some("u".into()), Some(json!({"k": 1})), "gone".into());
    st.write(vec![gone, Span::new("kept", "s", "k", 3 * 3_600_000)])?;
    st.commit()?;
    // The store as it is before the delete or the drop: the parent puts the log of the stopped child into it.
    copy_dir(Path::new(&d), &Path::new(&d).with_extension("before"));
    if case == "drop" {
        testing::ABORT_IN_DROP.store(true, Relaxed);
        let _ = st.drop_before(3_600_000);
    } else {
        testing::ABORT_IN_DELETE.store(true, Relaxed);
        let filter = deepest_filters().remove(case.parse::<usize>().unwrap()).1;
        let _ = st.delete_traces(&DeleteTraces::Filter(filter));
    }
    std::process::abort();
}

/// THE BOUND, on the files of a store: no record that the store writes is deeper than 100 levels of JSON, and
/// each of the deepest is applied again after a crash. For every kind of record (`Spans` by `write` and by
/// `upsert`, `Scores`, `DeleteTrace`, `DropBefore`, `Delete` by a user, a session, a list of ids, and by a filter
/// of each kind of nesting, and the outcome of each delete, `DeleteOutcome`), with the deepest value that the depth rule lets in, with `Durability::Disk`, with
/// pieces off and on:
/// - the JSON depth of every record in the log files is measured with a loop over its bytes;
/// - the store is stopped (a copy of its folder as a crash leaves it; for a delete by filter and a drop, which
///   commit by themselves, a child process that stops between their two commits, and the same log with the
///   two indexes of before the delete: a crash before its first commit), opened again on a thread with a stack
///   of 1 MiB, and what the record says is in the store.
///
/// And the spool (`Durability::None` with pieces on): its records are the same bytes.
///
/// The deepest: a record of spans has 68 levels, a delete by a filter 69. (With the limit of 64 levels for a filter
/// that this change once had, the delete was 133 levels, and the log needed a reader of its own.)
#[test]
fn the_deepest_record_of_each_kind_is_applied_again_after_a_crash() -> Result<()> {
    const BOUND: usize = 100;
    let mut deepest: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut measure = |d: &Path, sub: &str| {
        let records = records(d, sub);
        for r in &records {
            let kind = ["Spans", "Scores", "DeleteTrace", "DropBefore", "Delete", "DeleteOutcome"].into_iter().find(|k| r.starts_with(format!("{{\"{k}\":").as_bytes())).expect("a record of a kind that the test does not know");
            let depth = json_depth(r);
            assert!(depth <= BOUND, "a record of {kind} is {depth} levels deep");
            let e = deepest.entry(kind).or_default();
            *e = (*e).max(depth);
        }
        records.len()
    };
    for cut in [false, true] {
        // 1. The records that wait for the next commit: a crash copy.
        {
            let _together = together();
            let d = dir(&format!("worst-{cut}"));
            testing::READ_BACK.set(cut);
            let st = Store::open(&d, Options { durability: Durability::Disk, pieces: cut, ..opts() })?;
            let mut other = Span::new("other", "s", "k", 2);
            other.user_id = Some("u2".into());
            st.write(vec![other, Span::new("one", "s", "k", 2), Span::new("listed", "s", "k", 2)])?;
            st.commit()?;
            let spans = [deepest_span("written"), deepest_span("replaced")];
            st.write(vec![Span::new("deep", "plain", "k", 4), spans[0].clone()])?;
            st.upsert(vec![spans[1].clone()])?;
            st.upsert(vec![spans[1].clone()])?;
            let mut score = Score::new("deep", "quality", 0.5, 7);
            (score.span_id, score.label, score.comment) = (Some("written".into()), Some("good".into()), Some("c".into()));
            st.write_scores(vec![score.clone(), Score::on_session("s1", "quality", 1.0, 8)])?;
            st.delete_trace("one")?;
            assert_eq!(measure(&d, "wal"), 5, "cut {cut}: the test did not find its records in the log");
            let stopped = d.with_extension("stopped");
            let _ = std::fs::remove_dir_all(&stopped);
            copy_dir(&d, &stopped);
            st.close()?;
            testing::READ_BACK.set(false);
            let again = open_small(&stopped, Options { durability: Durability::Disk, ..opts() }, cut).map_err(|e| Error::InvalidQuery(format!("cut {cut}: the store does not open after a crash: {e}")))?;
            // Which way the open read the records: a store with pieces keeps a reference for each span that it
            // applied again, and reads it back; a store with none keeps no reference.
            assert_eq!(testing::read_back(&again).is_ok(), cut, "cut {cut}: the open did not read the log the way of this case");
            let mut read = again.get_trace("deep")?;
            read.retain(|s| s.span_id != "plain");
            read.sort_by(|a, b| b.span_id.cmp(&a.span_id));
            assert!(read == spans, "cut {cut}: the deepest spans after a crash are not the spans that were written");
            assert_eq!(again.get_scores("deep")?.len(), 1, "cut {cut}: the score");
            assert_eq!((again.get_trace("one")?.len(), again.get_trace("other")?.len()), (0, 1), "cut {cut}: the delete of one trace");
            // The deletes with no filter commit by themselves, as every delete: their records are measured, and
            // that they are applied again is the subject of tests/delete.rs.
            again.delete_traces(&DeleteTraces::UserId("u2".into()))?;
            again.close()?;
            for dir in [&d, &stopped] {
                std::fs::remove_dir_all(dir)?;
            }
        }
        // 2. A delete by the deepest filter of each kind, and a drop by time: a child that stops between the two
        // commits, and its log with the indexes of before the first one.
        let cases: Vec<String> = (0..deepest_filters().len()).map(|i| i.to_string()).chain(["drop".to_string()]).collect();
        for case in cases {
            let d = dir(&format!("worst-child-{cut}-{case}"));
            let before = d.with_extension("before");
            let _ = std::fs::remove_dir_all(&before);
            {
                let _alone = CHILDREN.write().unwrap_or_else(|e| e.into_inner());
                let out = std::process::Command::new(std::env::current_exe()?)
                    .args(["the_deepest_record_child", "--exact", "--test-threads=1", "--nocapture"])
                    .envs([("MAGPIE_DEPTH_CHILD", d.as_os_str()), ("MAGPIE_DEPTH_CASE", case.as_ref()), ("MAGPIE_DEPTH_CUT", if cut { "1".as_ref() } else { "0".as_ref() })])
                    .output()?;
                assert!(!out.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
            }
            let _together = together();
            let what = if case == "drop" { "a drop by time".to_string() } else { format!("a delete by {}", deepest_filters()[case.parse::<usize>().unwrap()].0) };
            // A delete and its outcome (ANU-149: the writer appends it before the first commit); a drop alone.
            let records = if case == "drop" { 1 } else { 2 };
            assert_eq!(measure(&d, "wal"), records, "cut {cut}, {what}: the child left no record of it in the log: the filter was refused");
            // a. A crash BEFORE the first commit of the delete: the two indexes as they were before it (the copy
            // that the child made), with the log of the stopped child. No commit knows the record: the open
            // reads the filter from the log and DOES the delete. (The fifth review: the test once had case b
            // only, where the open finishes a delete that is half committed and passes its record by.)
            std::fs::remove_dir_all(magpiedb::testing::live(&before).join("wal"))?;
            copy_dir(&magpiedb::testing::live(&d).join("wal"), &magpiedb::testing::live(&before).join("wal"));
            assert_eq!(measure(&before, "wal"), records, "cut {cut}, {what}: the copy has not the record");
            // b. The crash of the child: between the two commits of the delete. The open finishes it.
            for (dir, crash) in [(&before, "before its first commit"), (&d, "between its two commits")] {
                let st = open_small(dir, Options { durability: Durability::Disk, ..opts() }, cut).map_err(|e| Error::InvalidQuery(format!("cut {cut}, {what}: it was taken, and the store does not open after a crash {crash}: {e}")))?;
                assert_eq!((st.get_trace("gone")?.len(), st.get_trace("kept")?.len()), (0, 1), "cut {cut}, {what}: it was not done by the open after a crash {crash}");
                st.close()?;
                std::fs::remove_dir_all(dir)?;
            }
        }
    }
    // 3. The spool: a store with no log that makes pieces. Its records of spans are the same bytes, and the commit
    // reads each span back from them.
    {
        let _together = together();
        let d = dir("worst-spool");
        testing::READ_BACK.set(true);
        let st = Store::open(&d, Options { durability: Durability::None, pieces: true, ..opts() })?;
        let spans = [deepest_span("written"), deepest_span("replaced")];
        st.write(vec![spans[0].clone()])?;
        st.upsert(vec![spans[1].clone()])?;
        assert_eq!(measure(&d, "spool"), 2, "the test did not find its records in the spool");
        st.commit()?;
        st.close()?;
        testing::READ_BACK.set(false);
        let again = Store::open(&d, Options { durability: Durability::None, pieces: true, ..opts() })?;
        let mut read = again.get_trace("deep")?;
        read.sort_by(|a, b| b.span_id.cmp(&a.span_id));
        assert!(read == spans, "the deepest spans of a store with a spool");
        again.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    // What was measured (F62): the deepest record of each kind.
    assert_eq!(deepest.into_iter().collect::<Vec<_>>(), [("Delete", 69), ("DeleteOutcome", 2), ("DeleteTrace", 1), ("DropBefore", 1), ("Scores", 3), ("Spans", 68)]);
    Ok(())
}

/// A whole record of the log (a good checksum) that is deeper than the reader of JSON goes stops `open` with an
/// ERROR, the error of `main` ("record N is whole but cannot be read"), and never the process: for 128, 200, 300,
/// 5,000 and 200,000 levels, as events of a span, as `not` and as `and` of a delete by filter, with pieces off
/// and on, with the open on a thread with a stack of 1 MiB. Only an older build, or a file that somebody made,
/// has such a record: no record of this build is deeper than 100 levels.
///
/// Two cases of the fourth review. With the 200-level reader that this change once had: a record of 197 `not`
/// (200 levels) stopped the process at `open` on this stack; and a span with events of 128 levels was opened and
/// came back with NO events. And in a debug build, 128 levels of `not` stopped the process with the reader of
/// `main` too: `open` now reads the log on a thread of its own with a set stack.
#[test]
fn a_record_deeper_than_the_reader_goes_stops_the_open_with_an_error() -> Result<()> {
    let _together = together();
    let span = |events: usize| format!(r#"{{"Spans":{{"replace":false,"spans":[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"events":{}0{}}}]}}}}"#, "[".repeat(events), "]".repeat(events));
    let nots = |n: usize| format!(r#"{{"Delete":{{"filter":{}{{"userId":"nobody"}}{}}}}}"#, r#"{"not":"#.repeat(n), "}".repeat(n));
    let ands = |n: usize| format!(r#"{{"Delete":{{"filter":{}{{"userId":"nobody"}}{}}}}}"#, r#"{"and":["#.repeat(n), "]}".repeat(n));
    let mut cases = vec![("the record of the review: 197 `not`".to_string(), nots(197)), ("the record of the review: events of 128 levels".to_string(), span(128))];
    for levels in [128usize, 200, 300, 5_000, 200_000] {
        cases.push((format!("{levels} levels: events"), span(levels - 1))); // a span alone is `levels` deep: no reader reads it
        cases.push((format!("{levels} levels: `not`"), nots(levels - 3)));
        cases.push((format!("{levels} levels: `and`"), ands((levels - 2) / 2)));
    }
    for cut in [false, true] {
        let d = dir(&format!("too-deep-{cut}"));
        let st = Store::open(&d, Options { pieces: cut, ..opts() })?;
        st.write(vec![Span::new("before", "s", "k", 1)])?;
        st.commit()?;
        st.close()?;
        let log = std::fs::read_dir(magpiedb::testing::live(&d).join("wal"))?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "log")).expect("the store left no log file");
        for (what, body) in &cases {
            assert!(json_depth(body.as_bytes()) >= 128, "{what}");
            // The record after the last commit (number 2), and a good record behind it.
            std::fs::write(&log, [log_record(2, body), log_record(3, r#"{"DeleteTrace":"before"}"#)].concat())?;
            let opened = open_small(&d, opts(), cut).map(|st| st.get_trace("t").map(|t| t.iter().map(|s| s.events.is_some()).collect::<Vec<_>>()));
            let e = match opened {
                Ok(spans) => panic!("cut {cut}, {what}: the store opens; the events of the span are there: {spans:?}"),
                Err(e) => e.to_string(),
            };
            assert!(e.contains("record 2 is whole but cannot be read (recursion limit exceeded"), "cut {cut}, {what}: {e}");
        }
        // Nothing was applied and nothing was lost: with the bad file gone, the store is as it was.
        std::fs::remove_file(&log)?;
        let st = Store::open(&d, Options { pieces: cut, ..opts() })?;
        assert_eq!(st.get_trace("before")?.len(), 1);
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A delete by filter of an OLDER build, from before the rule of 32 levels (the code of `main` had no limit for a
/// filter): its record is in the log and in no commit. The open does not ask the rule of a record that it applies
/// again. It reads what the reader of JSON reads (127 levels: 124 `not`), and does the delete: with 123 `not` every
/// trace whose user is not `nobody` goes, with 124 `not` none. One `not` more is the error of the test above, on
/// `main` too. With pieces off and on. And the record behind the delete is applied too.
///
/// The stack: the open on a thread with 1 MiB, but for 123 and 124 `not` in a debug build 2 MiB (what a thread of
/// Rust has when nobody sets it). Measured (F62): a debug build needs more than 1 MiB for them, a release build
/// at most 1 MiB. It is not the reader of JSON (that has a thread of its own): the open DOES
/// the delete on the thread of its caller, and the plan of a filter calls itself for each level. A filter of this
/// build has at most 32 levels; 64 `not` are done on 1 MiB in both builds.
#[test]
fn a_delete_of_an_older_build_with_a_deeper_filter_is_applied_again() -> Result<()> {
    let _together = together();
    let nots = |n: usize| format!(r#"{{"Delete":{{"filter":{}{{"userId":"nobody"}}{}}}}}"#, r#"{"not":"#.repeat(n), "}".repeat(n));
    for cut in [false, true] {
        for n in [33usize, 64, 123, 124] {
            let d = dir(&format!("old-delete-{cut}-{n}"));
            let st = Store::open(&d, Options { pieces: cut, ..opts() })?;
            st.write(vec![Span::new("before", "s", "k", 1), Span::new("other", "s", "k", 2)])?;
            st.commit()?;
            st.close()?;
            let log = std::fs::read_dir(magpiedb::testing::live(&d).join("wal"))?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "log")).expect("the store left no log file");
            assert_eq!(json_depth(nots(n).as_bytes()), n + 3);
            std::fs::write(&log, [log_record(2, &nots(n)), log_record(3, r#"{"DeleteTrace":"other"}"#)].concat())?;
            let stack = if cfg!(debug_assertions) && n > 64 { 2 << 20 } else { 1 << 20 };
            let st = open_on_stack(stack, &d, opts(), cut).map_err(|e| Error::InvalidQuery(format!("cut {cut}, {n} `not`: the store does not open: {e}")))?;
            assert_eq!((st.get_trace("before")?.len(), st.get_trace("other")?.len()), ((n + 1) % 2, 0), "cut {cut}, {n} `not`");
            st.close()?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    Ok(())
}
