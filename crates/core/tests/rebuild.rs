//! The dirty mark and the rebuild, forced by a test hook, with every piece still own (ANU-72 build step 3, change
//! 3a-2; docs/DESIGN-PIECES.md 3.7 and section 13).
//!
//! A trace and hour that is dirty is rebuilt at the commit: one delete of the trace and hour, then every document
//! of it again with its texts whole. A committed document is copied field by field as it is stored; a pending span
//! is read back from the write log (or the spool) by its reference. No hard case exists yet (it comes with the
//! pointers, gate 3b): the hook `testing::DIRTY` makes the marks.
//!
//! THE RULE OF EVERY TEST HERE: a store after a forced rebuild is the store without. A control store gets the same
//! writes with no rebuild and no cut, and the two must give the same reads (`reads`) and hold the same documents
//! (`shared/documents.rs`: every stored value in its order, every column, every entry of every word list), and
//! the same span sizes in their commit payloads.
//!
//! The switches are for one thread or one store, so the tests run side by side. No test starts a child process.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use magpiedb::*;

#[path = "shared/documents.rs"]
mod documents;
use documents::{has_pieces, same_documents};

const HOUR: i64 = 3_600_000;

/// A new folder. And every store that this thread opens cuts every long text, also one that nothing repeats: these tests
/// are about what comes after the cut (which texts are cut: `src/seen.rs`, `tests/repeated.rs`).
fn dir(tag: &str) -> PathBuf {
    testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-rebuild-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts(durability: Durability) -> Options {
    Options { commit_interval: None, durability, ..Default::default() }
}

/// A text that the cutter cuts (made-up words: `crates/core/docs/agent-pieces.md`), with `mark` as a word in it and
/// end bytes after its last word.
fn long(mark: &str) -> String {
    let words: String = (0..90).map(|i| if i == 40 { format!("{mark} ") } else { format!("w{i}{mark} ") }).collect();
    format!("{words}...\n\n")
}

fn sp(trace: &str, id: &str, at: i64, mark: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (long(mark), format!("short answer {mark}"), at.checked_add(1));
    (s.session_id, s.user_id, s.model) = (Some("s1".into()), Some("u1".into()), Some("gpt-4o".into()));
    (s.input_tokens, s.output_tokens) = (7, 3);
    s
}

/// A store whose hook marks hours dirty (`how`: `testing::DIRTY`), with `Options::pieces` on or off (`cut`).
fn open_forced(d: &Path, o: &Options, cut: bool, how: u64) -> Result<Store> {
    testing::DIRTY.set(how);
    let st = Store::open(d, Options { pieces: cut, ..o.clone() });
    testing::DIRTY.set(0);
    st
}

/// The control: no rebuild, no cut.
fn open_control(d: &Path, o: &Options) -> Result<Store> {
    testing::DIRTY.set(0);
    Store::open(d, Options { pieces: false, ..o.clone() })
}

/// Two stores for the same writes: `[0]` rebuilds every hour that a commit writes to, `[1]` is the control.
fn pair(tag: &str, o: &Options, cut: bool) -> Result<([Store; 2], [PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-rebuilt")), dir(&format!("{tag}-control"))];
    Ok(([open_forced(&dirs[0], o, cut, 1)?, open_control(&dirs[1], o)?], dirs))
}

fn each(stores: &[Store; 2], f: impl Fn(&Store) -> Result<()>) -> Result<()> {
    stores.iter().try_for_each(f)
}

/// The writer thread has taken every write that was accepted so far (it answers in the order of its queue).
fn settle(st: &Store) -> Result<()> {
    testing::read_back(st).map(drop)
}

const SUMS: [Metric; 6] = [Metric::TotalTokens, Metric::CostNanos, Metric::InputCostNanos, Metric::OutputCostNanos, Metric::DurationMs, Metric::ErrorCount];

/// Every read of a store that gives text, a summary, a session row or a sum, each with a name.
fn reads(st: &Store) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let export: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
    let spans: Vec<Span> = export.lines().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), export));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
        out.push((format!("trace_spans {t}"), format!("{:?}", st.trace_spans(&TraceSpansQuery { trace_id: t.to_string(), limit: 1000, cursor: None })?)));
    }
    for s in &spans {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    for n in [0, KEPT_PREVIEW_CHARS, 1_000_000] {
        out.push((format!("search_query with {n} characters"), format!("{:?}", st.search_query(&SearchQuery { limit: 1000, sort: Sort::Oldest, preview_chars: Some(n), ..Default::default() })?)));
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() })?)));
    }
    let sessions = st.find_sessions(&SessionQuery { limit: 1000, ..Default::default() })?;
    for row in &sessions.sessions {
        out.push((format!("get_session {}", row.session_id), format!("{:?}", st.get_session(&row.session_id)?)));
    }
    out.push(("find_sessions".into(), format!("{sessions:?}")));
    // Sums: from the saved rows (no filter), and by a pass over the spans (a filter that the rows do not have).
    let user = Filter { user_id: Some("u1".into()), ..Default::default() };
    for (name, filter) in [("no filter", Filter::default()), ("a user", user)] {
        out.push((format!("sums by kind, {name}"), format!("{:?}", st.aggregate(&filter, GroupBy::Field(StrField::Kind), &SUMS)?)));
        out.push((format!("sums by hour, {name}"), format!("{:?}", st.aggregate(&filter, GroupBy::Time { bucket_ms: HOUR }, &SUMS)?)));
    }
    Ok(out)
}

/// Stops at the first read that differs, and shows a few bytes of it (a text can be very long).
fn same_reads(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the reads");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(60)..(at + 60).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes): {:?} | the control: {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

/// `text_bytes` and `spans` of the last commit of both indexes of a store (the merge limit comes from them, D42).
fn sizes(d: &Path) -> [(u64, u64); 2] {
    [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")].map(|meta| {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().expect("a commit of ours")).unwrap();
        (payload["text_bytes"].as_u64().expect("text_bytes is in the payload"), payload["spans"].as_u64().expect("spans is in the payload"))
    })
}

/// The store with forced rebuilds is the control store: the reads, the documents (the trace numbers too), and the
/// span sizes of the commit payload (a rebuild writes documents again: it counts no span). Returns how many
/// documents were compared as they are, and how many in their whole form (documents with pieces).
fn same(when: &str, stores: &[Store; 2], dirs: &[PathBuf; 2]) -> Result<[usize; 2]> {
    same_as(when, &stores[0], &dirs[0], &stores[1], &dirs[1])
}

fn same_as(when: &str, st: &Store, d: &Path, control: &Store, control_dir: &Path) -> Result<[usize; 2]> {
    same_reads(when, &reads(st)?, &reads(control)?);
    assert_eq!(sizes(d), sizes(control_dir), "{when}: text_bytes and spans of the commit payload (spans index, traces index)");
    Ok(same_documents(st, control, true).unwrap_or_else(|e| panic!("{when}: {e}")))
}

fn close(stores: [Store; 2]) -> Result<()> {
    stores.into_iter().try_for_each(Store::close)
}

fn remove(dirs: &[PathBuf]) {
    for d in dirs {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// What the rebuilds of a store did since `before` (`testing::REBUILD_NAMES`).
fn done(st: &Store, before: &[u64; 11]) -> [u64; 11] {
    let now = testing::rebuild_counts(st);
    std::array::from_fn(|i| now[i] - before[i])
}

fn trace_ids(st: &Store, word: &str) -> Result<Vec<String>> {
    let any_span = vec![Filter { text: Some(Text::words(word)), ..Default::default() }];
    Ok(st.find_traces(&TraceQuery { filter: TraceFilter { any_span, ..Default::default() }, limit: 10, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect())
}

/// R1 of the review of version 6: a pending span that a rebuild writes again must have the number of its trace,
/// which `apply` adds apart from `to_doc`. An hour with committed and pending spans (trace a), and an hour with
/// pending spans only (trace b). Every rebuilt document is the control's, the trace number too; a trace query with
/// a text condition on a span (it joins spans and summaries by the trace number) finds both traces; a drop takes
/// the right spans; the same after a reopen with a purge, and for a trace that the writer does not remember.
///
/// Also here: a span that was given to the index before the mark of its hour is deleted by the rebuild and written
/// again; several marks of one hour are one rebuild; a rebuilt document has no pieces, also with the cut on.
#[test]
fn pending_rebuild_keeps_trace_num() -> Result<()> {
    for cut in [false, true] {
        let when = |what: &str| format!("cut {cut}, {what}");
        let o = opts(Durability::Os);
        let (stores, dirs) = pair(&format!("trace-num-{cut}"), &o, cut)?;
        // Commit 1, with no mark: two spans of trace a in hour 0. With the cut on their inputs have pieces.
        testing::dirty(&stores[0], 0);
        each(&stores, |st| {
            st.write(vec![sp("a", "a1", 10, "alpha"), sp("a", "a2", 20, "beta")])?;
            st.commit().map(drop)
        })?;
        assert_eq!(testing::rebuild_counts(&stores[0]), [0; 11]);
        assert_eq!(same(&when("before a rebuild"), &stores, &dirs)?, if cut { [0, 2] } else { [2, 0] });
        // Commit 2. a3 is given to the index before any mark; then every span marks its hour: a4 (hour 0 of a has
        // two committed spans and a3), b1 and b2 (hour 5 of b has pending spans only).
        each(&stores, |st| st.write(vec![sp("a", "a3", 30, "gamma")]).map(drop))?;
        settle(&stores[0])?;
        testing::dirty(&stores[0], 1);
        each(&stores, |st| {
            st.write(vec![sp("a", "a4", 40, "delta")])?;
            st.write(vec![sp("b", "b1", 5 * HOUR + 1, "epsilon"), sp("b", "b2", 5 * HOUR + 2, "zeta")])?;
            st.commit().map(drop)
        })?;
        let n = testing::rebuild_counts(&stores[0]);
        assert_eq!(n[..6], [2, 2, 2, 4, 1, 3], "{}: {:?}", when("the counts"), testing::REBUILD_NAMES);
        assert_eq!((n[6], n[7]), (2, 2), "column visits, stored documents read");
        // Every document was rebuilt: none has pieces, and each is the control's document as it is.
        assert_eq!(same(&when("after the rebuild"), &stores, &dirs)?, [6, 0]);
        for (word, trace) in [("alpha", "a"), ("gamma", "a"), ("delta", "a"), ("epsilon", "b"), ("zeta", "b")] {
            for st in &stores {
                assert_eq!(trace_ids(st, word)?, [trace], "{}", when(&format!("a trace query for a span with {word:?}")));
            }
        }
        // A drop takes hour 0: the four spans of a.
        for st in &stores {
            let r = st.drop_before(HOUR)?;
            assert_eq!((r.spans_dropped, r.traces_dropped), (4, 1), "{}", when("the drop"));
        }
        same(&when("after a drop"), &stores, &dirs)?;
        // A reopen (the writer remembers no trace), a purge, then one more span of b: its hour is rebuilt from two
        // committed documents and one pending span.
        close(stores)?;
        let stores = [open_forced(&dirs[0], &o, cut, 1)?, open_control(&dirs[1], &o)?];
        each(&stores, |st| st.purge_deleted().map(drop))?;
        same(&when("after a reopen and a purge"), &stores, &dirs)?;
        each(&stores, |st| {
            st.write(vec![sp("b", "b3", 5 * HOUR + 3, "eta")])?;
            st.commit().map(drop)
        })?;
        assert_eq!(testing::rebuild_counts(&stores[0])[..6], [1, 1, 2, 1, 0, 1], "{}", when("the counts after the reopen"));
        assert_eq!(same(&when("a rebuild of a trace that the writer does not remember"), &stores, &dirs)?, [3, 0]);
        for st in &stores {
            assert_eq!(trace_ids(st, "eta")?, ["b"]);
            assert_eq!(trace_ids(st, "epsilon")?, ["b"]);
        }
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// Costs whose nano-dollars do not come back through a float: `nanos` of the cost is `n`, and `n / 1e9` gives
/// another number of nano-dollars (span.rs `dollars`: above 2^51 nano-dollars, for about one value in twenty).
/// The first one is 4300341406454789 nano-dollars, the number of the review.
fn odd_costs(count: usize) -> Vec<(f64, u64)> {
    let nanos = |c: f64| (c * 1e9).round() as u64;
    let odd = |c: f64| nanos(nanos(c) as f64 / 1e9) != nanos(c);
    let near = 4300341.406454789f64;
    let mut out: Vec<(f64, u64)> = (-8i64..=8).map(|step| f64::from_bits((near.to_bits() as i64 + step) as u64)).filter(|c| nanos(*c) == 4300341406454789 && odd(*c)).take(1).map(|c| (c, nanos(c))).collect();
    assert_eq!(out.len(), 1, "no cost gives 4300341406454789 nano-dollars and comes back as another number");
    let mut x = 0x9E3779B97F4A7C15u64;
    while out.len() < count {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let c = 2.3e6 + (x >> 11) as f64 / (1u64 << 53) as f64 * 6e6;
        if odd(c) {
            out.push((c, nanos(c)));
        }
    }
    out
}

/// V2 of the third review: a committed document that a rebuild writes again is a physical copy. Its three costs
/// are the integers that are stored, not a cost that went through a float and back. A forced rebuild with no
/// write to the spans themselves; then the three cost columns and the stored values are the same integers, and
/// the sums agree: by a pass over the spans, from the saved rows, in the summary and in the session row. After a
/// reopen and after a purge.
#[test]
fn rebuild_preserves_exact_cost_columns() -> Result<()> {
    let costs = odd_costs(18);
    let spans: Vec<Span> = (0..6)
        .map(|i| {
            let mut s = sp("c", &format!("s{i}"), 100 + i as i64, &format!("cost{i}"));
            (s.cost, s.input_cost, s.output_cost) = (Some(costs[3 * i].0), Some(costs[3 * i + 1].0), Some(costs[3 * i + 2].0));
            s
        })
        .collect();
    let want: Vec<[u64; 3]> = (0..6).map(|i| [costs[3 * i].1, costs[3 * i + 1].1, costs[3 * i + 2].1]).collect();
    let total: [u64; 3] = std::array::from_fn(|k| want.iter().map(|w| w[k]).sum());
    for cut in [false, true] {
        let o = opts(Durability::Os);
        let (stores, dirs) = pair(&format!("costs-{cut}"), &o, cut)?;
        testing::dirty(&stores[0], 0);
        each(&stores, |st| {
            st.write(spans.clone())?;
            st.commit().map(drop)
        })?;
        // The rebuild: a new span in the hour, with no cost. The six spans are not written.
        testing::dirty(&stores[0], 1);
        each(&stores, |st| {
            st.write(vec![sp("c", "new", 200, "nocost")])?;
            st.commit().map(drop)
        })?;
        assert_eq!(testing::rebuild_counts(&stores[0])[1..4], [1, 6, 1], "trace hours rebuilt, copies, pending spans");
        let check = |when: &str, stores: &[Store; 2]| -> Result<()> {
            assert_eq!(same(when, stores, &dirs)?, [7, 0], "{when}");
            let docs = testing::documents(&stores[0])?;
            for (i, w) in want.iter().enumerate() {
                let d = docs.iter().find(|d| d.span_id == format!("s{i}")).expect("the span is there");
                for (k, name) in ["cost_nanos", "input_cost_nanos", "output_cost_nanos"].into_iter().enumerate() {
                    let column = d.columns.iter().find(|c| c.0 == name).map(|c| c.1.clone());
                    let stored: Vec<&str> = d.stored.iter().filter(|v| v.0 == name).map(|v| v.1.as_str()).collect();
                    assert_eq!((column, stored), (Some(vec![w[k].to_string()]), vec![format!("U64({})", w[k]).as_str()]), "{when}: {name} of span s{i}");
                }
            }
            let st = &stores[0];
            let metrics = [Metric::CostNanos, Metric::InputCostNanos, Metric::OutputCostNanos];
            let rows = st.aggregate(&Filter::default(), GroupBy::Field(StrField::Kind), &metrics)?;
            assert_eq!(rows.iter().map(|r| r.sums.clone()).collect::<Vec<_>>(), [total.to_vec()], "{when}: the sums from the saved rows");
            let scan = st.aggregate(&Filter { user_id: Some("u1".into()), ..Default::default() }, GroupBy::Field(StrField::Kind), &metrics)?;
            assert_eq!(scan.iter().map(|r| r.sums.clone()).collect::<Vec<_>>(), [total.to_vec()], "{when}: the sums by a pass over the spans");
            let t = &st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?.traces[0];
            assert_eq!([t.cost_nanos, t.input_cost_nanos, t.output_cost_nanos], total, "{when}: the summary");
            let s = &st.find_sessions(&SessionQuery { limit: 10, ..Default::default() })?.sessions[0];
            assert_eq!([s.cost_nanos, s.input_cost_nanos, s.output_cost_nanos], total, "{when}: the session row");
            Ok(())
        };
        check(&format!("cut {cut}, after the rebuild"), &stores)?;
        close(stores)?;
        let stores = [open_forced(&dirs[0], &o, cut, 0)?, open_control(&dirs[1], &o)?];
        check(&format!("cut {cut}, after a reopen"), &stores)?;
        each(&stores, |st| st.purge_deleted().map(drop))?;
        check(&format!("cut {cut}, after a purge"), &stores)?;
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// The hour of a rebuild is a half-open range, also at the two ends of `i64`, where a line of the hour is not a
/// number any more. Spans at `i64::MIN`, just above it, at -1, 0, just under `i64::MAX` and at it, and at both
/// sides of each hour line that is a number. A forced rebuild of each of these hours: only the documents of that
/// hour are written again (with the cut on, every other document still has its pieces), and no document is lost.
#[test]
fn rebuild_extreme_timestamp_hours() -> Result<()> {
    let (low, top) = (i64::MIN.div_euclid(HOUR), i64::MAX.div_euclid(HOUR));
    let times = [i64::MIN, i64::MIN + 1, (low + 1) * HOUR, -HOUR - 1, -HOUR, -1, 0, HOUR - 1, HOUR, top * HOUR - 1, top * HOUR, i64::MAX - 1, i64::MAX];
    // The hours to rebuild, each with a time for one new span in it.
    let hours = [(low, i64::MIN + 2), (-1, -2), (0, 1), (top, i64::MAX - 2)];
    for cut in [false, true] {
        let (stores, dirs) = pair(&format!("extreme-{cut}"), &opts(Durability::Os), cut)?;
        testing::dirty(&stores[0], 0);
        each(&stores, |st| {
            st.write(times.iter().enumerate().map(|(i, at)| sp("x", &format!("s{i}"), *at, &format!("time{i}"))).collect::<Vec<_>>())?;
            st.commit().map(drop)
        })?;
        testing::dirty(&stores[0], 1);
        let mut rebuilt: Vec<i64> = Vec::new();
        for (i, (hour, at)) in hours.into_iter().enumerate() {
            let before = testing::rebuild_counts(&stores[0]);
            each(&stores, |st| {
                st.write(vec![sp("x", &format!("new{i}"), at, &format!("fresh{i}"))])?;
                st.commit().map(drop)
            })?;
            rebuilt.push(hour);
            let inside = times.iter().filter(|t| t.div_euclid(HOUR) == hour).count() as u64;
            assert!(inside >= 2);
            let n = done(&stores[0], &before);
            assert_eq!(n[1..4], [1, inside, 1], "cut {cut}, hour {hour}: trace hours rebuilt, copies of committed documents, pending spans");
            let compared = same(&format!("cut {cut}, after the rebuild of hour {hour}"), &stores, &dirs)?;
            // With the cut on: exactly the documents of the hours rebuilt so far are whole.
            for d in testing::documents(&stores[0])? {
                assert_eq!(has_pieces(&d), cut && !rebuilt.contains(&d.started_at.div_euclid(HOUR)), "cut {cut}, after the rebuild of hour {hour}: span {} at {}", d.span_id, d.started_at);
            }
            let whole = times.iter().filter(|t| rebuilt.contains(&t.div_euclid(HOUR))).count() + rebuilt.len();
            assert_eq!(compared, if cut { [whole, times.len() + rebuilt.len() - whole] } else { [times.len() + rebuilt.len(), 0] });
        }
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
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

/// N1 of the first reviews: the delete of an `upsert` has no hour. `upsert(s, hour 1)` then `write(s, hour 0)`
/// leaves two documents of s, the other order one. Both orders, with no dirty hour, with both hours dirty, and
/// with only the hour of the first of the two writes dirty (the hard case, made by the hook). Before, s is
/// committed in hour 1, and each hour has one more committed span. The documents, the summary, the saved sums
/// and the session row are the control's: after the commit, after a replay of the write log by a store that
/// rebuilds, and after a purge.
#[test]
fn upsert_then_write_in_two_hours() -> Result<()> {
    // The versions of s have the same texts and differ in their name. (Two live documents of one span id with
    // different texts are outside this test: a list of traces with a preview of more than `KEPT_PREVIEW_CHARS`
    // characters reads the first live document of the span id in the order of the index, on `main` too, so its
    // answer for such a trace follows the order of the documents.)
    let version = |at: i64, name: &str| {
        let mut s = sp("t", "s", at, "same");
        s.name = name.to_string();
        s
    };
    for upsert_first in [true, false] {
        for marks in ["none", "both", "first"] {
            for cut in [false, true] {
                let when = |what: &str| format!("upsert first {upsert_first}, dirty hours: {marks}, cut {cut}, {what}");
                let o = opts(Durability::Os);
                let (stores, dirs) = pair(&format!("two-hours-{upsert_first}-{marks}-{cut}"), &o, cut)?;
                testing::dirty(&stores[0], 0);
                each(&stores, |st| {
                    st.write(vec![version(HOUR + 5, "old"), sp("t", "o0", 7, "zero"), sp("t", "o1", HOUR + 7, "one")])?;
                    st.commit().map(drop)
                })?;
                let two = |st: &Store, first: bool| -> Result<()> {
                    match (first, upsert_first) {
                        (true, true) | (false, false) => st.upsert(vec![version(HOUR + 6, "upserted")]).map(drop),
                        _ => st.write(vec![version(6, "written")]).map(drop),
                    }
                };
                testing::dirty(&stores[0], (marks != "none") as u64);
                each(&stores, |st| two(st, true))?;
                settle(&stores[0])?;
                testing::dirty(&stores[0], (marks == "both") as u64);
                each(&stores, |st| two(st, false))?;
                settle(&stores[0])?;
                // A crash here: the files as they are, with both writes in the write log and not committed.
                let crashed = dir(&format!("two-hours-{upsert_first}-{marks}-{cut}-crashed"));
                copy_dir(&dirs[0], &crashed);
                each(&stores, |st| st.commit().map(drop))?;
                let n = testing::rebuild_counts(&stores[0]);
                // The copies: o0 and o1, never the committed s (an `upsert` replaced it). The pending spans: s in
                // hour 1, and s in hour 0 when the `write` came last.
                let want: [u64; 4] = match (marks, upsert_first) {
                    ("none", _) => [0, 0, 0, 0],
                    ("both", true) => [2, 2, 2, 2],
                    ("both", false) => [2, 2, 2, 1],
                    ("first", true) => [1, 1, 1, 1], // hour 1: o1 and the new s
                    _ => [1, 1, 1, 0],               // hour 0: o0; the s of hour 0 was taken away by the `upsert`
                };
                assert_eq!(n[..4], want, "{}", when("marks, trace hours rebuilt, copies, pending spans"));
                same(&when("after the commit"), &stores, &dirs)?;
                let copies = testing::documents(&stores[0])?.iter().filter(|d| d.span_id == "s").count();
                assert_eq!(copies, if upsert_first { 2 } else { 1 }, "{}", when("documents of the span s"));
                // The replay: by a store that marks every hour, so both hours are rebuilt from the write log.
                let replayed = open_forced(&crashed, &o, cut, 1)?;
                assert_eq!(testing::rebuild_counts(&replayed)[..2], [2, 2], "{}", when("the replay: marks, trace hours rebuilt"));
                same_as(&when("after a replay"), &replayed, &crashed, &stores[1], &dirs[1])?;
                replayed.close()?;
                each(&stores, |st| st.purge_deleted().map(drop))?;
                same(&when("after a purge"), &stores, &dirs)?;
                close(stores)?;
                remove(&dirs);
                remove(&[crashed]);
            }
        }
    }
    Ok(())
}

/// A rebuild takes the committed documents of its hour by document, not by span id: a span that `write` stored
/// two times is two documents after it too. Two committed copies, and two copies that are pending at the rebuild.
/// The documents with all their fields and the sums are the control's; after a reopen; after a purge.
#[test]
fn two_copies_of_one_span_id_survive_a_rebuild() -> Result<()> {
    for cut in [false, true] {
        let when = |what: &str| format!("cut {cut}, {what}");
        let o = opts(Durability::Os);
        let (stores, dirs) = pair(&format!("copies-{cut}"), &o, cut)?;
        testing::dirty(&stores[0], 0);
        each(&stores, |st| {
            st.write(vec![sp("t", "twin", 10, "first"), sp("t", "other", 11, "second")])?;
            st.write(vec![sp("t", "twin", 10, "first")])?;
            st.commit().map(drop)
        })?;
        testing::dirty(&stores[0], 1);
        each(&stores, |st| {
            st.write(vec![sp("t", "late", 12, "third"), sp("t", "late", 12, "third")])?;
            st.commit().map(drop)
        })?;
        assert_eq!(testing::rebuild_counts(&stores[0])[1..4], [1, 3, 2], "{}", when("trace hours rebuilt, copies, pending spans"));
        let check = |what: &str, stores: &[Store; 2]| -> Result<()> {
            assert_eq!(same(&when(what), stores, &dirs)?, [5, 0], "{}", when(what));
            let docs = testing::documents(&stores[0])?;
            for id in ["twin", "late"] {
                let copies: Vec<_> = docs.iter().filter(|d| d.span_id == id).collect();
                assert!(copies.len() == 2 && copies[0] == copies[1], "{}: {} documents of the span {id:?}", when(what), copies.len());
            }
            assert_eq!(stores[0].count(&Filter { trace_id: Some("t".into()), ..Default::default() })?, 5);
            Ok(())
        };
        check("after the rebuild", &stores)?;
        close(stores)?;
        let stores = [open_forced(&dirs[0], &o, cut, 1)?, open_control(&dirs[1], &o)?];
        check("after a reopen", &stores)?;
        each(&stores, |st| st.purge_deleted().map(drop))?;
        check("after a purge", &stores)?;
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// A `delete_trace` and new spans of the trace in one commit, in an hour where the trace had committed spans: the
/// rebuild of that hour adds no committed document (the delete took them all), only the spans that came after it.
#[test]
fn a_rebuild_after_a_delete_trace_adds_no_committed_document() -> Result<()> {
    let (stores, dirs) = pair("after-delete", &opts(Durability::Os), true)?;
    testing::dirty(&stores[0], 0);
    each(&stores, |st| {
        st.write(vec![sp("t", "a", 10, "before"), sp("t", "b", 11, "before")])?;
        st.commit().map(drop)
    })?;
    testing::dirty(&stores[0], 1);
    each(&stores, |st| {
        st.write(vec![sp("t", "c", 12, "gone")])?; // marks the hour; the delete takes the mark away again
        st.delete_trace("t")?;
        st.write(vec![sp("t", "a", 10, "after")])?;
        st.commit().map(drop)
    })?;
    assert_eq!(testing::rebuild_counts(&stores[0])[..4], [2, 1, 0, 1], "marks, trace hours rebuilt, copies, pending spans");
    assert_eq!(same("after a delete_trace and a rebuild", &stores, &dirs)?, [1, 0]);
    assert_eq!(stores[0].get_trace("t")?.len(), 1);
    close(stores)?;
    remove(&dirs);
    Ok(())
}

/// The hook by a seed: about one span in three marks its hour, and the same seed marks the same spans.
#[test]
fn the_hook_marks_by_a_seed() -> Result<()> {
    let marked = |tag: &str, seed: u64| -> Result<u64> {
        let d = dir(tag);
        let st = open_forced(&d, &opts(Durability::None), false, seed)?;
        st.write((0..90).map(|i| sp("t", &format!("s{i}"), i * HOUR, "seed")).collect::<Vec<_>>())?;
        st.commit()?;
        let n = testing::rebuild_counts(&st);
        assert_eq!((n[0], n[3], n[5]), (n[1], n[1], n[1]), "each span has an hour of its own: one mark is one rebuild of one pending span");
        assert_eq!(st.span_count(), 90);
        st.close()?;
        remove(&[d]);
        Ok(n[1])
    };
    let (a, again, other) = (marked("seed-a", 77)?, marked("seed-again", 77)?, marked("seed-other", 78)?);
    assert!((15..=45).contains(&a) && (15..=45).contains(&other), "{a} and {other} of 90 spans marked their hour");
    assert_eq!(a, again);
    Ok(())
}

/// A span whose weight is in its error text, its attributes and its events: none of them counts for the memory
/// bound of the writer (docs/DESIGN-PIECES.md 3.10), and a rebuild reads each such span back whole, one at a time.
/// Counts of the writer, never a footprint and never a time: the references read, the spans read back, the largest
/// span.
#[test]
fn error_heavy_batches() -> Result<()> {
    let heavy = |i: usize| {
        let mut s = sp("e", &format!("s{i}"), 50 + i as i64, &format!("heavy{i}"));
        s.error = Some(format!("failure{i} {}", "stack frame of the error ".repeat(8_000)));
        s.attributes = Some(serde_json::json!({ "blob": "x".repeat(100_000), "n": i }));
        s.events = Some(serde_json::json!([{ "name": "retry", "detail": "y".repeat(100_000) }]));
        s
    };
    let (stores, dirs) = pair("error-heavy", &opts(Durability::Os), true)?;
    testing::dirty(&stores[0], 0);
    each(&stores, |st| {
        st.write((0..3).map(heavy).collect::<Vec<_>>())?;
        st.commit().map(drop)
    })?;
    testing::dirty(&stores[0], 1);
    each(&stores, |st| {
        for batch in [3..6, 6..8] {
            st.write(batch.map(heavy).collect::<Vec<_>>())?;
        }
        st.commit().map(drop)
    })?;
    let (n, back) = (testing::rebuild_counts(&stores[0]), testing::read_back_counts(&stores[0]));
    assert_eq!(n[1..4], [1, 3, 5], "trace hours rebuilt, copies, pending spans");
    assert_eq!((back[0], back[5]), (5, 0), "spans read back from the write log, reads tried a second time");
    let one = serde_json::to_string(&heavy(7)).unwrap().len() as u64;
    assert!(one > 390_000 && n[9] >= one && n[9] < one + 64, "the largest span read back has {} bytes of JSON; one span has {one}", n[9]);
    assert_eq!(same("after the rebuild", &stores, &dirs)?, [8, 0]);
    for st in &stores {
        assert_eq!(st.count(&Filter { error_text: Some(Text::words("failure6 stack frame")), ..Default::default() })?, 1);
    }
    close(stores)?;
    remove(&dirs);
    Ok(())
}

/// One batch that is larger than `max_queued_bytes` goes in alone, as today, and the store commits right after it.
/// Its spans are in dirty hours: the rebuild reads them back one by one. The largest thing read back is one span,
/// not the batch.
#[test]
fn one_oversized_batch_and_a_rebuild() -> Result<()> {
    for durability in [Durability::Os, Durability::None] {
        let o = Options { max_queued_bytes: 32 << 10, ..opts(durability) };
        let (stores, dirs) = pair(&format!("oversized-{durability:?}"), &o, true)?;
        let batch: Vec<Span> = (0..120).map(|i| sp(&format!("t{}", i % 3), &format!("s{i}"), (i % 4) as i64 * HOUR + i as i64, &format!("big{i}"))).collect();
        let bytes: usize = batch.iter().map(|s| s.input.len() + s.output.len()).sum();
        assert!(bytes > 2 * o.max_queued_bytes);
        each(&stores, |st| {
            st.write(batch.clone())?;
            st.commit().map(drop)
        })?;
        let (n, back) = (testing::rebuild_counts(&stores[0]), testing::read_back_counts(&stores[0]));
        // 3 traces in 4 hours each; every span was pending at the rebuild of its hour.
        assert_eq!(n[1..6], [12, 0, 120, 0, 120], "{durability:?}: trace hours rebuilt, copies, pending spans, given and deleted, not given");
        assert_eq!(back[if durability == Durability::Os { 0 } else { 2 }], 120, "{durability:?}: spans read back from the write log or the spool: {back:?}");
        assert!(n[9] < 2_000, "{durability:?}: the largest span read back has {} bytes of JSON; the batch has {bytes} bytes of text", n[9]);
        assert_eq!(same(&format!("{durability:?}, after the rebuild"), &stores, &dirs)?, [120, 0]);
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// A crash with writes in the write log that are not committed; the store that opens next marks hours dirty while
/// it applies the log again, and the commit of its `open` rebuilds them: each pending span of the replay is read
/// back by the reference that the replay gave it. Hours with committed and replayed spans, and with replayed
/// spans only; an `upsert` and a `delete_trace` in the log.
#[test]
fn a_replay_with_a_rebuild() -> Result<()> {
    for durability in [Durability::Os, Durability::Disk] {
        for cut in [false, true] {
            let when = |what: &str| format!("{durability:?}, cut {cut}, {what}");
            let o = opts(durability);
            let (stores, dirs) = pair(&format!("replay-{durability:?}-{cut}"), &o, cut)?;
            testing::dirty(&stores[0], 0);
            each(&stores, |st| {
                st.write(vec![sp("a", "a1", 10, "one"), sp("a", "a2", 11, "two"), sp("b", "b1", 12, "three"), sp("d", "d1", 13, "four")])?;
                st.commit().map(drop)
            })?;
            each(&stores, |st| {
                st.write(vec![sp("a", "a3", 14, "five"), sp("c", "c1", 2 * HOUR, "six")])?;
                st.upsert(vec![sp("a", "a1", 15, "seven")])?;
                st.delete_trace("d")?;
                st.write(vec![sp("d", "d2", 16, "eight")]).map(drop)
            })?;
            settle(&stores[0])?;
            let crashed = dir(&format!("replay-{durability:?}-{cut}-crashed"));
            copy_dir(&dirs[0], &crashed);
            stores[1].commit()?;
            let replayed = open_forced(&crashed, &o, cut, 1)?;
            let (n, back) = (testing::rebuild_counts(&replayed), testing::read_back_counts(&replayed));
            // Hour 0 of a: a2 is copied (a1 was replaced), a3 and the new a1 are pending. Hour 2 of c: c1. Hour 0 of
            // d: d2 only (the delete took d1).
            assert_eq!(n[..6], [3, 3, 1, 4, 0, 4], "{}", when("the counts of the replay"));
            assert_eq!((back[3], n[10]), (4, 3), "{}: {back:?}", when("spans read back in a replay, trace hours rebuilt in a replay"));
            assert_eq!(same_as(&when("after the replay"), &replayed, &crashed, &stores[1], &dirs[1])?, if cut { [5, 1] } else { [6, 0] });
            replayed.close()?;
            close(stores)?;
            remove(&dirs);
            remove(&[crashed]);
        }
    }
    Ok(())
}

/// Lets a thread that a test holds go on when the test ends, also by a failed assert. Make it AFTER the store.
struct LetGo(Arc<testing::Hold>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.release.store(true, Relaxed);
    }
}

/// A rebuild that fails: by a panic of the writer thread (`panic`), or by an error (a pending span that cannot be
/// read back: the read call fails two times). The first write is held at the start of its commit; a second write
/// is accepted meanwhile; a third one waits for room in the queue. Then the commit goes on and its rebuild fails.
/// The caller that waits is woken with an error; the store refuses every write and commit; nothing is marked as
/// damaged; and a reopen applies the write log again and is the control store, which got the two accepted writes.
fn a_rebuild_fails(tag: &str, panic: bool) -> Result<()> {
    let o = Options { max_queued_bytes: 1, ..opts(Durability::Os) };
    let dirs = [dir(&format!("{tag}-rebuilt")), dir(&format!("{tag}-control"))];
    let hold = Arc::new(testing::Hold::default());
    testing::HOLD.set(Some((1, hold.clone())));
    testing::PANIC_IN_REBUILD.set(panic);
    testing::FAIL_READS.set(if panic { 0 } else { 3 });
    let st = open_forced(&dirs[0], &o, true, 1);
    testing::PANIC_IN_REBUILD.set(false);
    testing::FAIL_READS.set(0);
    let st = Arc::new(st?);
    let _let_go = LetGo(hold.clone());
    let control = open_control(&dirs[1], &Options { max_queued_bytes: Options::default().max_queued_bytes, ..o.clone() })?;
    let (first, second, third) = (sp("t", "a", 10, "first"), sp("t", "b", 11, "second"), sp("t", "c", 12, "third"));
    // The first write: applied, and its commit (the queue is over its limit of one byte) waits at its start.
    st.write(vec![first.clone()])?;
    let start = std::time::Instant::now();
    while !hold.waiting.load(Relaxed) {
        assert!(start.elapsed().as_secs() < 60, "the writer thread did not come to its commit");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The second: the queue is empty, so it goes in, into the write log too, and is answered.
    st.write(vec![second.clone()])?;
    // The third waits for room: the queue holds the second.
    let (tx, rx) = std::sync::mpsc::channel();
    let waiter = st.clone();
    // The thread holds a clone of the store until it ends, after it has sent its answer: joined before the
    // reopen, or the reopen can meet the old writer ("another writer has this store open"; seen once).
    let waiting = std::thread::spawn(move || {
        let _ = tx.send(waiter.write(vec![third]));
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(rx.try_recv().is_err(), "the third write did not wait for room in the queue");
    hold.release.store(true, Relaxed);
    let got = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("the write that waited for room was not woken");
    let reason = if panic { "the writer thread panicked" } else { "the read failed two times" };
    assert!(matches!(&got, Err(e) if e.to_string().contains(reason)), "the write that waited: {got:?}");
    let res = st.write(vec![sp("t", "d", 13, "fourth")]);
    assert!(matches!(&res, Err(e) if e.to_string().contains(reason)), "a write after the failure: {res:?}");
    // (After a panic the writer thread is gone: a commit says that it has stopped.)
    let res = st.commit();
    assert!(matches!(&res, Err(e) if panic || e.to_string().contains(reason)), "a commit after the failure: {res:?}");
    assert!(testing::rebuild_counts(&st)[3] == 0, "the rebuild wrote a pending span");
    waiting.join().expect("the thread that waited for room");
    drop(st);
    assert!(!dirs[0].join("wal").join("DAMAGED").exists(), "a rebuild that failed left the mark of a damaged write log");
    // The reopen, by a store that rebuilds: the two accepted writes are there, the third is not.
    let st = open_forced(&dirs[0], &o, true, 1)?;
    control.write(vec![first, second])?;
    control.commit()?;
    // The queue of one byte: the replay commits after each record, as the writer does (D697, F178). So hour 0 is
    // rebuilt two times, and the second rebuild copies the first span, which the first commit holds.
    assert_eq!(testing::rebuild_counts(&st)[1..4], [2, 1, 2], "the replay: trace hours rebuilt, copies, pending spans");
    assert_eq!(same_as("after the reopen", &st, &dirs[0], &control, &dirs[1])?, [2, 0]);
    st.close()?;
    control.close()?;
    remove(&dirs);
    Ok(())
}

#[test]
fn a_panic_in_a_rebuild() -> Result<()> {
    a_rebuild_fails("panic", true)
}

#[test]
fn a_read_error_in_a_rebuild() -> Result<()> {
    a_rebuild_fails("read-error", false)
}

/// The reproducer of the review of change 3a-2, part 1 (ANU-82). Two live documents of one span id with DIFFERENT
/// texts: the root s at 10 with text A (by `upsert`), and a second root s at one hour and 10 with text B (by
/// `write`), with ten children in that second hour. The summary takes its previews from the earliest root: A.
/// Then the child o of hour 0 is written again, and with the hook on, hour 0 is rebuilt: the copy of s/A is in a
/// new segment, and s/B stays in the old one, which is now the first that a search of the span id comes to.
///
/// Returns the two stores (`[0]` rebuilds), their folders, and the first 201 characters of A and of B.
fn two_texts_of_one_span_id(tag: &str, cut: bool) -> Result<([Store; 2], [PathBuf; 2], String, String)> {
    let o = Options { indexing_threads: 1, cluster_by_trace: false, final_segment_bytes: 1, ..opts(Durability::Os) };
    let (stores, dirs) = pair(tag, &o, cut)?;
    let span = |id: &str, parent: Option<&str>, at: i64, mark: &str| {
        let mut s = sp("t", id, at, mark);
        s.parent_span_id = parent.map(str::to_string);
        s
    };
    testing::dirty(&stores[0], 0);
    each(&stores, |st| {
        st.upsert(vec![span("o", Some("s"), 20, "childtext")])?;
        st.upsert(vec![span("s", None, 10, "aaa")])?;
        let mut later = vec![span("s", None, HOUR + 10, "bbb")];
        later.extend((0..10).map(|i| span(&format!("k{i}"), Some("s"), HOUR + 20 + i, "other")));
        st.write(later)?;
        st.commit().map(drop)
    })?;
    testing::dirty(&stores[0], 1);
    each(&stores, |st| {
        st.upsert(vec![span("o", Some("s"), 20, "changed")])?;
        st.commit().map(drop)
    })?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1..4], [1, 1, 1], "hour 0 is rebuilt: the root s is copied, the child o is read back");
    let first = |mark: &str| long(mark).chars().take(KEPT_PREVIEW_CHARS + 1).collect::<String>();
    Ok((stores, dirs, first("aaa"), first("bbb")))
}

fn input_preview(st: &Store, chars: usize) -> Result<Option<String>> {
    Ok(st.find_traces(&TraceQuery { limit: 1, preview_chars: Some(chars), ..Default::default() })?.traces.remove(0).input_preview)
}

/// What is true for `two_texts_of_one_span_id`: the documents of the two stores are the same; the preview of
/// `KEPT_PREVIEW_CHARS` characters (it comes from the summary) is A in both; the control gives A for one character
/// more too. That the store with the rebuild gives A for one character more is
/// `a_long_preview_takes_the_same_copy_after_a_rebuild` (ANU-82, gate T: a long preview reads the copy whose text
/// starts with the preview that the summary keeps, D142; before gate T it read the first live document of the span
/// id in the order of the index, which the rebuild changed).
#[test]
fn two_texts_of_one_span_id_and_a_rebuild() -> Result<()> {
    for cut in [false, true] {
        let (stores, dirs, a, _) = two_texts_of_one_span_id(&format!("two-texts-{cut}"), cut)?;
        same_documents(&stores[0], &stores[1], true).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        let kept: String = a.chars().take(KEPT_PREVIEW_CHARS).collect();
        for st in &stores {
            assert_eq!(input_preview(st, KEPT_PREVIEW_CHARS)?.as_deref(), Some(kept.as_str()), "cut {cut}: the preview that the summary keeps");
        }
        assert_eq!(input_preview(&stores[1], KEPT_PREVIEW_CHARS + 1)?.as_deref(), Some(a.as_str()), "cut {cut}: the control store, one character more than the summary keeps");
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// After a rebuild the preview of 201 characters must be the text of the same document as the preview of 200
/// characters, as in the control store (ANU-82; it failed on `main` before gate T, F63, F66).
#[test]
fn a_long_preview_takes_the_same_copy_after_a_rebuild() -> Result<()> {
    let (stores, dirs, a, b) = two_texts_of_one_span_id("long-preview", false)?;
    let got = [input_preview(&stores[0], KEPT_PREVIEW_CHARS + 1)?, input_preview(&stores[1], KEPT_PREVIEW_CHARS + 1)?];
    let name = |t: &Option<String>| if t.as_deref() == Some(a.as_str()) { "A (the root at 10, which gives the summary its preview)" } else if t.as_deref() == Some(b.as_str()) { "B (the second document of the span id, at one hour and 10)" } else { "another text" };
    close(stores)?;
    remove(&dirs);
    assert!(got[0] == got[1] && got[0].as_deref() == Some(a.as_str()), "the preview of {} characters: the store with the rebuild gives {}, the control store gives {}", KEPT_PREVIEW_CHARS + 1, name(&got[0]), name(&got[1]));
    Ok(())
}

/// The reproducer of the review of change 3a-2, part 1, with every check of gate T (docs/DESIGN-UPGRADE.md, gate T;
/// ANU-82): the steps of `two_texts_of_one_span_id`, and the previews of 200 and of 201 characters are the start of
/// A (the root at 10, which gives the summary its preview) before the rebuild, after it, after a reopen and after
/// `purge_deleted`, in the store with the rebuild and in the control store, with the cut off and on.
#[test]
fn the_reproducer_of_the_pieces_review() -> Result<()> {
    fn check(when: &str, stores: &[Store; 2], a: &str) -> Result<()> {
        for (st, name) in stores.iter().zip(["the store with the rebuild", "the control store"]) {
            for n in [KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1] {
                let want: String = a.chars().take(n).collect();
                assert_eq!(input_preview(st, n)?, Some(want), "{when}, {name}: the preview of {n} characters");
            }
        }
        Ok(())
    }
    for cut in [false, true] {
        let o = Options { indexing_threads: 1, cluster_by_trace: false, final_segment_bytes: 1, ..opts(Durability::Os) };
        let (stores, dirs) = pair(&format!("reproducer-{cut}"), &o, cut)?;
        let span = |id: &str, parent: Option<&str>, at: i64, mark: &str| {
            let mut s = sp("t", id, at, mark);
            s.parent_span_id = parent.map(str::to_string);
            s
        };
        let a = long("aaa");
        testing::dirty(&stores[0], 0);
        each(&stores, |st| {
            st.upsert(vec![span("o", Some("s"), 20, "childtext")])?;
            st.upsert(vec![span("s", None, 10, "aaa")])?;
            let mut later = vec![span("s", None, HOUR + 10, "bbb")];
            later.extend((0..10).map(|i| span(&format!("k{i}"), Some("s"), HOUR + 20 + i, "other")));
            st.write(later)?;
            st.commit().map(drop)
        })?;
        check(&format!("cut {cut}, before the rebuild"), &stores, &a)?;
        testing::dirty(&stores[0], 1);
        each(&stores, |st| {
            st.upsert(vec![span("o", Some("s"), 20, "changed")])?;
            st.commit().map(drop)
        })?;
        assert_eq!(testing::rebuild_counts(&stores[0])[1..4], [1, 1, 1], "cut {cut}: hour 0 is rebuilt: the root s is copied, the child o is read back");
        check(&format!("cut {cut}, after the rebuild"), &stores, &a)?;
        close(stores)?;
        let stores = [open_forced(&dirs[0], &o, cut, 0)?, open_control(&dirs[1], &o)?];
        check(&format!("cut {cut}, opened again"), &stores, &a)?;
        each(&stores, |st| st.purge_deleted().map(drop))?;
        check(&format!("cut {cut}, after purge_deleted"), &stores, &a)?;
        same_documents(&stores[0], &stores[1], true).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}

/// The export of a store with forced rebuilds has the same bytes as the export of the store without: every span,
/// and a filter by text, by trace and by time. 400 spans of 20 traces over 6 hours, written in 8 commits, with
/// `upsert`s of old spans; the hook marks by a seed, so hours are rebuilt with documents that were given to the
/// index before the mark, committed documents and pending spans. (Each span has a start of its own: spans with
/// one start come in no promised order.)
#[test]
fn the_export_of_a_store_with_rebuilds_has_the_same_bytes() -> Result<()> {
    for cut in [false, true] {
        let dirs = [dir(&format!("export-{cut}-rebuilt")), dir(&format!("export-{cut}-control"))];
        let o = opts(Durability::None);
        let stores = [open_forced(&dirs[0], &o, cut, 4242)?, open_control(&dirs[1], &o)?];
        let span = |i: i64, version: &str| sp(&format!("t{}", i % 20), &format!("s{i}"), (i % 6) * HOUR + i * 7, &format!("{version}{i}"));
        for commit in 0..8i64 {
            each(&stores, |st| {
                st.write((commit * 50..commit * 50 + 50).map(|i| span(i, "first")).collect::<Vec<_>>())?;
                if commit > 0 {
                    st.upsert((0..10).map(|k| span((commit - 1) * 50 + k * 5, "second")).collect::<Vec<_>>())?;
                }
                st.commit().map(drop)
            })?;
        }
        let n = testing::rebuild_counts(&stores[0]);
        assert!(n[1] >= 100 && n[2] >= 100 && n[3] >= 100 && n[4] >= 10, "cut {cut}: too few rebuilds for the test: {n:?} {:?}", testing::REBUILD_NAMES);
        let queries = [
            ExportQuery::default(),
            ExportQuery { filter: Filter { text: Some(Text::words("second35")), ..Default::default() }, ..Default::default() },
            ExportQuery { filter: Filter { trace_id: Some("t7".into()), ..Default::default() }, ..Default::default() },
            ExportQuery { filter: Filter { from: Some(HOUR), to: Some(3 * HOUR), ..Default::default() }, ..Default::default() },
        ];
        for (i, q) in queries.iter().enumerate() {
            let lines = |st: &Store| -> Result<String> { st.export(q)?.collect() };
            let (got, want) = (lines(&stores[0])?, lines(&stores[1])?);
            assert!(want.lines().count() >= [400, 1, 20, 100][i], "cut {cut}, export {i}: {} lines", want.lines().count());
            same_reads(&format!("cut {cut}"), &[(format!("export {i}"), got)], &[(format!("export {i}"), want)]);
        }
        same_documents(&stores[0], &stores[1], true).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        close(stores)?;
        remove(&dirs);
    }
    Ok(())
}
