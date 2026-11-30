//! Deletes for privacy (`Store::delete_traces`, `Store::purge_deleted`): what goes, what a crash leaves, and that
//! the bytes leave the disk. The model test (`model.rs`) checks random deletes against a reference.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

const HOUR: i64 = 3_600_000;

fn dir(tag: &str) -> PathBuf {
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
        for e in std::fs::read_dir(&d).unwrap().flatten() {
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
        let index = tantivy::Index::open_in_dir(&dir).unwrap();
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
            let traces = d.join("traces");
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
            assert!(holding(&d.join("traces"), &text).contains("store"), "the preview left the traces index without a purge");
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
