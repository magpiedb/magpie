//! What a list of the newest traces of one user costs, in counts and not in times (ANU-132, docs/plans/FAST-READS.md):
//! columns opened, strings read from the dictionary of a column and the walks for them (`testing::COLUMN_WALKS`),
//! strings read from the term dictionary of the index, segments given to the search threads (`testing::LIST_WORK`).
//!
//! The answers themselves are compared with the code from before ANU-132 by `src/list_tests.rs` and with a reference
//! written by hand by `tests/model.rs`. Here every answer is checked too, but the point is the work.

use magpiedb::*;

const OPENED: usize = 0;
const COLUMN_STRINGS: usize = 1;
const TERM_STRINGS: usize = 2;
const POOLED: usize = 3;
const SIZED: usize = 4;

struct Dir(std::path::PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("magpie-list-work-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

fn trace(id: &str, user: &str, at: i64) -> Span {
    let mut s = Span::new(id, format!("{id}-s"), "agent_run", at);
    (s.user_id, s.session_id, s.name) = (Some(user.into()), Some(format!("session {}", at % 3)), format!("run {}", at % 5));
    (s.input, s.output) = (format!("question of {id}"), format!("answer of {id}"));
    s
}

fn of_user(user: &str, limit: usize) -> TraceQuery {
    TraceQuery { filter: TraceFilter { user_id: Some(user.into()), ..Default::default() }, limit, ..Default::default() }
}

/// The work of one call on this thread. The columns of a segment are opened by each call, so a call costs the same
/// every time.
fn work<T>(call: impl FnOnce() -> Result<T>) -> (T, [u64; 5]) {
    testing::LIST_WORK.set([0; 5]);
    let got = call().unwrap();
    (got, testing::LIST_WORK.get())
}

fn segments(st: &Store) -> u64 {
    st.segments().unwrap().iter().filter(|s| s.index == "traces").count() as u64
}

/// The calls of this thread take the term files as files in memory, as they are after a write or a while after a start.
/// (`testing::TERM_FILES`: on a machine with little memory the system could say no, and the counts would move.)
/// `commits` commits, one segment of the traces index each (under 8: no merge starts). Commit `i` has the traces
/// that `of(i)` names, and 40 traces of other users.
fn store(tag: &str, commits: usize, of: impl Fn(usize) -> Vec<Span>) -> (Dir, Store) {
    testing::TERM_FILES.set(Some(|_| true));
    let dir = Dir::new(tag);
    let st = Store::open(&dir.0, opts()).unwrap();
    for i in 0..commits {
        let mut spans = of(i);
        spans.extend((0..40).map(|k| trace(&format!("other-{i}-{k}"), &format!("v{k}"), (i * 10_000 + k) as i64)));
        st.write(spans).unwrap();
        st.commit().unwrap();
    }
    assert_eq!(segments(&st), commits as u64, "{tag}: one segment per commit");
    (dir, st)
}

/// Step 1: the ids need the time column and the id column of the segments that have the user, and nothing of a row.
#[test]
fn the_ids_of_a_user_open_no_column_of_a_row() {
    let (_dir, st) = store("ids", 3, |i| (0..20).map(|k| trace(&format!("t-{i}-{k:02}"), "u", (i * 10_000 + k) as i64)).collect());
    let reads = testing::PREVIEW_READS.get();
    let (ids, w) = work(|| st.find_trace_ids(&of_user("u", 50)));
    assert_eq!((ids.count, ids.trace_ids.len()), (60, 50));
    assert_eq!(w[OPENED], 2 * 3, "the time and the ids of each of the 3 segments, each opened once: {w:?}");
    assert_eq!(testing::PREVIEW_READS.get(), reads, "no preview is read, also when the query asks for one");
    let (_, w) = work(|| st.find_trace_ids(&TraceQuery { preview_chars: Some(20), ..of_user("u", 50) }));
    assert_eq!(w[OPENED], 2 * 3);
    assert_eq!(testing::PREVIEW_READS.get(), reads);
    // The same page as the full list, and the cursor of one works in the other.
    let full = st.find_traces(&of_user("u", 50)).unwrap();
    assert_eq!(ids.trace_ids, full.traces.iter().map(|t| t.trace_id.clone()).collect::<Vec<_>>());
    assert_eq!((ids.count, &ids.next_cursor), (full.count, &full.next_cursor));
    let next = TraceQuery { cursor: ids.next_cursor, ..of_user("u", 50) };
    let (a, b) = (st.find_trace_ids(&next).unwrap(), st.find_traces(&next).unwrap());
    assert_eq!(a.trace_ids, b.traces.iter().map(|t| t.trace_id.clone()).collect::<Vec<_>>());
    assert_eq!((a.trace_ids.len(), a.next_cursor, b.next_cursor), (10, None, None));
}

/// Step 2: the ids come from the term dictionary, with no block of the column's dictionary. A full row takes its
/// name, user and session from there too. The root span id has no terms (schema 13): it stays a column read.
#[test]
fn the_strings_come_from_the_term_dictionary() {
    let (_dir, st) = store("strings", 3, |i| (0..20).map(|k| trace(&format!("t-{i}-{k:02}"), "u", (i * 10_000 + k) as i64)).collect());
    let (ids, w) = work(|| st.find_trace_ids(&of_user("u", 50)));
    assert_eq!(ids.trace_ids.len(), 50);
    // 51: the list reads one more row, to know if there is a next page.
    assert_eq!((w[COLUMN_STRINGS], w[TERM_STRINGS]), (0, 51), "{w:?}");
    let (full, w) = work(|| st.find_traces(&of_user("u", 50)));
    assert_eq!(full.traces.len(), 50);
    assert_eq!((w[COLUMN_STRINGS], w[TERM_STRINGS]), (50, 51 + 3 * 50), "the root span ids; the ids, names, users and sessions: {w:?}");
    // The place of a cursor's id, in each segment that can hold a row after it.
    let (_, w) = work(|| st.find_trace_ids(&TraceQuery { cursor: ids.next_cursor, ..of_user("u", 50) }));
    assert_eq!(w[COLUMN_STRINGS], 0, "{w:?}");
}

/// Step 3: the list of a user with few traces runs on the thread that asks, opens the time column once, and opens
/// nothing of a segment that has no trace of the user.
#[test]
fn a_short_list_uses_no_search_thread() {
    testing::SPREAD_DOCS.set(0); // these stores are small: without this nothing is spread, before and after
    let has = |i: usize| i == 1 || i == 4;
    let (_dir, st) = store("short", 6, |i| if has(i) { (0..5).map(|k| trace(&format!("t-{i}-{k}"), "u", (i * 10_000 + k) as i64)).collect() } else { vec![] });
    for limit in [3, 50] {
        let (ids, w) = work(|| st.find_trace_ids(&of_user("u", limit)));
        assert_eq!((ids.count, ids.trace_ids.len()), (10, limit.min(10)));
        assert_eq!(w[POOLED], 0, "{w:?}");
        assert_eq!(w[SIZED], 6, "one look-up per segment: {w:?}");
        // Limit 3: the newest of the two segments holds the page. The other one is asked for its time and counted.
        assert_eq!(w[OPENED], if limit == 3 { 3 } else { 4 }, "limit {limit}: {w:?}");
    }
    // A user that is not there: nothing is opened.
    let (none, w) = work(|| st.find_trace_ids(&of_user("nobody", 50)));
    assert_eq!((none.count, none.trace_ids.len(), none.next_cursor), (0, 0, None));
    assert_eq!((w[POOLED], w[OPENED]), (0, 0), "{w:?}");
}

/// Three segments. One user has 4,096 traces in the first two, the other has 4,097 there. (Three, because a list that
/// is not short reads its best segment alone first: the search threads get the others when there are two or more.)
fn sized() -> (Dir, Store) {
    let of = |i: usize| {
        if i == 2 {
            return vec![];
        }
        let mut spans: Vec<Span> = (0..2_048).map(|k| trace(&format!("at-{i}-{k:04}"), "at the bound", (i * 10_000 + k) as i64)).collect();
        spans.extend((0..2_048 + i).map(|k| trace(&format!("over-{i}-{k:04}"), "one over it", (i * 10_000 + k) as i64)));
        spans
    };
    store("sized", 3, of)
}

/// A segment whose term file is not in memory (a cold disk) is read as before ANU-132: the strings from the columns, and
/// the other segments on the search threads, so that nothing waits for one segment after another. What stays: each column
/// is opened once.
#[test]
fn a_list_reads_no_terms_that_are_not_in_memory() {
    testing::SPREAD_DOCS.set(0);
    let (_dir, st) = store("cold", 3, |i| (0..20 + i).map(|k| trace(&format!("t-{i}-{k:02}"), "u", (i * 10_000 + k) as i64)).collect());
    let q = of_user("u", 50);
    let (warm, w) = work(|| st.find_traces(&q));
    assert_eq!(w[TERM_STRINGS], 51 + 3 * 50);
    testing::TERM_FILES.set(Some(|_| false));
    let (cold, w) = work(|| st.find_traces(&q));
    assert_eq!((cold.count, &cold.traces, &cold.next_cursor), (warm.count, &warm.traces, &warm.next_cursor));
    assert_eq!((w[COLUMN_STRINGS], w[TERM_STRINGS]), (50 + 51 + 3 * 50, 0), "{w:?}");
    assert_eq!((w[POOLED], w[SIZED]), (2, 0), "the newest segment, then the two others: {w:?}");
    assert_eq!(w[OPENED], (2 + 16) * 3, "{w:?}");
    let (next, w) = work(|| st.find_trace_ids(&TraceQuery { cursor: cold.next_cursor.clone(), ..q.clone() }));
    assert_eq!((next.trace_ids.len(), w[TERM_STRINGS], w[SIZED]), (13, 0, 0), "{w:?}");
    // The file of the newest segment only: the terms there (22 rows), the columns in the two others (28 rows and the one
    // that tells of a next page).
    static NEWEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let newest = st.segments().unwrap().iter().filter(|s| s.index == "traces").map(|s| s.docs).max().unwrap();
    NEWEST.store(newest, std::sync::atomic::Ordering::Relaxed);
    testing::TERM_FILES.set(Some(|seg| seg.max_doc() == NEWEST.load(std::sync::atomic::Ordering::Relaxed)));
    let (some, w) = work(|| st.find_traces(&q));
    assert_eq!((some.count, &some.traces, &some.next_cursor), (warm.count, &warm.traces, &warm.next_cursor));
    assert_eq!((w[TERM_STRINGS], w[COLUMN_STRINGS]), (4 * 22, 50 + 29 + 3 * 28), "{w:?}");
    assert_eq!((w[POOLED], w[SIZED]), (2, 0), "not a short list: {w:?}");
    // The system is asked: these files were written a moment ago.
    testing::TERM_FILES.set(None);
    if cfg!(unix) {
        let (asked, w) = work(|| st.find_traces(&q));
        assert_eq!(asked.traces, warm.traces);
        assert_eq!((w[TERM_STRINGS], w[POOLED]), (51 + 3 * 50, 0), "{w:?}");
    }
}

/// The three bounds of a short list, each at the bound and one over it (`testing::ShortList`, D553). Over a bound
/// the list goes to the search threads as before, with the same answer.
#[test]
fn a_list_over_a_bound_is_not_short() {
    testing::SPREAD_DOCS.set(0);
    let default = testing::SHORT_LIST.get();
    assert_eq!((default.docs, default.segments, default.index), (4_096, 8, 1_000_000));
    let (_dir, st) = sized();
    let (at, w) = work(|| st.find_trace_ids(&TraceQuery { sort: Sort::Oldest, ..of_user("at the bound", 5_000) }));
    assert_eq!((at.count, at.trace_ids.len(), w[POOLED]), (4_096, 4_096, 0), "{w:?}");
    let (over, w) = work(|| st.find_trace_ids(&TraceQuery { sort: Sort::Oldest, ..of_user("one over it", 5_000) }));
    assert_eq!((over.count, over.trace_ids.len()), (4_097, 4_097));
    assert!(w[POOLED] > 0, "{w:?}");
    // The other two bounds, set to the size of this store and to one less.
    let docs: u64 = st.segments().unwrap().iter().filter(|s| s.index == "traces").map(|s| u64::from(s.docs)).sum();
    let q = of_user("at the bound", 5_000);
    for (bounds, pooled) in [
        (testing::ShortList { segments: 3, ..default }, false),
        (testing::ShortList { segments: 2, ..default }, true),
        (testing::ShortList { index: docs, ..default }, false),
        (testing::ShortList { index: docs - 1, ..default }, true),
    ] {
        testing::SHORT_LIST.set(bounds);
        let (ids, w) = work(|| st.find_trace_ids(&q));
        assert_eq!((ids.count, w[POOLED] > 0), (4_096, pooled), "{bounds:?}: {w:?}");
        // Over the bounds of the index no term is looked up: such a store pays nothing for the question.
        assert_eq!(w[SIZED] == 0, pooled, "{bounds:?}: {w:?}");
    }
}

/// A user with many traces goes the way of before, and pays at most the look-ups until the bound is passed. The
/// columns: the time of each segment, and the ids of the segments that were read. (Before: the time twice, the ids
/// twice in a segment with a row of the page.)
#[test]
fn a_user_with_many_traces_pays_no_more() {
    testing::SPREAD_DOCS.set(0);
    let (_dir, st) = store("many", 6, |i| (0..2_100).map(|k| trace(&format!("t-{i}-{k:04}"), "u", (i * 10_000 + k) as i64)).collect());
    let (ids, w) = work(|| st.find_trace_ids(&of_user("u", 50)));
    assert_eq!((ids.count, ids.trace_ids.len(), &*ids.trace_ids[0]), (12_600, 50, "t-5-2099"));
    assert_eq!(w[SIZED], 2, "2,100 + 2,100 documents pass the bound: {w:?}");
    assert_eq!(w[OPENED], 6 + 1, "the newest segment holds the page: {w:?}");
    assert_eq!((w[COLUMN_STRINGS], w[TERM_STRINGS]), (0, 51), "{w:?}");
    // The newest segment alone is the first round; the 5 others are counted on the search threads, as before.
    assert_eq!(w[POOLED], 5, "{w:?}");
}

/// Deleted documents, segments that hold only scores, and a trace whose user changed: the count is of the live
/// traces, and the ids are right when the two dictionaries of a segment have strings of scores too.
#[test]
fn deletes_and_scores_do_not_move_an_id() {
    testing::SPREAD_DOCS.set(0);
    let (_dir, st) = store("scores", 3, |i| (0..10).map(|k| trace(&format!("t-{i}-{k}"), "u", (i * 10_000 + k) as i64)).collect());
    // A commit with scores only, on ids that sort before, between and after the ids of the traces.
    st.write_scores(["a", "t-0-5", "t-1", "zz"].map(|t| Score::new(t, "quality", 1.0, 1))).unwrap();
    st.commit().unwrap();
    st.write_scores(vec![Score { session_id: Some("session 1".into()), ..Score::new("", "quality", 1.0, 1) }]).unwrap(); // no trace id at all
    st.commit().unwrap();
    st.delete_trace("t-1-9").unwrap();
    st.upsert(vec![trace("t-2-9", "v0", 20_009)]).unwrap(); // was of `u`
    st.commit().unwrap();
    let want: Vec<String> = (0..3).rev().flat_map(|i| (0..10).rev().map(move |k| format!("t-{i}-{k}"))).filter(|t| t != "t-1-9" && t != "t-2-9").collect();
    let (ids, w) = work(|| st.find_trace_ids(&of_user("u", 50)));
    assert_eq!((ids.count, &ids.trace_ids), (28, &want));
    assert_eq!((w[POOLED], w[COLUMN_STRINGS]), (0, 0), "{w:?}");
    st.purge_deleted().unwrap();
    let ids = st.find_trace_ids(&of_user("u", 50)).unwrap();
    assert_eq!((ids.count, ids.trace_ids), (28, want));
}

/// A list of spans opens each column once too. Its ids stay reads of the column: the terms of the span index lie in
/// more pages of a file that may not be in memory (F142). The sessions come from the traces index: terms.
#[test]
fn a_list_of_spans_reads_its_ids_from_the_column() {
    testing::SPREAD_DOCS.set(0);
    let (_dir, st) = store("spans", 3, |i| (0..20).map(|k| trace(&format!("t-{i}-{k:02}"), "u", (i * 10_000 + k) as i64)).collect());
    let q = SearchQuery { filter: Filter { user_id: Some("u".into()), ..Default::default() }, limit: 30, ..Default::default() };
    let (page, w) = work(|| st.search_query(&q));
    assert_eq!((page.spans.len(), &*page.spans[0].trace_id), (30, "t-2-19"));
    // The time and the two ids of each segment: the newest is not enough, and the next round gives the two others to the
    // search threads, as before. It has no count, so its term is not looked up in segments that it may not need.
    assert_eq!(w, [3 + 2 * 3, 2 * 31, 0, 2, 0], "{w:?}");
    let (sessions, w) = work(|| st.find_sessions(&SessionQuery { limit: 2, ..Default::default() }));
    assert_eq!(sessions.sessions.len(), 2);
    assert_eq!(w[COLUMN_STRINGS], 0, "{w:?}");
    assert!(w[TERM_STRINGS] >= 3, "{w:?}");
}

/// The ids of a page are read from a column in one walk per segment, not one by one: each walk unpacks a block of
/// the dictionary at least. Before, the page of 2,000 spans of one trace here had 2,002 walks,
/// and so had the search of 1,000 (two ids per row).
#[test]
fn a_page_of_spans_walks_an_id_column_once_per_segment() {
    let walks = || testing::COLUMN_WALKS.replace(0);
    let dir = Dir::new("page");
    let st = Store::open(&dir.0, opts()).unwrap();
    // Ids in no order of time, and starts that many spans share: ties, also at the cut of a page.
    let id = |i: u64| format!("{:016x}", (i + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let of = |trace: &str, ids: std::ops::Range<u64>| ids.map(|i| Span::new(trace, id(i), "tool_call", (i / 7) as i64)).collect::<Vec<_>>();
    for part in 0..2 {
        st.write(of("big", part * 1_500..(part + 1) * 1_500)).unwrap();
        st.write(of(&format!("other {part}"), 0..300)).unwrap();
        st.commit().unwrap();
    }
    let mut want: Vec<(i64, String)> = (0..3_000).map(|i| ((i / 7) as i64, id(i))).collect();
    want.sort();
    walks();
    let q = TraceSpansQuery { trace_id: "big".into(), limit: 2_000, cursor: None };
    let (page, w) = work(|| st.trace_spans(&q));
    assert_eq!(page.count, 3_000);
    assert!(page.spans.iter().map(|s| (s.started_at, s.span_id.clone())).eq(want[..2_000].iter().cloned()));
    assert_eq!((walks(), w[COLUMN_STRINGS], w[TERM_STRINGS]), (2, 2_002, 0), "the page, the next row and one with its time: one walk in each of the two segments");
    let (rest, w) = work(|| st.trace_spans(&TraceSpansQuery { cursor: page.next_cursor, ..q }));
    assert!(rest.spans.iter().map(|s| (s.started_at, s.span_id.clone())).eq(want[2_000..].iter().cloned()));
    assert_eq!((rest.next_cursor, walks(), w[COLUMN_STRINGS]), (None, 2, 1_002), "the place of the cursor and the page, in the second segment");
    // The search has two id columns, and one trace id for all of its rows.
    let in_trace = SearchQuery { filter: Filter { trace_id: Some("big".into()), ..Default::default() }, sort: Sort::Oldest, limit: 1_000, ..Default::default() };
    let (found, w) = work(|| st.search_query(&in_trace));
    assert!(found.spans.iter().map(|s| (s.started_at, s.span_id.clone())).eq(want[..1_000].iter().cloned()));
    assert!(found.spans.iter().all(|s| s.trace_id == "big"));
    assert_eq!((walks(), w[COLUMN_STRINGS], w[TERM_STRINGS]), (2, 2_002, 0), "the span ids and the trace id, both in the first segment");
}
