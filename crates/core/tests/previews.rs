//! Previews of traces and sessions come from the trace summaries, not from the stored spans (ANU-71).
//!
//! A summary keeps the first `KEPT_PREVIEW_CHARS` characters of the input and of the output of its trace. These
//! tests show two things after every commit of a list of named cases:
//! 1. Every list gives the previews of the documented rule, character for character. The rule is worked out here
//!    from the spans that are live (`texts`), with no look at the store: the root span's text; if the root has no
//!    input, the input of the earliest span that has one; if it has no output, the output of the span that ended
//!    last among those that have one. The same check runs for a list that asks for more characters than a summary
//!    keeps: that list reads the stored spans, as every list did before, so the kept text is also compared with
//!    the start of the stored text.
//! 2. What the lists read (`testing::PREVIEW_READS`, counts): a trace list up to `KEPT_PREVIEW_CHARS` characters
//!    and a session list read no stored span; a span list reads one per row.
//!
//! Each case runs four times: a trace is small or big for the writer (`testing::BIG_TRACE_SPANS`), and the store
//! stays open (the writer remembers the traces) or is opened again after every commit (it remembers nothing, and
//! reads what it needs from the index).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use magpiedb::*;

const N: usize = KEPT_PREVIEW_CHARS;
const HOUR: i64 = 3_600_000;

/// One test at a time: `testing::WORK` counts for the whole process.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-previews-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A span. `parent` None: a root. `end` None: it has not ended.
fn sp(trace: &str, id: &str, parent: Option<&str>, at: i64, end: Option<i64>, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "agent_run", at);
    (s.parent_span_id, s.ended_at, s.input, s.output) = (parent.map(str::to_string), end, input.to_string(), output.to_string());
    s
}

fn in_session(mut s: Span, session: &str) -> Span {
    s.session_id = Some(session.to_string());
    s
}

/// A text of `chars` characters that starts with `tag`. From the character before the cut on, every character has
/// 2, 3 or 4 bytes: a cut at a byte count, or in the middle of a character, gives another text.
fn text(tag: &str, chars: usize) -> String {
    let wide = ['é', '漢', '🦜'];
    let mut s: String = tag.chars().take(chars).collect();
    let mut n = s.chars().count();
    while n < chars {
        s.push(if n + 2 < N { 'x' } else { wide[n % 3] });
        n += 1;
    }
    s
}

// ---------------------------------------------------------------- the reference: the rule, from the live spans

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The copy order (D140, magpiedb trace.rs `fact_cmp`): of copies of one span id on one key (`write` twice), the
/// least by the fact part (here only what these tests change: root or not, the end, has input, has output), then
/// by the kept texts.
fn copy_cmp(a: &Span, b: &Span) -> std::cmp::Ordering {
    let fact = |s: &Span| (s.parent_span_id.is_none(), s.ended_at, !s.input.is_empty(), !s.output.is_empty());
    let kept = |s: &Span| (cut(&s.input, N), cut(&s.output, N));
    fact(a).cmp(&fact(b)).then_with(|| kept(a).cmp(&kept(b)))
}

fn earliest<'a>(spans: &[&'a Span], pred: &dyn Fn(&Span) -> bool) -> Option<&'a Span> {
    spans.iter().copied().filter(|s| pred(s)).min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)))
}

fn root_of<'a>(spans: &[&'a Span]) -> &'a Span {
    earliest(spans, &|s| s.parent_span_id.is_none()).or_else(|| earliest(spans, &|_| true)).expect("a trace has a span")
}

/// The span that gives the input preview and the span that gives the output preview.
fn sources<'a>(spans: &[&'a Span]) -> (Option<&'a Span>, Option<&'a Span>) {
    let root = root_of(spans);
    let input = if root.input.is_empty() { earliest(spans, &|s| !s.input.is_empty()) } else { Some(root) };
    let last = spans
        .iter()
        .copied()
        .filter(|s| s.ended_at.is_some() && !s.output.is_empty())
        .min_by(|a, b| b.ended_at.cmp(&a.ended_at).then(a.started_at.cmp(&b.started_at)).then(a.span_id.cmp(&b.span_id)).then_with(|| copy_cmp(a, b)));
    (input, if root.output.is_empty() { last } else { Some(root) })
}

/// The whole input and output of a trace, by the rule.
fn texts<'a>(spans: &[&'a Span]) -> (&'a str, &'a str) {
    let (i, o) = sources(spans);
    (i.map_or("", |s| &s.input), o.map_or("", |s| &s.output))
}

fn session_of(spans: &[&Span]) -> Option<String> {
    root_of(spans).session_id.clone().or_else(|| earliest(spans, &|s| s.session_id.is_some()).and_then(|s| s.session_id.clone()))
}

/// The live spans, as the documented writes leave them.
#[derive(Default)]
struct Model(Vec<Span>);

impl Model {
    fn write(&mut self, spans: &[Span]) {
        self.0.extend(spans.iter().cloned());
    }
    fn upsert(&mut self, spans: &[Span]) {
        for s in spans {
            self.0.retain(|x| (&x.trace_id, &x.span_id) != (&s.trace_id, &s.span_id));
            self.0.push(s.clone());
        }
    }
    fn delete(&mut self, trace: &str) {
        self.0.retain(|x| x.trace_id != trace);
    }
    fn drop_before(&mut self, cutoff: i64) {
        self.0.retain(|x| x.started_at >= cutoff);
    }
    /// Trace id -> its spans. Sorted by trace id.
    fn traces(&self) -> BTreeMap<&str, Vec<&Span>> {
        let mut by: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
        self.0.iter().for_each(|s| by.entry(s.trace_id.as_str()).or_default().push(s));
        by
    }
}

fn reads() -> [u64; 2] {
    testing::PREVIEW_READS.get()
}

/// What a call read: [stored spans, summaries].
fn read_by<T>(call: impl FnOnce() -> T) -> (T, [u64; 2]) {
    let before = reads();
    let out = call();
    let after = reads();
    (out, [after[0] - before[0], after[1] - before[1]])
}

/// Every list of the store against the model: the previews, and what the list read.
fn check(st: &Store, m: &Model, ctx: &str) {
    let by = m.traces();
    let start = |spans: &[&Span]| spans.iter().map(|s| s.started_at).min().unwrap();
    // (start, trace id): the order of `Sort::Oldest`.
    let mut order: Vec<(i64, &str)> = by.iter().map(|(id, spans)| (start(spans), *id)).collect();
    order.sort();
    for n in [0, 1, 7, N - 1, N, N + 1, 5 * N, usize::MAX] {
        let q = TraceQuery { sort: Sort::Oldest, limit: 10_000, preview_chars: Some(n), ..Default::default() };
        let (got, read) = read_by(|| st.find_traces(&q).unwrap());
        let got: Vec<(&str, &str, &str)> =
            got.traces.iter().map(|t| (t.trace_id.as_str(), t.input_preview.as_deref().expect("asked for"), t.output_preview.as_deref().expect("asked for"))).collect();
        let want: Vec<(&str, String, String)> = order.iter().map(|(_, id)| (*id, cut(texts(&by[id]).0, n), cut(texts(&by[id]).1, n))).collect();
        let want: Vec<(&str, &str, &str)> = want.iter().map(|w| (w.0, w.1.as_str(), w.2.as_str())).collect();
        assert_eq!(got, want, "{ctx}: the trace list with {n} characters");
        // One summary per row. Up to N characters: no stored span. With more: the stored span of each text that is
        // longer than the kept part (a kept text of N characters can be the start of a longer one), each span once.
        let long: usize = by
            .values()
            .map(|spans| {
                let (i, o) = sources(spans);
                let ids: BTreeSet<&str> =
                    [i.filter(|s| s.input.chars().count() >= N), o.filter(|s| s.output.chars().count() >= N)].into_iter().flatten().map(|s| s.span_id.as_str()).collect();
                ids.len()
            })
            .sum();
        assert_eq!(read, [if n <= N { 0 } else { long as u64 }, by.len() as u64], "{ctx}: what the trace list with {n} characters read");
    }
    // Sessions: the input of the first trace and the output of the last one, N characters.
    let mut sessions: BTreeMap<String, Vec<(i64, &str)>> = BTreeMap::new();
    for (id, spans) in &by {
        if let Some(s) = session_of(spans) {
            sessions.entry(s).or_default().push((start(spans), id));
        }
    }
    let want: Vec<(String, &str, &str, String, String, u64)> = sessions
        .iter()
        .map(|(id, traces)| {
            let first = traces.iter().min().unwrap().1;
            let last = traces.iter().min_by_key(|t| (std::cmp::Reverse(t.0), t.1)).unwrap().1;
            (id.clone(), first, last, cut(texts(&by[first]).0, N), cut(texts(&by[last]).1, N), traces.len() as u64)
        })
        .collect();
    let row = |r: &SessionRef| (r.session_id.clone(), r.first_trace_id.clone(), r.last_trace_id.clone(), r.first_input.clone(), r.last_output.clone(), r.trace_count);
    let (got, read) = read_by(|| st.find_sessions(&SessionQuery { limit: 10_000, ..Default::default() }).unwrap());
    let mut got: Vec<_> = got.sessions.iter().map(row).collect();
    got.sort();
    let want: Vec<_> = want.into_iter().map(|w| (w.0, w.1.to_string(), w.2.to_string(), w.3, w.4, w.5)).collect();
    assert_eq!(got, want, "{ctx}: the session list");
    let ends: BTreeSet<&str> = want.iter().flat_map(|w| [w.1.as_str(), w.2.as_str()]).collect();
    assert_eq!(read, [0, ends.len() as u64], "{ctx}: what the session list read");
    for w in &want {
        let (one, read) = read_by(|| st.get_session(&w.0).unwrap().expect("the session of the list"));
        assert_eq!(&row(&one.session), w, "{ctx}: get_session");
        assert_eq!(read[0], 0, "{ctx}: get_session read a stored span");
    }
    // Spans: each row reads its stored span, with any number of characters.
    for n in [3, N, N + 1] {
        let q = SearchQuery { sort: Sort::Oldest, limit: 10_000, preview_chars: Some(n), ..Default::default() };
        let (got, read) = read_by(|| st.search_query(&q).unwrap());
        let mut got: Vec<(String, String, String, String)> =
            got.spans.into_iter().map(|r| (r.trace_id, r.span_id, r.input_preview.expect("asked for"), r.output_preview.expect("asked for"))).collect();
        let mut want: Vec<(String, String, String, String)> = m.0.iter().map(|s| (s.trace_id.clone(), s.span_id.clone(), cut(&s.input, n), cut(&s.output, n))).collect();
        got.sort();
        want.sort();
        assert_eq!(got, want, "{ctx}: the span list with {n} characters");
        assert_eq!(read, [m.0.len() as u64, 0], "{ctx}: what the span list read");
    }
}

enum Step {
    Write(Vec<Span>),
    Upsert(Vec<Span>),
    /// `delete_trace`: a part of the next commit.
    DeleteTrace(&'static str),
    /// `delete_traces` by id: a commit of its own.
    DeleteMany(Vec<&'static str>),
    /// `drop_before` this time (a whole hour).
    Drop(i64),
    Commit,
}
use Step::*;

/// Runs the steps on a store and on the model, and checks every list after each commit. `big_from`: a trace with
/// this many spans is a big one for the writer. `reopen`: close and open the store after every commit.
fn run(name: &str, big_from: usize, reopen: bool, steps: &[Step]) {
    let what = format!("{name} (big traces from {big_from} spans, {})", if reopen { "opened again after every commit" } else { "kept open" });
    let d = dir(&format!("{}-{big_from}-{reopen}", name.replace(|c: char| !c.is_ascii_alphanumeric(), "-")));
    testing::BIG_TRACE_SPANS.set(big_from);
    let mut st = Store::open(&d, manual()).unwrap();
    let mut m = Model::default();
    let mut commits = 0;
    for step in steps {
        let checked = match step {
            Write(spans) => {
                st.write(spans.clone()).unwrap();
                m.write(spans);
                false
            }
            Upsert(spans) => {
                st.upsert(spans.clone()).unwrap();
                m.upsert(spans);
                false
            }
            DeleteTrace(id) => {
                st.delete_trace(id).unwrap();
                m.delete(id);
                false
            }
            DeleteMany(ids) => {
                st.delete_traces(&DeleteTraces::TraceIds(ids.iter().map(|i| i.to_string()).collect())).unwrap();
                ids.iter().for_each(|id| m.delete(id));
                true
            }
            Drop(cutoff) => {
                assert_eq!(cutoff % HOUR, 0);
                st.drop_before(*cutoff).unwrap();
                m.drop_before(*cutoff);
                true
            }
            Commit => {
                st.commit().unwrap();
                true
            }
        };
        if checked {
            commits += 1;
            let ctx = format!("{what}, after commit {commits}");
            check(&st, &m, &ctx);
            if reopen {
                st.close().unwrap();
                st = Store::open(&d, manual()).unwrap();
                check(&st, &m, &format!("{ctx}, opened again"));
            }
        }
    }
    // A store opened read-only gives the same.
    st.close().unwrap();
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() }).unwrap();
    check(&ro, &m, &format!("{what}, read-only"));
    drop(ro);
    testing::BIG_TRACE_SPANS.set(256);
    std::fs::remove_dir_all(&d).unwrap();
}

fn all(name: &str, steps: &[Step]) {
    let _one = one();
    for big_from in [256, 1] {
        for reopen in [false, true] {
            run(name, big_from, reopen, steps);
        }
    }
}

#[test]
fn text_at_the_cut_and_empty_text() {
    // Lengths around the cut. From the character before the cut on, every character has several bytes (`text`).
    let mut spans = Vec::new();
    for (i, chars) in [0, 1, N - 1, N, N + 1, 3 * N].into_iter().enumerate() {
        let t = format!("t{i}");
        spans.push(sp(&t, "r", None, i as i64, Some(100), &text(&format!("in {chars} "), chars), &text(&format!("out {chars} "), chars)));
    }
    // Wide characters from the start: N characters are 4 N bytes, and N bytes are N / 4 characters.
    spans.push(sp("wide", "r", None, 50, Some(100), &"🦜".repeat(N + 5), &"é".repeat(N + 5)));
    // One text only; no text at all.
    spans.push(sp("in-only", "r", None, 60, Some(100), &text("only in ", N + 9), ""));
    spans.push(sp("out-only", "r", None, 61, Some(100), "", &text("only out ", N + 9)));
    spans.push(sp("none", "r", None, 62, None, "", ""));
    assert!(text("x", N + 1).len() > N + 3 && text("x", N + 1).chars().count() == N + 1);
    all("text at the cut", &[Write(spans), Commit]);
}

#[test]
fn a_root_that_comes_later_and_a_root_that_is_replaced() {
    let child = |id: &str, at: i64, end: Option<i64>, tag: &str| sp("t", id, Some("r"), at, end, &text(&format!("in of {id} {tag} "), N + 3), &text(&format!("out of {id} {tag} "), N + 3));
    let root = |input: &str, output: &str| sp("t", "r", None, 5, Some(90), input, output);
    all(
        "a late root, a replaced root",
        &[
            // No root yet: the earliest span stands in (c1). c2 ended later, but the stand-in has an output.
            Write(vec![child("c2", 20, Some(80), "v1"), child("c1", 10, Some(40), "v1")]),
            Commit,
            // The root comes, in a later commit, with both texts.
            Write(vec![root(&text("root in v1 ", N + 3), &text("root out v1 ", N + 3))]),
            Commit,
            // Its texts change by an upsert.
            Upsert(vec![root(&text("root in v2 ", 2 * N), "short out v2")]),
            Commit,
            // A commit that does not touch the root: the previews stay.
            Write(vec![child("c3", 30, Some(85), "v1")]),
            Commit,
            // The root loses its input: the earliest span with one gives it (c1, a span of an old commit).
            Upsert(vec![root("", "short out v3")]),
            Commit,
            // The root loses its output too: the span that ended last gives it (c3).
            Upsert(vec![root("", "")]),
            Commit,
            // That span changes its text; then it has no output and another old span takes its place (c2).
            Upsert(vec![child("c3", 30, Some(85), "v2")]),
            Commit,
            Upsert(vec![sp("t", "c3", Some("r"), 30, Some(85), "in of c3 v3", "")]),
            Commit,
            // The span of the input goes whole: the next one in time gives it.
            Upsert(vec![sp("t", "c1", Some("r"), 10, Some(40), "", "out of c1 v2")]),
            Commit,
            // The root has texts again.
            Upsert(vec![root("root in v4", &text("root out v4 ", N))]),
            Commit,
        ],
    );
}

/// A span that starts before the root and has texts: the root's own texts win. (The earliest span with an input gives
/// the input only when the root has none.)
#[test]
fn a_span_that_starts_before_the_root() {
    let early = sp("t", "early", Some("r"), 1, Some(99), &text("in of the early span ", N + 2), &text("out of the early span ", N + 2));
    let root = |input: &str, output: &str| sp("t", "r", None, 50, Some(60), input, output);
    all(
        "a span before the root",
        &[
            Write(vec![early, root("in of the root", "out of the root")]),
            Commit,
            // The root loses its texts: now the early span gives both (it ended last, too).
            Upsert(vec![root("", "")]),
            Commit,
            Upsert(vec![root(&text("in of the root again ", N + 2), "")]),
            Commit,
        ],
    );
}

#[test]
fn the_output_of_the_span_that_ended_last() {
    let s = |id: &str, at: i64, end: Option<i64>, output: &str| sp("t", id, Some("ghost"), at, end, "", output);
    all(
        "the span that ended last",
        &[
            // No span with no parent, and the stand-in root (a, the earliest) has no texts.
            Write(vec![s("a", 1, Some(9), ""), s("b", 2, Some(50), "out b"), s("c", 3, Some(60), "out c"), s("d", 4, None, "out d, not ended")]),
            Commit,
            // Two spans end at the same time as c: the earlier start wins (e), then the smaller span id.
            Write(vec![s("f", 2, Some(60), "out f"), s("e", 2, Some(60), "out e")]),
            Commit,
            // A span ends later; then it is written again with an earlier end.
            Upsert(vec![s("d", 4, Some(70), "out d, ended")]),
            Commit,
            Upsert(vec![s("d", 4, Some(10), "out d, ended early")]),
            Commit,
            // The same span id twice (`write`, an exact copy, as a retry is), then one version by `upsert`.
            Write(vec![s("e", 2, Some(60), "out e")]),
            Commit,
            Upsert(vec![s("e", 2, Some(60), &text("out e, one version ", N + 1))]),
            Commit,
        ],
    );
}

/// A span written twice with `write` (not `upsert`): its start version, then its end version with the output. Both
/// stay in the store. The root has two versions with one start: the summary takes the start version (no end comes
/// before an end, D140), which has no output; the output preview is then of the span that ended last that has one,
/// also when more characters are asked for than a summary keeps (the stored span that is read must be the version
/// with the text).
#[test]
fn a_span_written_twice_with_write() {
    let start = sp("t", "r", None, 5, None, "the question", "");
    let end = sp("t", "r", None, 5, Some(50), "the question", &text("the answer ", N + 7));
    let child = |end: Option<i64>, output: &str| sp("t", "c", Some("r"), 6, end, &text("in of the child ", N + 7), output);
    all(
        "a span written twice",
        &[
            Write(vec![start.clone(), child(None, "")]),
            Commit,
            Write(vec![end.clone()]),
            Commit,
            // The child too, and it ends later than the end version of the root: its output is the trace's.
            Write(vec![child(Some(90), &text("out of the child ", N + 7))]),
            Commit,
            // One version of each by `upsert`: the twins go.
            Upsert(vec![end, child(Some(90), "short")]),
            Commit,
        ],
    );
}

#[test]
fn deleted_traces_and_traces_that_change_their_session() {
    let t = |trace: &str, at: i64, session: &str, tag: &str| {
        vec![
            in_session(sp(trace, "r", None, at, Some(at + 5), &text(&format!("in of {trace} {tag} "), N + 2), &text(&format!("out of {trace} {tag} "), N + 2)), session),
            sp(trace, "c", Some("r"), at + 1, Some(at + 2), "child in", "child out"),
        ]
    };
    all(
        "deletes and sessions",
        &[
            Write([t("a", 10, "s", "v1"), t("b", 20, "s", "v1"), t("c", 30, "s", "v1"), t("d", 40, "other", "v1")].concat()),
            Commit,
            // The first trace of the session goes: the row gives the input of the next one.
            DeleteTrace("a"),
            Commit,
            // The last trace moves to another session: the row gives the output of the trace before it.
            Upsert(vec![in_session(sp("c", "r", None, 30, Some(35), "in of c, moved", "out of c, moved"), "other")]),
            Commit,
            // A delete of whole traces (a commit of its own): the session `s` has no trace left.
            DeleteMany(vec!["b"]),
            // A trace is deleted and written again in one commit, with other texts.
            DeleteTrace("d"),
            Write(t("d", 41, "other", "v2")),
            Commit,
            // The last trace of `other` (d, the newest) changes its output; the first (c) is not touched.
            Upsert(vec![in_session(sp("d", "r", None, 41, Some(46), "in of d v3", &text("out of d v3 ", N + 2)), "other")]),
            Commit,
            DeleteMany(vec!["c", "d"]),
        ],
    );
}

#[test]
fn a_drop_of_old_data() {
    let at = |h: i64, ms: i64| h * HOUR + ms;
    all(
        "a drop",
        &[
            Write(vec![
                // Wholly before the cutoff: it goes.
                in_session(sp("old", "r", None, at(1, 5), Some(at(1, 9)), "in of old", "out of old"), "s"),
                // The root is before the cutoff, two spans are after it: they give the previews after the drop.
                in_session(sp("cut", "r", None, at(1, 50), Some(at(2, 90)), &text("in of the root of cut ", N + 4), "out of the root of cut"), "s"),
                sp("cut", "c1", Some("r"), at(2, 10), Some(at(2, 20)), "in of c1", "out of c1"),
                in_session(sp("cut", "c2", Some("r"), at(2, 30), Some(at(2, 40)), &text("in of c2 ", N + 4), &text("out of c2 ", N + 4)), "s"),
                // Wholly after it.
                in_session(sp("new", "r", None, at(2, 60), Some(at(2, 70)), "in of new", &text("out of new ", N + 4)), "s"),
            ]),
            Commit,
            Drop(2 * HOUR),
            // A write after the drop: the cut trace is touched again.
            Write(vec![sp("cut", "c3", Some("r"), at(2, 45), Some(at(2, 95)), "in of c3", "out of c3")]),
            Commit,
            Drop(3 * HOUR),
        ],
    );
}

/// A page of 50 rows with previews: a trace list and a session list read no stored span, a span list reads 50.
#[test]
fn a_page_of_50_rows_reads_no_stored_span() {
    let _one = one();
    let d = dir("page");
    let st = Store::open(&d, manual()).unwrap();
    let mut m = Model::default();
    // 120 traces in 60 sessions, 3 spans each. Half of the roots have no text (as OpenTelemetry roots often do):
    // a model call gives the previews. The texts are longer than a summary keeps.
    for t in 0..120i64 {
        let (trace, bare) = (format!("t{t:03}"), t % 2 == 0);
        let long = |tag: &str| text(&format!("{tag} of {trace} "), N + 40);
        let root = sp(&trace, "r", None, t * 10, Some(t * 10 + 9), &if bare { String::new() } else { long("root in") }, &if bare { String::new() } else { long("root out") });
        let spans = vec![
            in_session(root, &format!("s{:02}", t / 2)),
            sp(&trace, "llm", Some("r"), t * 10 + 1, Some(t * 10 + 5), &long("llm in"), &long("llm out")),
            sp(&trace, "tool", Some("r"), t * 10 + 2, Some(t * 10 + 3), "tool in", "tool out"),
        ];
        st.write(spans.clone()).unwrap();
        m.write(&spans);
        if t % 40 == 39 {
            st.commit().unwrap();
        }
    }
    check(&st, &m, "120 traces");
    let by = m.traces();
    let (page, read) = read_by(|| st.find_traces(&TraceQuery { limit: 50, preview_chars: Some(N), ..Default::default() }).unwrap());
    assert_eq!((page.traces.len(), read), (50, [0, 50]), "a page of 50 traces with previews read stored spans");
    for t in &page.traces {
        let (input, output) = texts(&by[t.trace_id.as_str()]);
        assert_eq!((t.input_preview.as_deref(), t.output_preview.as_deref()), (Some(cut(input, N).as_str()), Some(cut(output, N).as_str())), "{}", t.trace_id);
        assert_eq!(t.input_preview.as_ref().unwrap().chars().count(), N);
    }
    // The page that asks for one character more reads the stored span of each row (one span gives both texts).
    let (more, read) = read_by(|| st.find_traces(&TraceQuery { limit: 50, preview_chars: Some(N + 1), ..Default::default() }).unwrap());
    assert_eq!(read, [50, 50], "a page of 50 traces with N + 1 characters");
    for (a, b) in page.traces.iter().zip(&more.traces) {
        // The kept text is the start of the stored text.
        let (long, kept) = (b.input_preview.as_ref().unwrap(), a.input_preview.as_ref().unwrap());
        assert!(long.chars().count() == N + 1 && long.starts_with(kept.as_str()), "{}: {long:?} does not start with {kept:?}", a.trace_id);
        assert!(b.output_preview.as_ref().unwrap().starts_with(a.output_preview.as_ref().unwrap().as_str()));
    }
    let (page, read) = read_by(|| st.find_sessions(&SessionQuery { limit: 50, ..Default::default() }).unwrap());
    assert_eq!((page.sessions.len(), read), (50, [0, 100]), "a page of 50 sessions read stored spans");
    let (page, read) = read_by(|| st.search_query(&SearchQuery { limit: 50, preview_chars: Some(N), ..Default::default() }).unwrap());
    assert_eq!((page.spans.len(), read), (50, [50, 0]), "a page of 50 spans with previews");
    st.close().unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}

/// What a commit reads to make the previews (`commit_stored_spans_read_for_previews`): nothing for a new trace and
/// for a trace the writer remembers; one stored span when an old span starts to give a preview, or when the writer
/// does not remember the trace.
#[test]
fn the_writer_reads_a_stored_span_only_when_it_must() {
    let _one = one();
    let d = dir("writer");
    let read = |st: &Store, call: &dyn Fn(&Store)| {
        let before = testing::work_now()[7];
        call(st);
        st.commit().unwrap();
        testing::work_now()[7] - before
    };
    let st = Store::open(&d, manual()).unwrap();
    let root = |input: &str| sp("t", "r", None, 5, Some(90), input, "root out");
    let child = |id: &str, at: i64| sp("t", id, Some("r"), at, Some(at + 1), &format!("in of {id}"), &format!("out of {id}"));
    assert_eq!(read(&st, &|st| { st.write(vec![root("root in"), child("c1", 10)]).unwrap(); }), 0, "a new trace");
    assert_eq!(read(&st, &|st| { st.write(vec![child("c2", 20)]).unwrap(); }), 0, "a new span of a trace the writer remembers");
    assert_eq!(read(&st, &|st| { st.upsert(vec![root("root in, again")]).unwrap(); }), 0, "the root is written again");
    // The root has no input now: c1, a span of the first commit, gives it. Its text is in the index only.
    assert_eq!(read(&st, &|st| { st.upsert(vec![root("")]).unwrap(); }), 1, "an old span starts to give the input");
    assert_eq!(read(&st, &|st| { st.write(vec![child("c3", 30)]).unwrap(); }), 0, "the next commit remembers that text");
    st.close().unwrap();
    // A writer that has just opened remembers no trace: the root (output) and c1 (input) are read once.
    let st = Store::open(&d, manual()).unwrap();
    assert_eq!(read(&st, &|st| { st.write(vec![child("c4", 40)]).unwrap(); }), 2, "a trace the writer does not remember");
    assert_eq!(read(&st, &|st| { st.write(vec![child("c5", 50)]).unwrap(); }), 0, "and remembers again");
    let t = &st.find_traces(&TraceQuery { limit: 1, preview_chars: Some(N), ..Default::default() }).unwrap().traces[0];
    assert_eq!((t.span_count, t.input_preview.as_deref(), t.output_preview.as_deref()), (6, Some("in of c1"), Some("root out")));
    st.close().unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}

/// The traces index has its own doc store settings: blocks of 16,384 bytes and zstd level 3, whatever the options
/// say for the stored spans. So a read of one summary never unpacks a big block. Read from the two `meta.json`.
#[test]
fn the_traces_index_keeps_small_blocks() {
    let _one = one();
    let settings = |d: &std::path::Path| -> [serde_json::Value; 2] {
        [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")].map(|p| serde_json::from_slice::<serde_json::Value>(&std::fs::read(p).unwrap()).unwrap()["index_settings"].clone())
    };
    let d = dir("blocks");
    let big = Options { compression: Compression::Zstd(9), docstore_block_bytes: 1 << 20, ..manual() };
    let st = Store::open(&d, big.clone()).unwrap();
    st.write(vec![sp("t", "r", None, 1, Some(2), "in", "out")]).unwrap();
    st.close().unwrap();
    let [spans, traces] = settings(&d);
    assert_eq!((spans["docstore_blocksize"].as_u64(), spans["docstore_compression"].as_str()), (Some(1 << 20), Some("zstd(compression_level=9)")), "{spans}");
    assert_eq!((traces["docstore_blocksize"].as_u64(), traces["docstore_compression"].as_str()), (Some(16_384), Some("zstd(compression_level=3)")), "{traces}");
    // A store made with the defaults and opened with big blocks: the same.
    let d2 = dir("blocks-later");
    Store::open(&d2, manual()).unwrap().close().unwrap();
    let st = Store::open(&d2, big).unwrap();
    st.write(vec![sp("t", "r", None, 1, Some(2), "in", "out")]).unwrap();
    st.close().unwrap();
    let [spans, traces] = settings(&d2);
    assert_eq!((spans["docstore_blocksize"].as_u64(), traces["docstore_blocksize"].as_u64()), (Some(1 << 20), Some(16_384)), "{spans} {traces}");
    // LZ4 is a choice for the whole store: the traces index has it too, in its own small blocks.
    let d3 = dir("blocks-lz4");
    Store::open(&d3, Options { compression: Compression::Lz4, docstore_block_bytes: 1 << 20, ..manual() }).unwrap().close().unwrap();
    let [spans, traces] = settings(&d3);
    assert_eq!((spans["docstore_compression"].as_str(), traces["docstore_compression"].as_str(), traces["docstore_blocksize"].as_u64()), (Some("lz4"), Some("lz4"), Some(16_384)));
    for d in [d, d2, d3] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The writer remembers the facts of the spans of recent traces. The previews that came with a span must not stay
/// there after its commit: the cache would hold up to two times 200 characters more for every span. Counted by
/// `testing::CACHE_HELD` (bytes by capacity): the same spans with long texts and with no texts differ by the
/// previews of the trace itself (two texts), not by two texts per span.
#[test]
fn the_cache_does_not_keep_the_texts_of_committed_spans() {
    let _one = one();
    let held = |long: bool| -> u64 {
        let d = dir(if long { "cache-long" } else { "cache-empty" });
        let st = Store::open(&d, manual()).unwrap();
        let t = |tag: &str| if long { text(tag, 5 * N) } else { String::new() };
        let spans: Vec<Span> = (0..200).map(|i| sp("t", &format!("s{i:03}"), (i > 0).then_some("s000"), i, Some(i + 1), &t("in "), &t("out "))).collect();
        testing::MEASURE_CACHE.store(true, std::sync::atomic::Ordering::Relaxed);
        st.write(spans).unwrap();
        st.commit().unwrap();
        let [spans, bytes] = [0, 1].map(|i| testing::CACHE_HELD[i].load(std::sync::atomic::Ordering::Relaxed));
        testing::MEASURE_CACHE.store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(spans, 200);
        st.close().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        bytes
    };
    let (empty, long) = (held(false), held(true));
    // Two previews of at most N characters of at most 4 bytes, by capacity (twice that at most).
    assert!(long >= empty && long - empty <= 2 * 2 * 4 * N as u64, "the cache holds {long} bytes for 200 spans with long texts and {empty} for 200 spans with none");
}

/// 5.3 with pointers (ANU-72 change 3b-1, documents laid out by hand: `testing::BY_HAND`): a page of 50 rows whose
/// inputs start with text of their own in Han (3 bytes a character) and go on with a pointer to a piece of another
/// span. A pointer that starts inside the first 200 characters has a stored preview (`pv_in`; 200 CHARACTERS, not
/// bytes): the page of 200 characters reads the 50 stored rows and no owner. A pointer that starts at character
/// 199 (a stored preview), 200 or 201 (none: the own text holds them). With 201 characters the owner is read for
/// the rows whose pointer starts before character 201. Every preview is the one of a store with whole texts.
#[test]
fn fifty_rows_with_an_own_han_start_and_a_pointer() {
    let _one = one();
    let dirs = [dir("han-hand"), dir("han-control")];
    let off = Options { pieces: false, ..manual() };
    let stores = [Store::open(&dirs[0], off.clone()).unwrap(), Store::open(&dirs[1], off).unwrap()];
    let han = |n: usize| "人人生而自由在尊嚴和權利上一律平等".chars().cycle().take(n).collect::<String>();
    let tail = "owner tail words ";
    let mut spans = vec![sp("t", "O", None, 1_000, Some(1_001), tail, "")];
    let mut layouts = vec![[Some(testing::HandText { first: 1, pieces: vec![testing::HandPiece::Own(tail.len())] }), None]];
    let starts: Vec<usize> = std::iter::repeat_n(150, 47).chain([199, 200, 201]).collect();
    for (i, chars) in starts.iter().enumerate() {
        let own = han(*chars);
        let mut s = sp("t", &format!("row{i:02}"), Some("O"), 2_000 + i as i64, Some(2_100), &format!("{own}{tail}"), "");
        s.kind = "row".into();
        spans.push(s);
        layouts.push([Some(testing::HandText { first: 100 + i as u64, pieces: vec![testing::HandPiece::Own(own.len()), testing::HandPiece::Pointer(1, tail.len())] }), None]);
    }
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in spans.iter().zip(&layouts) {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back(l.clone());
        }
    });
    for st in &stores {
        st.write(spans.clone()).unwrap();
        st.commit().unwrap();
    }
    let pv: Vec<bool> = testing::pieces_of(&stores[0]).unwrap().iter().filter(|p| p.span_id.starts_with("row")).map(|p| p.texts[0].preview.is_some()).collect();
    assert_eq!(pv, starts.iter().map(|c| *c < N).collect::<Vec<_>>(), "a stored preview when a pointer starts inside the first 200 characters");
    let page = |st: &Store, n: usize| st.search_query(&SearchQuery { filter: Filter { kind: Some("row".into()), ..Default::default() }, limit: 50, preview_chars: Some(n), ..Default::default() }).unwrap();
    for (n, owners_read) in [(N, 0), (N + 1, 1)] {
        let before = testing::owner_counts(&stores[0]);
        testing::DOC_READS.set(Some(Vec::new()));
        let (got, read) = read_by(|| page(&stores[0], n));
        let docs = testing::DOC_READS.take().unwrap();
        let counts = testing::owner_counts(&stores[0]);
        assert_eq!(got, page(&stores[1], n), "{n} characters: the previews");
        assert_eq!((got.spans.len(), read), (50, [50, 0]), "{n} characters: 50 stored rows");
        assert_eq!((counts[3] - before[3], docs.len() as u64), (owners_read, 50 + owners_read), "{n} characters: owner documents read, stored documents read");
    }
    for st in stores {
        st.close().unwrap();
    }
    for d in dirs {
        std::fs::remove_dir_all(d).unwrap();
    }
}
