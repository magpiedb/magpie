//! Deletes for privacy (`Store::delete_traces`, `Store::purge_deleted`): what goes, what a crash leaves, and that
//! the bytes leave the disk. The model test (`model.rs`) checks random deletes against a reference.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

const HOUR: i64 = 3_600_000;

fn dir(tag: &str) -> PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-delete-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual(durability: Durability) -> Options {
    Options { commit_interval: None, durability, ..Default::default() }
}

fn span(t: &str, s: &str, parent: Option<&str>, at: i64, user: &str, session: Option<&str>, input: &str) -> Span {
    let mut x = Span::new(t, s, if parent.is_none() { "agent_run" } else { "model_generation" }, at);
    x.parent_span_id = parent.map(Into::into);
    x.user_id = Some(user.into());
    x.session_id = session.map(Into::into);
    x.model = parent.map(|_| "m1".into());
    x.input = input.into();
    x.input_tokens = 3;
    x.ended_at = Some(at + 9);
    x
}

fn words(t: &str) -> Filter {
    Filter { text: Some(Text::words(t)), ..Default::default() }
}

fn user(u: &str) -> Filter {
    Filter { user_id: Some(u.into()), ..Default::default() }
}

/// Everything the store makes from spans agrees with the spans: summaries, counts, saved sums, session rows.
fn whole(st: &Store, ctx: &str) -> Result<()> {
    let all = st.find_traces(&TraceQuery { limit: usize::MAX, ..Default::default() })?;
    assert_eq!((all.count, all.traces.len() as u64), (st.trace_count(), st.trace_count()), "{ctx}: trace list and count");
    let mut by_session: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut spans = 0;
    for t in &all.traces {
        let got = st.get_trace(&t.trace_id)?;
        assert!(!got.is_empty(), "{ctx}: trace {} has a summary and no span", t.trace_id);
        assert_eq!((t.span_count, t.started_at), (got.len() as u64, got.iter().map(|s| s.started_at).min().unwrap()), "{ctx}: summary of {}", t.trace_id);
        spans += t.span_count;
        if let Some(s) = &t.session_id {
            let e = by_session.entry(s.clone()).or_default();
            (e.0, e.1) = (e.0 + 1, e.1 + t.span_count);
        }
    }
    assert_eq!((st.span_count(), st.count(&Filter::default())?), (spans, spans), "{ctx}: spans and summaries");
    // Saved sums: the answer from the saved rows is the answer from the spans (a `not` on a trace id reads the spans).
    let metrics = [Metric::InputTokens, Metric::OutputTokens, Metric::CostNanos, Metric::DurationMs, Metric::ErrorCount];
    let scan = Filter { not: Some(Box::new(Filter { trace_id: Some("no such trace".into()), ..Default::default() })), ..Default::default() };
    for g in [GroupBy::Time { bucket_ms: HOUR }, GroupBy::Field(StrField::Kind), GroupBy::Field(StrField::Model)] {
        let sorted = |f: &Filter| -> Result<Vec<String>> {
            let mut rows: Vec<String> = st.aggregate(f, g.clone(), &metrics)?.iter().map(|r| format!("{r:?}")).collect();
            rows.sort();
            Ok(rows)
        };
        assert_eq!(sorted(&Filter::default())?, sorted(&scan)?, "{ctx}: saved sums by {g:?}");
    }
    let sessions = st.find_sessions(&SessionQuery { limit: usize::MAX, ..Default::default() })?;
    let rows: BTreeMap<String, (u64, u64)> = sessions.sessions.iter().map(|s| (s.session_id.clone(), (s.trace_count, s.span_count))).collect();
    assert_eq!(rows, by_session, "{ctx}: session rows");
    Ok(())
}

/// Three users. `mix` has spans of two users; `ghost` has a score and no span.
fn people(st: &Store) -> Result<()> {
    st.write(vec![span("a1", "r", None, 10, "ann", Some("s1"), "annword one"), span("a1", "c", Some("r"), 20, "ann", Some("s1"), "annchild")])?;
    st.write(vec![span("a2", "r", None, HOUR + 5, "ann", Some("s2"), "annword two")])?;
    st.write(vec![span("mix", "r", None, 30, "bob", Some("s2"), "mixroot"), span("mix", "c", Some("r"), 40, "ann", None, "mixchild")])?;
    st.write(vec![span("b1", "r", None, 50, "bob", Some("s1"), "bobword"), span("b1", "c", Some("r"), 60, "bob", Some("s9"), "bobchild")])?;
    let mut failed = span("b2", "r", None, 2 * HOUR, "bob", Some("s3"), "bobword failed");
    failed.status = Status::Error;
    st.write(vec![failed, span("c1", "r", None, 2 * HOUR + 1, "cat", Some("s4"), "catword"), span("c2", "r", None, 3 * HOUR, "cat", Some("s4"), "catword")])?;
    st.write_scores(["a1", "mix", "b1", "c1", "ghost"].map(|t| Score::new(t, "quality", 0.5, 1)))?;
    Ok(())
}

fn ids(st: &Store) -> Result<Vec<String>> {
    Ok(st.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 100, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect())
}

fn report(traces: u64, spans: u64, scores: u64, r: &DeleteReport) -> bool {
    (r.traces_deleted, r.spans_deleted, r.scores_deleted) == (traces, spans, scores)
}

/// The four ways to name the traces, and the "stated time": when the call returns, no query gives the data.
#[test]
fn delete_by_user_session_filter_and_ids() -> Result<()> {
    let d = dir("ways");
    let st = Store::open(&d, manual(Durability::Os))?;
    people(&st)?; // not committed: the delete commits it first
    let r = st.delete_user("ann")?;
    // a1 and a2 are ann's; `mix` has one span of ann and goes whole, with bob's root span.
    assert!(report(3, 5, 2, &r) && r.segments_touched == 1 && r.segments_with_deleted >= 1, "{r:?}");
    assert_eq!(ids(&st)?, ["b1", "b2", "c1", "c2"]);
    assert_eq!((st.count(&user("ann"))?, st.count(&words("annword"))?, st.count(&words("mixchild"))?, st.count(&words("mixroot"))?), (0, 0, 0, 0));
    assert_eq!(st.search(&words("annchild"), Sort::Newest, 10)?.len(), 0);
    for t in ["a1", "a2", "mix"] {
        assert!(st.get_trace(t)?.is_empty() && st.get_scores(t)?.is_empty(), "{t}");
    }
    assert_eq!((st.get_scores("b1")?.len(), st.get_scores("ghost")?.len(), st.span_count(), st.trace_count()), (1, 1, 5, 4));
    let traces_of = |tf: TraceFilter| -> Result<u64> { Ok(st.find_traces(&TraceQuery { filter: tf, ..Default::default() })?.count) };
    assert_eq!(traces_of(TraceFilter { user_id: Some("ann".into()), ..Default::default() })?, 0);
    assert_eq!(traces_of(TraceFilter { any_score: vec![ScoreFilter { name: "quality".into(), ..Default::default() }], ..Default::default() })?, 2);
    // Sessions: s1 keeps b1 only; s2 (a2 and mix) is gone.
    let s1 = st.get_session("s1")?.expect("s1 stays");
    assert_eq!((s1.session.trace_count, s1.session.span_count, s1.session.user_id.as_deref(), s1.session.first_trace_id.as_str()), (1, 2, Some("bob"), "b1"));
    assert!(st.get_session("s2")?.is_none());
    // Sums from the saved rows: hour 0 has the 2 spans of b1 left, hour 1 has none.
    let per_hour: Vec<(GroupKey, u64, u64)> = st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: HOUR }, &[Metric::InputTokens])?.into_iter().map(|r| (r.key, r.count, r.sums[0])).collect();
    assert_eq!(per_hour, [(GroupKey::Time(0), 2, 6), (GroupKey::Time(2 * HOUR), 2, 6), (GroupKey::Time(3 * HOUR), 1, 3)]);
    whole(&st, "after delete_user")?;

    // A span that comes after the delete stays, also of the same user and trace: the trace starts again.
    st.write(vec![span("a1", "late", None, 70, "ann", None, "annword late")])?;
    st.commit()?;
    assert_eq!((st.count(&user("ann"))?, st.get_trace("a1")?.len(), st.get_scores("a1")?.len()), (1, 1, 0));

    // A session: every trace with a span of it. b1's child is in s9.
    let r = st.delete_session("s9")?;
    assert!(report(1, 2, 1, &r), "{r:?}");
    assert!(st.get_session("s1")?.is_none() && st.get_session("s9")?.is_none());
    // A filter tree: failed traces, or traces of cat that start from 3 h on.
    let tree: DeleteTraces = serde_json::from_str(r#"{"filter": {"or": [{"hasError": true}, {"userId": "cat", "from": 10800000}]}}"#).unwrap();
    let r = st.delete_traces(&tree)?;
    assert!(report(2, 2, 0, &r), "{r:?}");
    assert_eq!(ids(&st)?, ["a1", "c1"]);
    // A list of ids: a trace with spans, one with a score only, one that is not there.
    let r = st.delete_traces(&DeleteTraces::TraceIds(vec!["c1".into(), "ghost".into(), "nope".into()]))?;
    assert!(report(1, 1, 2, &r), "{r:?}");
    assert!(st.get_scores("ghost")?.is_empty() && st.get_scores("c1")?.is_empty());
    whole(&st, "after all deletes")?;
    // Nothing matches: nothing happens. An empty list too.
    assert!(report(0, 0, 0, &st.delete_user("nobody")?) && report(0, 0, 0, &st.delete_traces(&DeleteTraces::TraceIds(vec![]))?));
    // Refused before anything is written: a filter with no condition (every trace), an empty id, an invalid filter.
    let bad = |d: DeleteTraces| matches!(st.delete_traces(&d), Err(Error::InvalidQuery(_)));
    assert!(bad(DeleteTraces::Filter(TraceFilter::default())) && bad(DeleteTraces::UserId(String::new())) && bad(DeleteTraces::SessionId(String::new())));
    assert!(bad(DeleteTraces::Filter(TraceFilter { any_span: vec![Filter { attributes: vec![("a".into(), serde_json::json!([1]))], ..Default::default() }], ..Default::default() })));
    assert_eq!(ids(&st)?, ["a1"]);
    st.close()?;
    // The same after a reopen, for a read-only store too; a read-only store deletes nothing.
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    assert_eq!((ids(&ro)?, ro.span_count()), (vec!["a1".to_string()], 1));
    assert!(matches!(ro.delete_user("ann"), Err(Error::ReadOnly)) && matches!(ro.purge_deleted(), Err(Error::ReadOnly)));
    drop(ro);
    let st = Store::open(&d, manual(Durability::Os))?;
    whole(&st, "reopened")?;
    assert_eq!(ids(&st)?, ["a1"]);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The child half of `crash_between_the_two_commits_of_a_delete`. Does nothing unless that test started it.
#[test]
fn crash_between_the_two_commits_of_a_delete_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_DELETE_CHILD_DIR") else { return Ok(()) };
    testing::CUT_ALL.set(true); // as `dir`
    let durability = match std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    let st = Store::open(&dir, manual(durability))?;
    st.write(vec![span("a0", "r", None, 1, "ann", Some("s1"), "annword zero")])?;
    st.commit()?;
    // Not committed when the delete comes: the delete commits these writes first (that commit is whole), then
    // stops between the two commits of its own commit.
    people(&st)?;
    testing::ABORT_IN_DELETE.store(true, Relaxed);
    let what = match std::env::var("MAGPIE_CHILD_DELETE").as_deref() {
        Ok("filter") => serde_json::from_str(r#"{"filter": {"anySpan": [{"userId": "ann"}]}}"#).unwrap(),
        _ => DeleteTraces::UserId("ann".into()),
    };
    st.delete_traces(&what)?;
    unreachable!("the delete did not stop the process");
}

/// A crash after the traces index committed a delete and before the span index did: open finishes the delete. With
/// every durability the store then holds the writes before the delete and the delete, whole, and goes on working.
/// Also for a delete by filter: it cannot be found again from the filter (the summaries are gone).
#[test]
fn crash_between_the_two_commits_of_a_delete() -> Result<()> {
    for (durability, what) in [("none", "user"), ("os", "user"), ("disk", "user"), ("os", "filter")] {
        let d = dir(&format!("between-{durability}-{what}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["crash_between_the_two_commits_of_a_delete_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_DELETE_CHILD_DIR", &d)
            .env("MAGPIE_CHILD_DURABILITY", durability)
            .env("MAGPIE_CHILD_DELETE", what)
            .output()?;
        assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        // The crash left the two indexes at different commits: a read-only open does not show that state.
        testing::READ_WAIT_MS.store(200, Relaxed);
        assert!(Store::open(&d, Options { read_only: true, ..Default::default() }).is_err(), "{durability}: read-only opened a half-done delete");
        let opts = || manual(if durability == "none" { Durability::None } else { Durability::Os });
        let st = Store::open(&d, opts())?;
        let ctx = format!("{durability} {what}: after the repair");
        // No trace is half there: of ann's four traces no span, no summary, no score; the others have all of theirs.
        assert_eq!(ids(&st)?, ["b1", "b2", "c1", "c2"], "{ctx}");
        assert_eq!((st.span_count(), st.count(&user("ann"))?, st.count(&words("annword"))?, st.count(&words("mixroot"))?), (5, 0, 0, 0), "{ctx}");
        for t in ["a0", "a1", "a2", "mix"] {
            assert!(st.get_trace(t)?.is_empty() && st.get_scores(t)?.is_empty(), "{ctx}: {t}");
        }
        assert_eq!((st.get_trace("b1")?.len(), st.get_scores("b1")?.len(), st.get_scores("ghost")?.len()), (2, 1, 1), "{ctx}");
        assert!(st.get_session("s2")?.is_none(), "{ctx}");
        whole(&st, &ctx)?;
        // The store goes on: a write after the repair gets a record number above the delete's, and survives a reopen.
        st.write(vec![span("a1", "again", None, 3 * HOUR, "ann", None, "laterword")])?;
        st.commit()?;
        st.close()?;
        let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
        assert_eq!((ro.span_count(), ro.trace_count(), ro.count(&words("laterword"))?), (6, 5, 1), "{durability}");
        drop(ro);
        let st = Store::open(&d, opts())?;
        whole(&st, &format!("{durability} {what}: after a reopen"))?;
        assert_eq!((st.span_count(), st.trace_count(), st.count(&user("ann"))?), (6, 5, 1), "{durability}: after a reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A word of 40 letters that no other text of the test holds: the word of this tag (1, 2, ...). The letters are
/// q, x, z, j, v and w, and no four letters in a row come twice, in this word or in the word of a lower tag.
///
/// LZ4 writes a repeat of four bytes as a pointer to the first place, so a word with such a repeat is not in the
/// file as it is, and the raw search (`holding`) does not find it. The words came from the process id before: for
/// 13.6% of the process ids two of the ten words shared four letters, and the test then failed by chance.
fn unique(tag: u8) -> String {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut used: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut word = Vec::new();
    for _ in 0..tag {
        word.clear();
        let mut tries = 0;
        while word.len() < 40 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            word.push(b"qxzjvw"[(x % 6) as usize]);
            // The last four letters must be new. Not new: another letter in this place.
            if word.len() >= 4 && !used.insert(word[word.len() - 4..].to_vec()) {
                word.pop();
                tries += 1;
                assert!(tries < 10_000, "no letter fits after {:?}", String::from_utf8_lossy(&word));
            }
        }
    }
    String::from_utf8(word).unwrap()
}

/// Every file under `root`, with its bytes.
fn files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                _ => out.extend(std::fs::read(e.path()).ok().map(|b| (e.path(), b))), // a file a merge just removed is skipped
            }
        }
    }
    out
}

/// The files under `root` that hold this word of `unique` as it is, by file name ending (`store`, `fast`, `log`, ...).
/// The search is for the word without its first three and last three letters. LZ4 can write the ends of a word as
/// a pointer: in `"comment":"wxx..` the bytes `":"w` are a repeat when another value before it starts with `w`.
/// The 34 letters in the middle have no repeat (`unique`), so they are in the file as they are.
fn holding(root: &Path, needle: &str) -> BTreeSet<String> {
    let n = &needle.as_bytes()[3..needle.len() - 3];
    files(root)
        .into_iter()
        .filter(|(_, bytes)| bytes.windows(n.len()).any(|w| w == n))
        .map(|(p, _)| p.extension().map_or("?".into(), |e| e.to_string_lossy().to_string()))
        .collect()
}

/// How many segments of the store have this term in the dictionary of this field (also when every document with
/// it is deleted). Read with Tantivy, not through the store: the dictionary is an FST, so a search for raw bytes
/// does not see a word in it.
fn segments_with_term(root: &Path, field: &str, value: &str) -> usize {
    let mut n = 0;
    for dir in [root.to_path_buf(), root.join("traces")] {
        let index = magpiedb::internals::open_index(&dir).unwrap();
        let fld = index.schema().get_field(field).unwrap();
        for seg in index.searchable_segments().unwrap() {
            let reader = tantivy::SegmentReader::open(&seg).unwrap();
            n += usize::from(reader.inverted_index(fld).unwrap().terms().get(value.as_bytes()).unwrap().is_some());
        }
    }
    n
}

/// The bytes are gone after `purge_deleted`: no file of the store holds the text, the ids or the words of a deleted
/// span.
///
/// What this test can prove: after the purge, (1) no file under the store folder holds the 40 letters as raw
/// bytes, where before the purge the same search found them (in the log before the commit; in the document store
/// and the columns after it), and (2) no segment's dictionary has the word or the ids as a term, where before the
/// purge they were there. With LZ4 a word with no repeat is stored as it is, so the raw search sees the document
/// store; zstd codes letters in bits, so with zstd the raw search cannot see it and only (2) and the columns count.
/// What it cannot prove: that the drive no longer has the bytes in freed blocks (the file system's job), and that
/// no other process holds an old file open.
#[test]
fn the_bytes_are_gone_after_a_purge() -> Result<()> {
    for compression in [Compression::Lz4, Compression::Zstd(3)] {
        let lz4 = compression == Compression::Lz4;
        let d = dir(if lz4 { "bytes-lz4" } else { "bytes-zstd" });
        let st = Store::open(&d, Options { compression, ..manual(Durability::Os) })?;
        let [text, out, uid, tid, sid, attr, comment, keep] = [1, 2, 3, 4, 5, 6, 7, 8].map(unique);
        // 300 spans of other users around it, in 3 commits: the segments have live documents to write again.
        let others = |from: i64| -> Vec<Span> { (from..from + 100).map(|i| span(&format!("k{i}"), "r", None, i, "keeper", Some("ks"), &format!("{keep} n{i}"))).collect() };
        st.write(others(0))?;
        st.commit()?;
        let mut gone = span(&tid, "r", None, 500, &uid, Some(&sid), &format!("before {text} after"));
        gone.output = format!("answer {out}");
        gone.attributes = Some(serde_json::json!({ "secret": attr }));
        st.write(vec![gone, span(&tid, "c", Some("r"), 501, "keeper", None, "a span of another user in the same trace")])?;
        st.write(others(100))?;
        st.write_scores(vec![Score { comment: Some(comment.clone()), ..Score::new(&tid, "quality", 1.0, 5) }])?;
        let secrets = [&text, &out, &uid, &tid, &sid, &attr, &comment];
        // Before the commit the span is in the write log, as JSON.
        for s in secrets {
            assert!(holding(&d, s).contains("log"), "{s} is not in the log before the commit");
        }
        st.commit()?;
        st.write(others(200))?;
        st.commit()?;
        // After the commit: no log file holds it. The segment files do.
        for s in secrets {
            assert!(!holding(&d, s).contains("log"), "{s} is in a log file after the commit");
        }
        if lz4 {
            assert!(holding(&d, &text).contains("store") && holding(&d, &comment).contains("store"), "the raw search does not see the document store");
        }
        // The summary of the trace keeps the start of its input and output (the previews): a second copy of the
        // text, in the traces index. The purge must take it off the disk too.
        if lz4 {
            let traces = magpiedb::testing::live(&d).join("traces");
            assert!(holding(&traces, &text).contains("store") && holding(&traces, &out).contains("store"), "the raw search does not see the previews in the summary");
        }
        assert_eq!((segments_with_term(&d, "input", &text), segments_with_term(&d, "user_id", &uid), segments_with_term(&d, "trace_id", &tid)), (1, 1, 2));

        let r = st.delete_user(&uid)?;
        assert!(report(1, 2, 1, &r) && r.segments_with_deleted >= 2, "{r:?}");
        assert_eq!((st.count(&words(&text))?, st.count(&user(&uid))?, st.get_trace(&tid)?.len(), st.get_scores(&tid)?.len()), (0, 0, 0, 0));
        // The delete's own log record names the user: it went with the delete's commit.
        assert!(!holding(&d, &uid).contains("log"), "the delete's record is still in the log");
        // No query gives the span, but its bytes are still on disk: this is what the purge is for.
        if lz4 {
            assert!(holding(&d, &text).contains("store"), "the text left the document store without a purge");
            assert!(holding(&magpiedb::testing::live(&d).join("traces"), &text).contains("store"), "the preview left the traces index without a purge");
        }
        assert!(segments_with_term(&d, "input", &text) == 1 && segments_with_term(&d, "user_id", &uid) == 1, "the words left the dictionaries without a purge");

        let p = st.purge_deleted()?;
        assert!(p.segments_rewritten >= 2 && p.docs_removed >= 4 && p.segments_with_deleted == 0, "{p:?}");
        assert!(st.segments()?.iter().all(|s| s.deleted_docs == 0), "{:?}", st.segments()?);
        for s in secrets {
            assert_eq!(holding(&d, s), BTreeSet::new(), "{s} is still in a file after the purge");
        }
        for (field, value) in [("input", &text), ("output", &out), ("user_id", &uid), ("trace_id", &tid), ("session_id", &sid), ("tr_id", &tid), ("tr_user", &uid), ("tr_session", &sid), ("ss_id", &sid)] {
            assert_eq!(segments_with_term(&d, field, value), 0, "{field} still has the term after the purge");
        }
        // `delete_trace` (no commit of its own) and the commit record. The record of the commit that deleted the
        // trace names the trace and holds its scores as they were, to take the commit back after a crash. The
        // purge commits first, so that record is replaced, and then removed with the other deleted documents.
        let [tid2, comment2] = [9, 10].map(unique);
        st.write(vec![span(&tid2, "r", None, 600, "keeper", None, "soon gone")])?;
        st.write_scores(vec![Score { comment: Some(comment2.clone()), ..Score::new(&tid2, "quality", 1.0, 6) }])?;
        st.commit()?;
        st.delete_trace(&tid2)?;
        st.commit()?;
        assert!(st.get_trace(&tid2)?.is_empty() && st.get_scores(&tid2)?.is_empty());
        if lz4 {
            assert!(holding(&d, &comment2).contains("store"), "the raw search does not see the score's comment before the purge");
        }
        let p = st.purge_deleted()?;
        assert_eq!(p.segments_with_deleted, 0, "{p:?}");
        for s in [&tid2, &comment2] {
            assert_eq!(holding(&d, s), BTreeSet::new(), "{s} is still in a file after the purge");
        }
        assert_eq!((segments_with_term(&d, "trace_id", &tid2), segments_with_term(&d, "tr_id", &tid2)), (0, 0));
        // What stays is all there, and a second purge has nothing to do in the span index.
        assert_eq!((st.count(&words(&keep))?, st.span_count(), st.trace_count()), (300, 300, 300));
        whole(&st, "after the purge")?;
        let again = st.purge_deleted()?;
        assert!(again.docs_removed <= 1 && again.docs_rewritten == 0 && again.segments_with_deleted == 0, "at most the commit record of the commit before: {again:?}");
        st.close()?;
        let st = Store::open(&d, manual(Durability::Os))?;
        assert_eq!((st.count(&words(&keep))?, st.span_count(), st.count(&user(&uid))?), (300, 300, 0));
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    // With pieces on and forced rebuilds, for each durability (docs/DESIGN-PIECES.md 12.3; ANU-72 change 3a-2).
    for durability in [Durability::Os, Durability::Disk, Durability::None] {
        bytes_gone_with_rebuilds(durability)?;
    }
    Ok(())
}

/// A long text of made-up words (the cutter cuts it, `crates/core/docs/agent-pieces.md`) with each of `secrets` as
/// a word in it, at a place of its own. `often`: this word comes after every 12 words too, so that it is at a cut.
fn long_with(seed: u64, secrets: &[&str], often: Option<&str>) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = String::new();
    for i in 0..600 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push_str(&format!("w{} ", x % 5000));
        if let Some(secret) = secrets.get(i / 100).filter(|_| i % 100 == 50) {
            out.push_str(&format!("{secret} "));
        }
        if let Some(word) = often.filter(|_| i % 12 == 11) {
            out.push_str(&format!("{word} "));
        }
    }
    format!("{out}...\n\n")
}

/// `the_bytes_are_gone_after_a_purge` for a store that cuts its long texts and rebuilds every hour that a commit
/// writes to (the test hook `testing::DIRTY`), with a write log (`Os`, `Disk`) or with a spool (`None`). The places
/// of the design's 12.3 that exist before the pointers (gate 3b). The mark is on from the open, so every document
/// of this store is written whole at its commit: it stores NO piece and no end bytes (the limit of F63). The
/// secrets in stored pieces: `the_bytes_of_stored_pieces_are_gone_after_a_purge`. The secret is:
/// - `own`: in a document that a rebuild wrote again, and so in its old copy, a dead document;
/// - `cut`: in a text where the cutter has the word as the last word before a cut or the first after one (the
///   rebuild writes that text whole);
/// - `old`: in an old version that an `upsert` replaced (a dead document);
/// - `pend`: in a span that was accepted and not committed when the delete came: in the write log or the spool;
/// - the user id and the trace id.
/// After `delete_user` and `purge_deleted`: no segment has a deleted document, no file of the store folder holds a
/// secret (the folders of the log and of the spool are read too: `holding` reads every folder), and no word list
/// has one.
fn bytes_gone_with_rebuilds(durability: Durability) -> Result<()> {
    let ctx = format!("pieces and forced rebuilds, {durability:?}");
    let d = dir(&format!("bytes-rebuild-{durability:?}"));
    let dirty_was = testing::DIRTY.replace(1);
    let st = Store::open(&d, Options { compression: Compression::Lz4, pieces: true, ..manual(durability) });
    testing::DIRTY.set(dirty_was);
    let st = st?;
    let [own, cut, old, pend, uid, tid, keep] = [11, 12, 13, 14, 15, 16, 17].map(unique);
    let text_secrets = [&own, &cut, &old, &pend];
    let others = |from: i64| -> Vec<Span> { (from..from + 100).map(|i| span(&format!("k{i}"), "r", None, i, "keeper", Some("ks"), &format!("{keep} n{i}"))).collect() };
    st.write(others(0))?;
    st.commit()?;
    // The cut: a piece of the text ends with the word, or starts with it.
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let at_a_cut = |text: &str, pieces: &[(usize, u32)]| pieces.len() >= 4 && pieces[..pieces.len() - 1].iter().any(|(end, _)| text[..*end].trim_end().ends_with(cut.as_str()) || text[*end..].trim_start().starts_with(cut.as_str()));
    let text = (1..200).map(|seed| long_with(seed, &[&own], Some(&cut))).find(|t| at_a_cut(t, &cutter.cut(t).pieces)).expect("a text with a cut next to the word");
    st.write(vec![span(&tid, "r", None, 500, &uid, None, &text), span(&tid, "v", Some("r"), 501, &uid, None, &long_with(2, &[&old], None))])?;
    st.write(others(100))?;
    // Accepted and not committed: in the write log, or in the spool.
    for s in [&own, &cut, &old] {
        assert!(holding(&d, s).contains("log"), "{ctx}: {s} is in no file of the log or the spool before the commit");
    }
    assert_eq!(magpiedb::testing::live(&d).join("spool").exists(), durability == Durability::None, "{ctx}: the spool folder");
    st.commit()?;
    // The second commit: a new span of the trace, and a new version of v without the secret. The hour of the
    // trace is rebuilt: r is copied into a new document (its old copy is a dead document), the old v is dead too.
    let before = testing::rebuild_counts(&st);
    st.write(vec![span(&tid, "c", Some("r"), 502, "keeper", None, "a span of another user in the same trace")])?;
    st.upsert(vec![span(&tid, "v", Some("r"), 501, &uid, None, &long_with(3, &[], None))])?;
    st.write(others(200))?;
    st.commit()?;
    let rebuilt = testing::rebuild_counts(&st);
    assert!(rebuilt[2] - before[2] == 1 && rebuilt[3] - before[3] >= 2, "{ctx}: the rebuild copied r and wrote the pending spans: {rebuilt:?}");
    for s in [&own, &cut, &old] {
        assert!(!holding(&d, s).contains("log"), "{ctx}: {s} is in a file of the log or the spool after the commit");
    }
    assert!(st.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs >= 2), "{ctx}: the old copies are not dead documents of a segment: {:?}", st.segments()?);
    // `old` is in no live document: only the dead one holds it, and its bytes are still on disk.
    assert_eq!(st.count(&words(&old))?, 0);
    assert!(holding(&d, &old).contains("store") && holding(&d, &own).contains("store"), "{ctx}: the raw search does not see the document store");
    assert!(segments_with_term(&d, "input", &own) >= 1 && segments_with_term(&d, "input", &old) >= 1 && segments_with_term(&d, "input", &cut) >= 1);
    // A span that is not committed when the delete comes.
    st.write(vec![span(&tid, "p", Some("r"), 503, &uid, None, &long_with(4, &[&pend], None))])?;
    assert!(holding(&d, &pend).contains("log"), "{ctx}: the pending span is in no file of the log or the spool");

    let r = st.delete_user(&uid)?;
    assert!(report(1, 4, 0, &r), "{ctx}: {r:?}");
    assert_eq!((st.count(&user(&uid))?, st.get_trace(&tid)?.len()), (0, 0));
    assert!(!holding(&d, &pend).contains("log") && !holding(&d, &uid).contains("log"), "{ctx}: a file of the log or the spool holds the span, or the record of the delete, after the delete");
    // (The segment of the commit before the delete held only spans of this trace: it went as a whole file. The
    // old copies of the two rebuilds are dead documents of segments with live spans of other users.)
    assert!(holding(&d, &own).contains("store") && holding(&d, &old).contains("store"), "{ctx}: the old copies left the document store without a purge");
    let p = st.purge_deleted()?;
    assert!(p.segments_with_deleted == 0 && p.docs_removed >= 4, "{ctx}: {p:?}");
    assert!(st.segments()?.iter().all(|s| s.deleted_docs == 0), "{ctx}: {:?}", st.segments()?);
    for s in text_secrets.into_iter().chain([&uid, &tid]) {
        assert_eq!(holding(&d, s), BTreeSet::new(), "{ctx}: {s} is still in a file after the purge");
    }
    for (field, value) in [("input", &own), ("input", &cut), ("input", &old), ("input", &pend), ("user_id", &uid), ("trace_id", &tid), ("tr_id", &tid), ("tr_user", &uid)] {
        assert_eq!(segments_with_term(&d, field, value), 0, "{ctx}: {field} still has the term after the purge");
    }
    assert_eq!((st.count(&words(&keep))?, st.span_count(), st.trace_count()), (300, 300, 300), "{ctx}");
    whole(&st, &ctx)?;
    st.close()?;
    for sub in ["wal", "spool"] {
        let left: u64 = std::fs::read_dir(magpiedb::testing::live(&d).join(sub)).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        assert_eq!(left, 0, "{ctx}: bytes in {sub}/ after the close");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The secrets of a STORED PIECE are gone after a purge (a precondition of gate 3b: docs/DESIGN-PIECES.md, F63
/// "Limit (the review of part 2)"). For `Os`, `Disk` and `None` (the spool), with LZ4 so that a raw search of the
/// files sees the stored text.
#[test]
fn the_bytes_of_stored_pieces_are_gone_after_a_purge() -> Result<()> {
    for durability in [Durability::Os, Durability::Disk, Durability::None] {
        bytes_of_stored_pieces_gone(durability)?;
    }
    Ok(())
}

/// The text of a stored value that `testing::documents` shows as `Str("..")`, with the escapes of Rust.
fn shown_text(shown: &str) -> &str {
    shown.strip_prefix("Str(\"").and_then(|s| s.strip_suffix("\")")).unwrap_or_else(|| panic!("a text field holds {shown:?}"))
}

/// 1. The cut on and the dirty mark OFF: the documents are committed as the write path makes them, with pieces and
///    end bytes. The test reads the stored values (`testing::documents`, `testing::pieces_of`): the secret `own` is
///    inside one stored piece (words before and after it in that value), `cut` is the last word of a piece or the
///    first of one, `old` is inside a piece of a span that an `upsert` replaces later.
/// 2. Then the mark on (`testing::dirty`), more spans to the hour of the trace, a commit: the rebuild copies the
///    committed document whole, and its old copy, with the pieces, is a dead document of a segment with live
///    documents of other users; the old version of the `upsert` too.
/// 3. `delete_user` and `purge_deleted`: no segment has a deleted document, no file of the store folder (the log
///    and the spool too) holds a secret, and no word list has one.
fn bytes_of_stored_pieces_gone(durability: Durability) -> Result<()> {
    let ctx = format!("stored pieces, then forced rebuilds, {durability:?}");
    let d = dir(&format!("bytes-pieces-{durability:?}"));
    let dirty_was = testing::DIRTY.replace(0);
    let st = Store::open(&d, Options { compression: Compression::Lz4, pieces: true, ..manual(durability) });
    testing::DIRTY.set(dirty_was);
    let st = st?;
    // The tags of the first store of `the_bytes_are_gone_after_a_purge`: a store of its own (`unique` has no word
    // after tag 17).
    let [own, cut, old, uid, tid, keep] = [1, 2, 3, 4, 5, 6].map(unique);
    let others = |from: i64| -> Vec<Span> { (from..from + 100).map(|i| span(&format!("k{i}"), "r", None, i, "keeper", Some("ks"), &format!("{keep} n{i}"))).collect() };
    st.write(others(0))?;
    st.commit()?;
    // A text where the cutter puts `cut` next to a cut. Only to choose the text: what was stored is read below.
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let at_a_cut = |text: &str, pieces: &[(usize, u32)]| pieces.len() >= 4 && pieces[..pieces.len() - 1].iter().any(|(end, _)| text[..*end].trim_end().ends_with(cut.as_str()) || text[*end..].trim_start().starts_with(cut.as_str()));
    let text = (1..200).map(|seed| long_with(seed, &[&own], Some(&cut))).find(|t| at_a_cut(t, &cutter.cut(t).pieces)).expect("a text with a cut next to the word");
    let old_text = long_with(2, &[&old], None);
    // Live documents of other users in the same commit: the segment stays when the trace's documents die.
    st.write(vec![span(&tid, "r", None, 500, &uid, None, &text), span(&tid, "v", Some("r"), 501, &uid, None, &old_text)])?;
    st.write(others(100))?;
    for s in [&own, &cut, &old] {
        assert!(holding(&d, s).contains("log"), "{ctx}: {s} is in no file of the log or the spool before the commit");
    }
    assert_eq!(magpiedb::testing::live(&d).join("spool").exists(), durability == Durability::None, "{ctx}: the spool folder");
    st.commit()?;

    // 1. What is stored: pieces and end bytes, the secrets in them.
    let pieces = testing::pieces_of(&st)?;
    for (id, written) in [("r", &text), ("v", &old_text)] {
        let p = pieces.iter().find(|p| p.trace_id == tid && p.span_id == id).unwrap_or_else(|| panic!("{ctx}: span {id} is not live"));
        let t = &p.texts[0];
        // For F63: `cargo test --release -p magpiedb --test delete the_bytes_of_stored_pieces -- --nocapture`.
        eprintln!("{ctx}: span {id}: {} own pieces in {} values, {} end bytes", t.own.len(), t.values.len(), t.end.len());
        assert!(t.own.len() >= 2 && t.values.len() >= 2 && !t.end.is_empty(), "{ctx}: span {id} stored no pieces: {} own, {} values, {} end bytes", t.own.len(), t.values.len(), t.end.len());
        assert_eq!(t.values.iter().sum::<usize>() + t.end.len(), written.len(), "{ctx}: span {id}: the stored values and end bytes are not the text");
    }
    let docs = testing::documents(&st)?;
    let stored = |id: &str, field: &str| -> Vec<String> {
        let d = docs.iter().find(|d| d.trace_id == tid && d.span_id == id).unwrap_or_else(|| panic!("{ctx}: no document of span {id}"));
        d.stored.iter().filter(|(n, _)| n == field).map(|(_, v)| shown_text(v).to_string()).collect()
    };
    for (id, written, secret) in [("r", &text, &own), ("v", &old_text, &old)] {
        let (values, end) = (stored(id, "input"), stored(id, "r_in_end"));
        // The values and the end bytes, one after the other, are the text: they are its pieces.
        assert_eq!(values.concat() + &end.concat(), format!("{written:?}").trim_matches('"'), "{ctx}: span {id}: the stored values are not the pieces of the text");
        assert!(values.len() >= 2 && end.len() == 1, "{ctx}: span {id}: {} values, {} end values", values.len(), end.len());
        // Inside one piece: a word before it and one after it in the same value.
        assert!(values.iter().any(|v| v.contains(&format!(" {secret} "))), "{ctx}: span {id}: {secret} is inside no stored piece");
    }
    let values = stored("r", "input");
    let n = values.len();
    assert!(
        values[..n - 1].iter().any(|v| v.trim_end().ends_with(cut.as_str())) || values[1..].iter().any(|v| v.trim_start().starts_with(cut.as_str())),
        "{ctx}: {cut} is next to no cut of the stored pieces"
    );
    assert!(holding(&d, &own).contains("store") && holding(&d, &cut).contains("store") && holding(&d, &old).contains("store"), "{ctx}: the raw search does not see the stored pieces");
    assert!([&own, &cut, &old].iter().all(|s| segments_with_term(&d, "input", s) == 1), "{ctx}: the word lists of the pieces");
    assert_eq!(testing::rebuild_counts(&st)[1], 0, "{ctx}: a rebuild before the mark");

    // 2. The mark on: the next commit rebuilds the hour of the trace. r is copied whole, its old copy (with the
    // pieces) dies; the old v (with the pieces) dies by the `upsert`.
    let before = testing::rebuild_counts(&st);
    assert_eq!(testing::dirty(&st, 1), 0);
    st.write(vec![span(&tid, "c", Some("r"), 502, "keeper", None, "a span of another user in the same trace")])?;
    st.upsert(vec![span(&tid, "v", Some("r"), 501, &uid, None, &long_with(3, &[], None))])?;
    st.write(others(200))?;
    st.commit()?;
    let rebuilt = testing::rebuild_counts(&st);
    assert!(rebuilt[2] - before[2] == 1 && rebuilt[3] - before[3] >= 2, "{ctx}: the rebuild copied r and wrote the pending spans: {rebuilt:?}");
    let r = testing::pieces_of(&st)?.into_iter().find(|p| p.trace_id == tid && p.span_id == "r").expect("r is live");
    assert!(r.texts[0].own.is_empty() && r.texts[0].values.len() == 1 && r.texts[0].end.is_empty(), "{ctx}: the copy of r is not whole: {:?}", (r.texts[0].own.len(), &r.texts[0].values, r.texts[0].end.len()));
    assert!(st.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs >= 2), "{ctx}: the old copies with pieces are not dead documents of a segment: {:?}", st.segments()?);
    assert_eq!(st.count(&words(&old))?, 0);
    for s in [&own, &cut, &old] {
        assert!(!holding(&d, s).contains("log"), "{ctx}: {s} is in a file of the log or the spool after the commit");
    }

    // 3. Delete and purge.
    let r = st.delete_user(&uid)?;
    assert!(report(1, 3, 0, &r), "{ctx}: {r:?}");
    assert_eq!((st.count(&user(&uid))?, st.get_trace(&tid)?.len()), (0, 0));
    assert!(!holding(&d, &uid).contains("log"), "{ctx}: the record of the delete is in a file of the log after the delete");
    assert!(holding(&d, &own).contains("store") && holding(&d, &old).contains("store"), "{ctx}: the old copies left the document store without a purge");
    let p = st.purge_deleted()?;
    assert!(p.segments_with_deleted == 0 && p.docs_removed >= 5, "{ctx}: {p:?}");
    assert!(st.segments()?.iter().all(|s| s.deleted_docs == 0), "{ctx}: {:?}", st.segments()?);
    for s in [&own, &cut, &old, &uid, &tid] {
        assert_eq!(holding(&d, s), BTreeSet::new(), "{ctx}: {s} is still in a file after the purge");
    }
    for (field, value) in [("input", &own), ("input", &cut), ("input", &old), ("user_id", &uid), ("trace_id", &tid), ("tr_id", &tid), ("tr_user", &uid)] {
        assert_eq!(segments_with_term(&d, field, value), 0, "{ctx}: {field} still has the term after the purge");
    }
    assert_eq!((st.count(&words(&keep))?, st.span_count(), st.trace_count()), (300, 300, 300), "{ctx}");
    whole(&st, &ctx)?;
    st.close()?;
    for sub in ["wal", "spool"] {
        let left: u64 = std::fs::read_dir(magpiedb::testing::live(&d).join(sub)).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        assert_eq!(left, 0, "{ctx}: bytes in {sub}/ after the close");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Deletes and purges race with writes from other threads: each call sees a store that is whole, and at the end
/// everything made from spans agrees with the spans and no deleted document is left in a file.
#[test]
fn deletes_and_purges_race_with_writes() -> Result<()> {
    let d = dir("race");
    let st = Store::open(&d, Options { commit_interval: Some(std::time::Duration::from_millis(5)), max_queued_bytes: 4096, final_segment_bytes: 1, ..manual(Durability::Os) })?;
    const TRACES: i64 = 150;
    std::thread::scope(|sc| -> Result<()> {
        // 3 writers. Trace i of writer w is of user `u<i % 5>`; its second span comes in a second call (an upsert).
        let writers: Vec<_> = (0..3)
            .map(|w| {
                let st = &st;
                sc.spawn(move || -> Result<()> {
                    for i in 0..TRACES {
                        let (t, u) = (format!("w{w}-{i}"), format!("u{}", i % 5));
                        st.write(vec![span(&t, "r", None, (i % 6) * HOUR + i, &u, Some(&format!("s{w}-{}", i % 7)), "raceword")])?;
                        st.write_scores(vec![Score::new(&t, "q", 0.5, i)])?;
                        st.upsert(vec![span(&t, "c", Some("r"), (i % 6) * HOUR + i + 1, &u, None, "raceword")])?;
                    }
                    Ok(())
                })
            })
            .collect();
        for round in 0..20 {
            let u = format!("u{}", round % 2); // u0 and u1 go again and again
            st.delete_user(&u)?;
            // Writes go on, so new spans of the user can be there by now; but a trace is never half deleted.
            for t in st.find_traces(&TraceQuery { filter: TraceFilter { user_id: Some(u.clone()), ..Default::default() }, limit: 5, ..Default::default() })?.traces {
                assert!(t.span_count >= 1, "{t:?}");
            }
            if round % 5 == 4 {
                st.purge_deleted()?;
            }
        }
        writers.into_iter().try_for_each(|w| w.join().unwrap())
    })?;
    let (a, b) = (st.delete_user("u0")?, st.delete_user("u1")?);
    assert_eq!((st.count(&user("u0"))?, st.count(&user("u1"))?, a.segments_with_deleted > 0 || b.segments_with_deleted > 0), (0, 0, true));
    // What must be left is known: every trace of u2, u3 and u4, with both spans and its score.
    let want: u64 = 3 * (0..TRACES).filter(|i| i % 5 >= 2).count() as u64;
    assert_eq!((st.trace_count(), st.span_count(), st.count(&words("raceword"))?), (want, 2 * want, 2 * want));
    whole(&st, "after the race")?;
    assert!(st.get_scores("w0-0")?.is_empty() && st.get_scores("w0-2")?.len() == 1);
    let p = st.purge_deleted()?;
    assert!(p.segments_with_deleted == 0 && st.segments()?.iter().all(|s| s.deleted_docs == 0), "{p:?} {:?}", st.segments()?);
    whole(&st, "after the last purge")?;
    assert_eq!((st.trace_count(), st.span_count()), (want, 2 * want));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The secrets of POINTERS are gone after a purge (docs/DESIGN-PIECES.md 12.3; ANU-72 change 3b-2), for `Os`,
/// `Disk` and `None` (the spool), with LZ4 so that a raw search of the files sees the stored text. The writer makes
/// the pointers (pieces on, no dirty mark). Span r owns a text; span p of the same trace and hour sends it again
/// with more after it, so p points to the pieces of r. The secret is:
/// - `preview`: the first word of the text: in r's first piece and in p's stored preview (`pv_in`: a pointer starts
///   at character 0);
/// - `pointed`: inside a piece of r that p points to;
/// - `wonly`: in a piece of r that p points to and not in p's own text: a word of p's W (`w_in`);
/// - `stitched`: after every 12 words, so that it is in the stitch of a seam of p (`x_in`);
/// - `pend`: in a span with pointers that was accepted and not committed when the delete came (the log, the spool);
/// - the user id and the trace id.
/// Then an `upsert` of p with another end: the old p, with its pointer fields, is a dead document. After
/// `delete_user` and `purge_deleted`: no segment has a deleted document, no file holds a secret, and no word list
/// has one: the text fields, W, the stitches.
#[test]
fn the_bytes_of_pointed_pieces_are_gone_after_a_purge() -> Result<()> {
    for durability in [Durability::Os, Durability::Disk, Durability::None] {
        bytes_of_pointed_pieces_gone(durability)?;
    }
    Ok(())
}

fn bytes_of_pointed_pieces_gone(durability: Durability) -> Result<()> {
    let ctx = format!("pointed pieces, {durability:?}");
    let d = dir(&format!("bytes-pointers-{durability:?}"));
    let dirty_was = testing::DIRTY.replace(0);
    let st = Store::open(&d, Options { compression: Compression::Lz4, pieces: true, ..manual(durability) });
    testing::DIRTY.set(dirty_was);
    let st = st?;
    // A store of its own: the tags of the first store of `the_bytes_are_gone_after_a_purge` (`unique` has no word
    // after tag 17).
    let [preview, pointed, wonly, stitched, pend, uid, tid, keep] = [1, 2, 3, 4, 5, 6, 7, 8].map(unique);
    let others = |from: i64| -> Vec<Span> { (from..from + 100).map(|i| span(&format!("k{i}"), "r", None, i, "keeper", Some("ks"), &format!("{keep} n{i}"))).collect() };
    st.write(others(0))?;
    st.commit()?;
    let owned = format!("{preview} {}", long_with(7, &[&pointed, &wonly], Some(&stitched)));
    let again = |seed: u64| format!("{owned}{}", long_with(seed, &[], None));
    st.write(vec![span(&tid, "r", None, 500, &uid, None, &owned), span(&tid, "p", Some("r"), 501, &uid, None, &again(30))])?;
    st.write(others(100))?;
    st.commit()?;

    // What is stored: p points to r, with W, a stitch and a stored preview that hold the secrets.
    let pieces = testing::pieces_of(&st)?;
    let p = pieces.iter().find(|p| p.trace_id == tid && p.span_id == "p").expect("p is live");
    let t = &p.texts[0];
    assert!(t.has_recipe && !p.pointers.is_empty(), "{ctx}: p has no pointer");
    assert!(t.words.contains(&wonly) && t.words.contains(&pointed), "{ctx}: the W of p has not the words of the pieces it points to ({} words)", t.words.len());
    assert!(!t.stitches.is_empty(), "{ctx}: p has no stitch");
    assert!(t.preview.as_ref().is_some_and(|pv| pv.starts_with(&preview)), "{ctx}: p has no stored preview with the first word");
    for (field, value) in [("input", &pointed), ("input", &wonly), ("input", &preview), ("w_in", &wonly), ("w_in", &pointed), ("x_in", &stitched)] {
        assert!(segments_with_term(&d, field, value) >= 1, "{ctx}: {field} has not the term before the delete");
    }
    assert!(holding(&d, &preview).contains("store") && holding(&d, &pointed).contains("store"), "{ctx}: the raw search does not see the stored text");
    assert_eq!(st.get_span(&tid, "p")?.map(|s| s.input), Some(again(30)), "{ctx}: the text of p");

    // A new version of p: the old one, with its pointer fields, dies.
    st.upsert(vec![span(&tid, "p", Some("r"), 501, &uid, None, &again(31))])?;
    st.write(others(200))?;
    st.commit()?;
    assert!(st.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs >= 1), "{ctx}: the old p is not a dead document: {:?}", st.segments()?);
    assert_eq!(st.get_span(&tid, "p")?.map(|s| s.input), Some(again(31)), "{ctx}: the text of the new p");
    // Accepted and not committed when the delete comes: a span that would point to r.
    st.write(vec![span(&tid, "q", Some("r"), 502, &uid, None, &format!("{owned}{pend} {}", long_with(32, &[], None)))])?;
    assert!(holding(&d, &pend).contains("log"), "{ctx}: the pending span is in no file of the log or the spool");

    let r = st.delete_user(&uid)?;
    assert!(report(1, 3, 0, &r), "{ctx}: {r:?}");
    assert_eq!((st.count(&user(&uid))?, st.get_trace(&tid)?.len()), (0, 0));
    let p = st.purge_deleted()?;
    assert!(p.segments_with_deleted == 0 && p.docs_removed >= 3, "{ctx}: {p:?}");
    assert!(st.segments()?.iter().all(|s| s.deleted_docs == 0), "{ctx}: {:?}", st.segments()?);
    for s in [&preview, &pointed, &wonly, &stitched, &pend, &uid, &tid] {
        assert_eq!(holding(&d, s), BTreeSet::new(), "{ctx}: {s} is still in a file after the purge");
    }
    for field in ["input", "output", "w_in", "w_out", "x_in", "x_out"] {
        for value in [&preview, &pointed, &wonly, &stitched, &pend] {
            assert_eq!(segments_with_term(&d, field, value), 0, "{ctx}: {field} still has a term after the purge");
        }
    }
    for (field, value) in [("user_id", &uid), ("trace_id", &tid), ("tr_id", &tid), ("tr_user", &uid)] {
        assert_eq!(segments_with_term(&d, field, value), 0, "{ctx}: {field} still has the term after the purge");
    }
    assert_eq!((st.count(&words(&keep))?, st.span_count(), st.trace_count()), (300, 300, 300), "{ctx}");
    whole(&st, &ctx)?;
    st.close()?;
    for sub in ["wal", "spool"] {
        let left: u64 = std::fs::read_dir(magpiedb::testing::live(&d).join(sub)).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        assert_eq!(left, 0, "{ctx}: bytes in {sub}/ after the close");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A deleted span leaves the disk after a few small commits, with no purge (D703). The merge rule does not write a large
/// segment again for a few new spans, but a deleted span in it is a reason to. Without that exception this one waits for
/// 1,500 new spans.
#[test]
fn a_deleted_span_leaves_the_disk_with_few_new_spans() -> Result<()> {
    let d = dir("few-new");
    let st = Store::open(&d, manual(Durability::None))?;
    let one = |i: i64| span(&format!("t{i}"), "s", None, i, "u", None, "a short text");
    st.write((0..3_000).map(one).collect::<Vec<_>>())?;
    st.commit()?;
    let first = || -> Result<Option<SegmentInfo>> { Ok(st.segments()?.into_iter().find(|s| s.index == "spans" && s.from == Some(0))) };
    let id = first()?.expect("the first segment").id;
    let mut n = 3_000;
    let mut commit = || -> Result<()> {
        st.write(vec![one(n)])?;
        n += 1;
        st.commit()?;
        std::thread::sleep(std::time::Duration::from_millis(5)); // most merges end here; none has to
        Ok(())
    };
    for _ in 0..40 {
        commit()?;
    }
    assert_eq!(first()?.unwrap().id, id, "with nothing deleted, 40 spans do not write 3,000 again");
    st.delete_trace("t7")?;
    let mut waited = 0;
    while first()?.is_some_and(|s| s.id == id) {
        commit()?;
        waited += 1;
        assert!(waited < 200, "the deleted span is still on the disk after {waited} commits");
    }
    let now = first()?.unwrap();
    assert_eq!((now.docs >= 2_999, now.deleted_docs), (true, 0));
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
