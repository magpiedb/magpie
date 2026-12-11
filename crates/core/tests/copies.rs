//! Copies of one span id with different content (gate T of docs/DESIGN-UPGRADE.md, D140 to D144).
//!
//! `write` does not look for an older version of a span: a span id written twice is stored twice, and the copies can
//! differ. Every answer that takes one copy takes it by the copy order (trace.rs `fact_cmp`): the fact part, then
//! the kept texts, then the line of `export`. So an answer is a function of the live documents: it does not change
//! with the order in which the copies came, a reopen with nothing in the writer's cache, or a merge. These tests
//! write the same copies in each order and compare the answers.

use std::path::PathBuf;
use std::sync::Mutex;

use magpiedb::*;

const N: usize = KEPT_PREVIEW_CHARS;
const H: i64 = 3_600_000;

/// One test at a time: the counters of `testing` count for the whole process.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-copies-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// Nothing in the writer's cache: every commit reads the spans of a trace from the index.
fn no_cache() -> Options {
    Options { trace_cache_spans: 0, ..manual() }
}

/// A span of trace "t". `parent` None: a root.
fn sp(id: &str, parent: Option<&str>, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new("t", id, "agent_run", at);
    (s.parent_span_id, s.ended_at, s.input, s.output) = (parent.map(str::to_string), Some(at + 5), input.to_string(), output.to_string());
    s
}

/// A text of 300 characters that starts with `tag`.
fn long(tag: &str) -> String {
    let mut s = tag.to_string();
    while s.chars().count() < 300 {
        s.push_str(" word é 漢");
    }
    s.chars().take(300).collect()
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Trace "t" (its summary), with previews of `n` characters.
fn traces(st: &Store, n: usize) -> Vec<TraceRef> {
    let filter = TraceFilter { trace_id: Some("t".into()), ..Default::default() };
    st.find_traces(&TraceQuery { filter, sort: Sort::Oldest, limit: 1000, preview_chars: Some(n), ..Default::default() }).unwrap().traces
}

/// What the tests compare: the summaries with previews of 200 and of 201 characters, the session rows, every span
/// of "t" and `get_span` of each of its span ids.
fn answers(st: &Store) -> String {
    let sessions = st.find_sessions(&SessionQuery { limit: 1000, ..Default::default() }).unwrap().sessions;
    let spans = st.get_trace("t").unwrap();
    let mut ids: Vec<&str> = spans.iter().map(|s| s.span_id.as_str()).collect();
    ids.dedup();
    let one: Vec<Option<Span>> = ids.iter().map(|id| st.get_span("t", id).unwrap()).collect();
    format!("{:?}\n{:?}\n{sessions:?}\n{spans:?}\n{one:?}", traces(st, N), traces(st, N + 1))
}

/// The input previews of trace "t" with 200 and with 201 characters.
fn input_previews(st: &Store) -> (String, String) {
    let of = |n| traces(st, n).into_iter().find(|t| t.trace_id == "t").and_then(|t| t.input_preview).unwrap_or_default();
    (of(N), of(N + 1))
}

/// Root s at H+10 with input B and ten children with no input; root s at 10 with input A. The summary takes the
/// root at 10 (the earlier start), so its kept preview is the start of A. The long preview must be of the same
/// copy: before, it took the first live copy of s in the index, which can be the one at H+10.
#[test]
fn the_two_previews_take_the_same_copy() {
    let _one = one();
    let (a, b) = (long("A"), long("B"));
    for a_first in [false, true] {
        let d = dir(&format!("two-previews-{a_first}"));
        let st = Store::open(&d, manual()).unwrap();
        let mut late = vec![sp("s", None, H + 10, &b, "")];
        late.extend((0..10).map(|i| sp(&format!("c{i}"), Some("s"), H + 20 + i, "", "")));
        let early = vec![sp("s", None, 10, &a, "")];
        let (first, second) = if a_first { (early, late) } else { (late, early) };
        st.write(first).unwrap();
        st.commit().unwrap();
        st.write(second).unwrap();
        st.commit().unwrap();
        assert_eq!(input_previews(&st), (cut(&a, N), cut(&a, N + 1)), "A first: {a_first}");
        st.close().unwrap();
        let st = Store::open(&d, no_cache()).unwrap();
        assert_eq!(input_previews(&st), (cut(&a, N), cut(&a, N + 1)), "A first: {a_first}, opened again");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Two copies of root s with one start, equal in the fact part. (a) Their texts differ in the first 200 characters:
/// the summary takes the copy with the smaller kept texts (part 2 of the copy order), and the long preview is of
/// that copy; (c) the same, with texts equal in their first 200 bytes. (b) Their texts are equal in the first 200
/// characters and differ after: the long preview starts with the kept one, but which copy it is can depend on the
/// order of the index (the limit of D142).
#[test]
fn copies_with_one_start_and_two_texts() {
    let _one = one();
    let x = long("X");
    let cases = [
        ("a", long("A"), long("a"), long("B"), long("b"), true),
        ("b", cut(&x, N) + "1 after the kept part", String::new(), cut(&x, N) + "2 after the kept part", String::new(), false),
        // (c) As (a), and equal in their first 200 BYTES (100 characters of 2 bytes): "starts with" is on characters.
        ("c", "é".repeat(100) + &long("1"), String::new(), "é".repeat(100) + &long("2"), String::new(), true),
    ];
    for (case, in_a, out_a, in_b, out_b, exact) in cases {
        // A cost whose whole nano-dollars (4,427,787,762,551,001) do not come back through `n / 1e9` (they give
        // ...002): a stored copy must be compared with its stored nano-dollars, or it is not equal to itself.
        let costly = |mut s: Span| {
            s.cost = Some(4_427_787.762_551);
            s
        };
        let copy_a = costly(sp("s", None, 10, &in_a, &out_a));
        let copy_b = costly(sp("s", None, 10, &in_b, &out_b));
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for (a_first, apart, big) in [(true, false, false), (false, false, false), (true, true, false), (false, true, false), (true, true, true), (false, true, true)] {
            testing::BIG_TRACE_SPANS.set(if big { 1 } else { 256 });
            let d = dir(&format!("one-start-{case}-{a_first}-{apart}-{big}"));
            let st = Store::open(&d, manual()).unwrap();
            let (first, second) = if a_first { (copy_a.clone(), copy_b.clone()) } else { (copy_b.clone(), copy_a.clone()) };
            st.write(vec![first]).unwrap();
            if apart {
                st.commit().unwrap();
            }
            st.write(vec![second, sp("c", Some("s"), 20, "", "")]).unwrap();
            st.commit().unwrap();
            let ctx = format!("case {case}, A first {a_first}, two commits {apart}, big {big}");
            let t = &traces(&st, N)[0];
            let (kept_in, kept_out) = (t.input_preview.clone().unwrap(), t.output_preview.clone().unwrap());
            let (_, long_in) = input_previews(&st);
            assert!(long_in.starts_with(&kept_in), "{ctx}: the long preview {long_in:?} does not start with the kept one {kept_in:?}");
            if exact {
                assert_eq!((kept_in.as_str(), kept_out.as_str(), long_in.as_str()), (cut(&in_a, N).as_str(), cut(&out_a, N).as_str(), cut(&in_a, N + 1).as_str()), "{ctx}");
            }
            seen.push((kept_in.clone(), kept_out.clone(), if exact { long_in.clone() } else { String::new() }));
            // A commit with nothing in the cache makes the summary again from the index.
            st.close().unwrap();
            let st = Store::open(&d, no_cache()).unwrap();
            st.upsert(vec![sp("c", Some("s"), 20, "", "")]).unwrap();
            st.commit().unwrap();
            let t = &traces(&st, N)[0];
            assert_eq!((t.input_preview.clone().unwrap(), t.output_preview.clone().unwrap()), (kept_in, kept_out), "{ctx}, made again from the index");
            st.close().unwrap();
            let _ = std::fs::remove_dir_all(&d);
        }
        testing::BIG_TRACE_SPANS.set(256);
        assert!(seen.windows(2).all(|w| w[0] == w[1]), "case {case}: {seen:?}");
    }
}

/// Finding 2 of the review of the design: copies of the root with one start and two sessions. The writer that
/// remembers the trace took the copy that came first, and a writer that made the summary again from the index took
/// the first in the index. Now both take the least by the copy order (session "sA" before "sB"), and the texts of
/// that copy: its texts are the larger ones ("Z" after "A"), so a read of the stored copies that is not held to the
/// fact part takes the other text.
#[test]
fn a_summary_read_again_from_the_index_is_the_same() {
    let _one = one();
    let copy = |session: &str, text: &str| {
        let mut s = sp("s", None, 100, &long(text), &long(&text.to_lowercase()));
        s.session_id = Some(session.to_string());
        s
    };
    for a_first in [true, false] {
        let d = dir(&format!("again-{a_first}"));
        let st = Store::open(&d, manual()).unwrap();
        let (first, second) = if a_first { (copy("sA", "Z"), copy("sB", "A")) } else { (copy("sB", "A"), copy("sA", "Z")) };
        st.write(vec![first]).unwrap();
        st.commit().unwrap();
        st.write(vec![sp("z", Some("s"), 0, "", ""), second]).unwrap();
        st.commit().unwrap();
        let t = traces(&st, N + 1).remove(0);
        assert_eq!((t.session_id.as_deref(), t.input_preview.as_deref()), (Some("sA"), Some(cut(&long("Z"), N + 1).as_str())), "A first: {a_first}");
        let before = answers(&st);
        st.close().unwrap();
        let st = Store::open(&d, no_cache()).unwrap();
        st.upsert(vec![sp("y", Some("s"), 50, "", "")]).unwrap();
        st.commit().unwrap();
        st.delete_trace("nothing").unwrap(); // a commit that touches nothing
        let after = answers(&st).replace(&format!("{:?}", sp("y", Some("s"), 50, "", "")), "");
        let t = traces(&st, N + 1).remove(0);
        assert_eq!((t.session_id.as_deref(), t.input_preview.as_deref()), (Some("sA"), Some(cut(&long("Z"), N + 1).as_str())), "A first: {a_first}, made again from the index");
        let sessions: Vec<String> = st.find_sessions(&SessionQuery { limit: 10, ..Default::default() }).unwrap().sessions.into_iter().map(|s| s.session_id).collect();
        assert_eq!(sessions, ["sA"], "A first: {a_first}");
        // The summary got one more span; the copies and the previews are the same.
        let strip = |a: &str| a.lines().nth(3).unwrap_or_default().to_string();
        assert_eq!(strip(&after).replace(", ", ""), strip(&before).replace(", ", ""), "A first: {a_first}: the copies");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Copies of one span id with one start and another root flag or end (D141): each is alone on the key of a pick, and
/// the text of a source must be of the copy that the pick took. (i) The root R and a copy P with a parent: the input
/// of the root, made again from the index. (ii) The root R with no end and a copy P that ended: the root gives the
/// output; then an earlier root comes, and the output is of the span that ended last, P, not the text that the
/// writer kept of R.
#[test]
fn copies_with_another_root_flag_or_end() {
    let _one = one();
    let with = |s: Span, parent: Option<&str>, end: Option<i64>| Span { parent_span_id: parent.map(str::to_string), ended_at: end, ..s };
    for r_first in [true, false] {
        let d = dir(&format!("flag-{r_first}"));
        let st = Store::open(&d, manual()).unwrap();
        let r = with(sp("s", None, 100, &long("R in"), ""), None, None);
        let p = with(sp("s", None, 100, &long("P in"), ""), Some("x"), Some(150));
        st.write(if r_first { vec![r, p] } else { vec![p, r] }).unwrap();
        st.commit().unwrap();
        st.close().unwrap();
        let st = Store::open(&d, no_cache()).unwrap();
        st.upsert(vec![sp("y", Some("s"), 120, "", "")]).unwrap();
        st.commit().unwrap();
        assert_eq!(input_previews(&st), (cut(&long("R in"), N), cut(&long("R in"), N + 1)), "(i) R first: {r_first}");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);

        let d = dir(&format!("end-{r_first}"));
        let st = Store::open(&d, manual()).unwrap();
        let r = with(sp("s", None, 10, "", &long("partial")), None, None);
        let p = with(sp("s", None, 10, "", &long("full")), Some("x"), Some(30));
        st.write(if r_first { vec![r, p] } else { vec![p, r] }).unwrap();
        st.commit().unwrap();
        assert_eq!(traces(&st, N)[0].output_preview, Some(cut(&long("partial"), N)), "(ii) R first: {r_first}: the root's output");
        st.write(vec![with(sp("z", None, 5, "", ""), None, None)]).unwrap();
        st.commit().unwrap();
        assert_eq!(traces(&st, N)[0].output_preview, Some(cut(&long("full"), N)), "(ii) R first: {r_first}: the output of the span that ended last");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Releases a merge that the hook `HOLD_MERGE_END` holds, also when the test fails: a held merge keeps its store
/// from closing.
struct Release;
impl Drop for Release {
    fn drop(&mut self) {
        testing::HOLD_RELEASE.store(true, std::sync::atomic::Ordering::Relaxed);
        testing::HOLD_MERGE_END.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The review of gate T, P1 (D143): the pages of ONE commit while a normal background merge moves the documents.
/// Two copies of span s with one start (names A and B, inputs A and B) and unrelated spans, in eight or more small
/// commits until the merge rule starts a merge; the hook `HOLD_MERGE_END` holds that merge before it publishes (it
/// changes the timing only). A read-only store reads page 1 (one row) of `trace_spans`, or of `search_query` with
/// a preview of one character; then the merge is let go, and once the segments changed (no write, no commit: the
/// same commit), the read-only store refreshes and reads page 2 with the cursor of page 1. The two pages must be
/// A and B once each, in the copy order (A first). Before the fix the cursor skipped a count of rows in the order
/// of their places in the index, which the merge changed: the pages were A and A (`/tmp/magpie-gate-t-review.md`).
#[test]
fn pages_of_one_commit_survive_a_merge() {
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::{Duration, Instant};
    let _one = one();
    let mut pages = Vec::new();
    for search in [false, true] {
        let d = dir(&format!("merge-pages-{search}"));
        let st = Store::open(&d, manual()).unwrap();
        testing::HOLD_WAITING.store(false, Relaxed);
        testing::HOLD_RELEASE.store(false, Relaxed);
        testing::HOLD_MERGE_END.store(true, Relaxed);
        let release = Release;
        let began = testing::MERGES_STARTED.load(Relaxed);
        for i in 0..100i64 {
            let mut batch: Vec<Span> = (0..if i == 0 { 22 } else { 20 }).map(|j| Span::new(format!("other{i}"), format!("c{j}"), "agent_run", i * 100 + j + 20)).collect();
            if i < 2 {
                let (name, text) = if i == 0 { ("A", "A text") } else { ("B", "B text") };
                let mut s = sp("s", None, 10, text, "");
                s.name = name.into();
                batch.push(s);
            }
            st.write(batch).unwrap();
            st.commit().unwrap();
            if testing::MERGES_STARTED.load(Relaxed) > began {
                break;
            }
        }
        let until = Instant::now() + Duration::from_secs(60);
        while !testing::HOLD_WAITING.load(Relaxed) {
            assert!(Instant::now() < until, "search {search}: no merge reached the hold");
            std::thread::sleep(Duration::from_millis(5));
        }
        let rd = Store::open(&d, Options { read_only: true, ..Default::default() }).unwrap();
        // One row per page: the name of the copy (`trace_spans`), or its input (`search_query`, a preview of 1).
        let page = |cursor: Option<String>| -> (String, Option<String>) {
            if search {
                let filter = Filter { trace_id: Some("t".into()), ..Default::default() };
                let p = rd.search_query(&SearchQuery { filter, sort: Sort::Oldest, limit: 1, cursor, preview_chars: Some(1) }).unwrap();
                (p.spans.into_iter().map(|r| r.input_preview.unwrap()).collect(), p.next_cursor)
            } else {
                let p = rd.trace_spans(&TraceSpansQuery { trace_id: "t".into(), limit: 1, cursor }).unwrap();
                (p.spans.into_iter().map(|r| r.name).collect(), p.next_cursor)
            }
        };
        let (first, cursor) = page(None);
        // The merge saves the `meta.json` of the span index with other segments and the same commit payload.
        let meta = || std::fs::read_to_string(magpiedb::testing::live(&d).join("meta.json")).unwrap();
        let had = meta();
        drop(release);
        let until = Instant::now() + Duration::from_secs(60);
        while meta() == had {
            assert!(Instant::now() < until, "search {search}: the merge did not publish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let payload = |m: &str| m.split("\"payload\"").nth(1).map(str::to_string);
        assert_eq!(payload(&meta()), payload(&had), "search {search}: the merge changed the commit");
        rd.refresh().unwrap();
        let (second, _) = page(cursor);
        drop(rd);
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
        pages.push((if search { "search_query" } else { "trace_spans" }, [first, second]));
    }
    for (list, got) in &pages {
        assert_eq!(got, &["A", "B"], "{list}: a merge with no new write must not repeat or skip a copy (all: {pages:?})");
    }
}

/// A page that ends inside the copies of one key, in one segment (D143): R1 (start 5), the copies A, C, B of span
/// s (start 10, written in that order), then R2 (start 6). A page of three rows keeps four candidates: R1, A, C, B
/// fill the heap, and R2 pushes the worst out: a copy of s chosen by its place, the first one, A. Every copy of the
/// worst row stays a candidate, so the page is R1, R2 and the least copy, A; the next page is B, C. For `trace_spans` (the names) and
/// `search_query` (the inputs, a preview of one character).
#[test]
fn a_page_ends_inside_the_copies_of_one_key() {
    let _one = one();
    for search in [false, true] {
        let d = dir(&format!("page-in-copies-{search}"));
        let st = Store::open(&d, Options { indexing_threads: 1, ..manual() }).unwrap();
        let row = |id: &str, at: i64, name: &str| {
            let mut s = sp(id, if id == "s" { None } else { Some("s") }, at, name, "");
            s.name = name.into();
            s
        };
        st.write(vec![row("r1", 5, "R"), row("s", 10, "A"), row("s", 10, "C"), row("s", 10, "B"), row("r2", 6, "S")]).unwrap();
        st.commit().unwrap();
        let page = |cursor: Option<String>, limit: usize| -> (Vec<String>, Option<String>) {
            if search {
                let filter = Filter { trace_id: Some("t".into()), ..Default::default() };
                let p = st.search_query(&SearchQuery { filter, sort: Sort::Oldest, limit, cursor, preview_chars: Some(1) }).unwrap();
                (p.spans.into_iter().map(|r| r.input_preview.unwrap()).collect(), p.next_cursor)
            } else {
                let p = st.trace_spans(&TraceSpansQuery { trace_id: "t".into(), limit, cursor }).unwrap();
                (p.spans.into_iter().map(|r| r.name).collect(), p.next_cursor)
            }
        };
        let (first, cursor) = page(None, 3);
        let (second, _) = page(cursor, 3);
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!((first, second), (vec!["R".to_string(), "S".into(), "A".into()], vec!["B".to_string(), "C".into()]), "search {search}");
    }
}

/// Copies in two segments; the segments are written again by `purge_deleted`: every answer is the same.
#[test]
fn a_merge_between_two_reads_changes_no_answer() {
    let _one = one();
    let other = |id: &str, at: i64| {
        let mut s = Span::new("other", id, "tool_call", at);
        s.input = long("other");
        s
    };
    for a_first in [true, false] {
        let d = dir(&format!("merge-{a_first}"));
        let st = Store::open(&d, manual()).unwrap();
        let mut a = sp("s", None, 10, &long("A"), &long("a"));
        a.model = Some("m1".into());
        let mut b = sp("s", None, 10, &long("B"), &long("b"));
        b.model = Some("m2".into());
        let (first, second) = if a_first { (a, b) } else { (b, a) };
        st.write(vec![first, other("o1", 10), sp("c", Some("s"), 30, "", &long("C"))]).unwrap();
        st.commit().unwrap();
        st.write((0..20).map(|i| other(&format!("p{i}"), 20 + i)).chain([second, sp("s", None, 40, &long("D"), "")]).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        let before = answers(&st);
        let segments = |st: &Store| st.segments().unwrap().into_iter().map(|s| s.id).collect::<Vec<_>>();
        let had = segments(&st);
        st.delete_trace("other").unwrap();
        let purged = st.purge_deleted().unwrap();
        assert!(purged.segments_rewritten > 0 && segments(&st) != had, "A first: {a_first}: no segment was written again: {purged:?}");
        assert_eq!(answers(&st), before, "A first: {a_first}: after the purge");
        st.close().unwrap();
        let st = Store::open(&d, no_cache()).unwrap();
        assert_eq!(answers(&st), before, "A first: {a_first}: opened again");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Four copies of span s with one start: two that differ in the fact part, and two that are equal in parts 1 and
/// 2 of the copy order and differ only in their attributes (part 3, the line). Written in every order, each in a
/// commit of its own: `get_span` and `get_trace` give one answer. `get_span` gives the copy with the latest start,
/// and of copies that start together the first one of `get_trace`.
#[test]
fn get_span_and_get_trace_order_copies() {
    let _one = one();
    let copy = |name: &str, attr: Option<i64>| {
        let mut s = sp("s", None, 10, "in", "out");
        s.name = name.to_string();
        s.attributes = attr.map(|v| serde_json::json!({ "k": v }));
        s
    };
    let copies = [copy("y", Some(2)), copy("x", None), copy("y", Some(1)), copy("y", None)];
    let mut orders: Vec<Vec<usize>> = vec![vec![]];
    for _ in 0..copies.len() {
        let mut next = Vec::new();
        for o in &orders {
            next.extend((0..copies.len()).filter(|i| !o.contains(i)).map(|i| [o.clone(), vec![i]].concat()));
        }
        orders = next;
    }
    assert_eq!(orders.len(), 24);
    let mut seen: Option<(Option<Span>, Vec<Span>)> = None;
    for (n, order) in orders.iter().enumerate() {
        let d = dir(&format!("order-{n}"));
        let st = Store::open(&d, manual()).unwrap();
        for &i in order {
            st.write(vec![copies[i].clone()]).unwrap();
            st.commit().unwrap();
        }
        let got = (st.get_span("t", "s").unwrap(), st.get_trace("t").unwrap());
        assert_eq!(got.0.as_ref(), got.1.first(), "order {order:?}: get_span is the first copy of get_trace");
        assert_eq!(got.0.as_ref().map(|s| s.name.as_str()), Some("x"), "order {order:?}: the least fact part");
        match &seen {
            None => seen = Some(got),
            Some(s) => assert_eq!(&got, s, "order {order:?}"),
        }
        // A copy with a later start is the one of `get_span`.
        st.write(vec![copy("z", None)].into_iter().map(|mut s| {
            (s.started_at, s.ended_at) = (11, Some(20));
            s
        }).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        assert_eq!(st.get_span("t", "s").unwrap().map(|s| s.name), Some("z".to_string()), "order {order:?}");
        st.close().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A store with no copies does the work it did before: the same stored spans read at a commit and for a page of
/// long previews (the counts are the ones of the code before gate T, run on it), and no pick ever meets copies.
#[test]
fn a_store_with_no_copies_reads_what_it_read() {
    let _one = one();
    let d = dir("no-copies");
    let st = Store::open(&d, manual()).unwrap();
    for t in 0..60i64 {
        let tid = format!("t{t:02}");
        let mut spans = vec![sp("r", None, t * 1000, &long(&format!("in {tid}")), &long(&format!("out {tid}")))];
        if t % 3 == 0 {
            // The root has no text: the input comes from a child, the output from the child that ended last.
            spans[0].input.clear();
            spans[0].output.clear();
            spans.push(sp("c1", Some("r"), t * 1000 + 1, &long(&format!("child in {tid}")), &long("early out")));
            spans.push(sp("c2", Some("r"), t * 1000 + 2, "", &long(&format!("child out {tid}"))));
        }
        for s in &mut spans {
            s.trace_id = tid.clone();
        }
        st.write(spans).unwrap();
    }
    st.commit().unwrap();
    st.close().unwrap();
    // Nothing in the cache: the commit reads the stored spans that give the previews.
    let st = Store::open(&d, no_cache()).unwrap();
    let ties = testing::COPY_TIES.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    let work = testing::work_now()[7];
    st.upsert((0..60i64).map(|t| {
        let mut s = sp("late", Some("r"), t * 1000 + 3, "", "");
        s.trace_id = format!("t{t:02}");
        s
    }).collect::<Vec<_>>()).unwrap();
    st.commit().unwrap();
    let commit_reads = testing::work_now()[7] - work;
    let page = |n: usize| {
        let before = testing::PREVIEW_READS.get();
        let got = st.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 50, preview_chars: Some(n), ..Default::default() }).unwrap();
        assert_eq!(got.traces.len(), 50);
        let after = testing::PREVIEW_READS.get();
        [after[0] - before[0], after[1] - before[1]]
    };
    let (kept, long_page) = (page(N), page(N + 1));
    let ties = testing::COPY_TIES.each_ref().map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).iter().zip(ties).map(|(a, b)| a - b).collect::<Vec<_>>();
    eprintln!("no copies: stored spans read at the commit {commit_reads}; a page of 50 with previews of 200: {kept:?}, of 201: {long_page:?}; copies met {ties:?}");
    // 60 traces: 40 whose root gives both texts (one stored span each), 20 whose texts come from two children.
    assert_eq!(commit_reads, 80);
    // 50 rows: 33 roots with both texts, 17 traces with the texts of two children; one summary per row.
    assert_eq!((kept, long_page), ([0, 50], [67, 50]));
    assert_eq!(ties, [0, 0], "a pick or a long preview met copies in a store with none");
    st.close().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// Found by the model test of ANU-72 change 3b-2 (seed 5013 of `model_cut`, with pieces on and off): two copies of
/// the root span with one start and other names. The root is the least copy by D140 ("Plan" would be its name only
/// if "Plan" were the least): `root: {name}` is answered by the summary's name (the least copy), but a root filter
/// that needs the spans (here with a text) is answered by a join that takes ANY copy of the root. So the two root
/// filters disagree on one trace. A rare case (one span id written two times with other names): item 33 of
/// ANU-81 (gate T), a limit line in docs/FINDINGS.md F68. Ignored until it is fixed; run it with `--ignored` to see it fail.
#[test]
#[ignore = "ANU-81: a root filter that needs the spans takes any copy of the root, not the least (D140)"]
fn a_root_filter_takes_the_least_copy_of_the_root() {
    let _g = one();
    let d = dir("root-filter");
    let st = Store::open(&d, manual()).unwrap();
    let mut a = sp("r", None, 0, "same words", "out");
    a.name = "copy".into();
    let mut b = a.clone();
    b.name = "search web".into();
    st.write(vec![a, b]).unwrap();
    st.commit().unwrap();
    let root = |f: Filter| st.find_traces(&TraceQuery { root: Some(f), limit: 10, ..Default::default() }).unwrap().count;
    let by_name = root(Filter { name: Some("search web".into()), ..Default::default() });
    let with_text = root(Filter { name: Some("search web".into()), text: Some(Text::Words("same".into())), ..Default::default() });
    // The least copy is named "copy": the root is not named "search web".
    assert_eq!((by_name, with_text), (0, 0), "root: {{name}} and root: {{name, text}} on the same trace");
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}
