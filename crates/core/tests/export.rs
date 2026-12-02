//! The light list of the spans of a trace, one span by its ids, and export as JSON lines (ANU-57, ANU-59).
//!
//! The round trip here is on a store made by hand (updates, a deleted trace, copies, scores, sessions, big and
//! non-Latin text, every character that a line reader can take as a line end). The model test (model.rs) does the
//! same round trip on its random stores, and checks the list and `get_span` after every commit.

use std::collections::BTreeMap;
use std::path::PathBuf;

use magpiedb::*;
use serde_json::{json, Value};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("magpie-export-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(dir: &TempDir) -> Store {
    Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, ..Default::default() }).unwrap()
}

fn sp(t: &str, s: &str, parent: Option<&str>, kind: &str, at: i64) -> Span {
    let mut x = Span::new(t, s, kind, at);
    x.parent_span_id = parent.map(Into::into);
    x
}

/// The row of the light list that a span must give, from its fields alone.
fn light(s: &Span) -> TraceSpan {
    TraceSpan {
        span_id: s.span_id.clone(),
        parent_span_id: s.parent_span_id.clone(),
        name: s.name.clone(),
        kind: s.kind.clone(),
        model: s.model.clone(),
        started_at: s.started_at,
        ended_at: s.ended_at,
        has_error: s.status == Status::Error || s.error.is_some(),
        input_tokens: s.input_tokens,
        output_tokens: s.output_tokens,
        cost: s.cost,
        cache_read_tokens: s.cache_read_tokens,
        cache_write_tokens: s.cache_write_tokens,
        reasoning_tokens: s.reasoning_tokens,
        time_to_first_token_ms: s.time_to_first_token_ms,
        input_cost: s.input_cost,
        output_cost: s.output_cost,
    }
}

/// Every page of the light list of a trace, each from the cursor of the page before.
fn all_pages(st: &Store, trace: &str, limit: usize) -> (u64, Vec<TraceSpan>, usize) {
    let mut q = TraceSpansQuery { trace_id: trace.into(), limit, cursor: None };
    let (mut rows, mut pages) = (Vec::new(), 0);
    loop {
        let p = st.trace_spans(&q).unwrap();
        pages += 1;
        assert!(p.spans.len() == limit || p.next_cursor.is_none(), "a page with a cursor is full (limit {limit}, page {pages})");
        assert!(!p.spans.is_empty() || pages == 1, "no empty page after the last row (limit {limit})");
        rows.extend(p.spans);
        match p.next_cursor {
            Some(c) => q.cursor = Some(c),
            None => return (p.count, rows, pages),
        }
        assert!(pages <= 100_000, "pages do not end");
    }
}

/// A trace of `n` spans as a live agent writes it: batches by `upsert` over many commits, every 5th span first as
/// a start version and later again when it ends, with spans of other traces between the batches.
fn write_big_trace(st: &Store, n: usize) {
    let span = |i: usize, ended: bool| {
        let mut s = sp("big", &format!("s{i:05}"), None, ["model_generation", "tool_call", "retrieval"][i % 3], 1_000 + (i as i64 / 3) * 7);
        if i == 0 {
            (s.kind, s.name) = ("agent_run".into(), "agent".into());
        } else {
            s.parent_span_id = Some(if i % 11 == 0 { "ghost".into() } else { format!("s{:05}", (i - 1) / 4) });
            s.name = if i % 4 == 0 { String::new() } else { format!("step {}", i % 6) };
        }
        s.input = format!("input of span {i} with words alpha beta");
        if ended {
            s.ended_at = Some(s.started_at + (i as i64 % 50));
            s.output = format!("output of span {i}");
            if i % 3 == 1 {
                (s.model, s.input_tokens, s.output_tokens, s.cost) = (Some(format!("m{}", i % 2)), i as u64, 2 * i as u64, Some(i as f64 / 1e6));
            }
            match i % 13 {
                0 => s.error = Some("boom".into()),
                1 => s.status = Status::Error,
                2 => s.status = Status::Ok,
                _ => {}
            }
        }
        s
    };
    let mut open: Vec<usize> = Vec::new();
    for (b, batch) in (0..n).collect::<Vec<_>>().chunks(n.div_ceil(12).max(1)).enumerate() {
        let mut spans: Vec<Span> = open.drain(..).map(|i| span(i, true)).collect();
        for &i in batch {
            spans.push(span(i, i % 5 != 0));
            if i % 5 == 0 {
                open.push(i);
            }
        }
        st.upsert(spans).unwrap();
        st.write((0..3).map(|k| sp(&format!("other{b}"), &format!("o{k}"), None, "tool_call", 1_000 + b as i64 * 10 + k))).unwrap();
        st.commit().unwrap();
    }
    st.upsert(open.drain(..).map(|i| span(i, true))).unwrap();
    st.commit().unwrap();
}

#[test]
fn light_list_pages_are_the_trace() {
    let dir = TempDir::new("light");
    let st = open(&dir);
    write_big_trace(&st, 700);
    // A span written twice with `write`: two rows with one key, which a page may end between.
    let copy = sp("big", "s00300x", Some("s00001"), "tool_call", 1_000 + 100 * 7);
    st.write(vec![copy.clone(), copy.clone()]).unwrap();
    st.write(vec![copy]).unwrap();
    st.commit().unwrap();
    assert!(st.segment_count() > 1, "the trace is in more than one segment");

    let full = st.get_trace("big").unwrap();
    assert_eq!(full.len(), 703);
    let want: Vec<TraceSpan> = full.iter().map(light).collect();
    assert!(want.iter().any(|r| r.parent_span_id.is_none()) && want.iter().any(|r| r.parent_span_id.as_deref() == Some("ghost")));
    assert!(want.iter().any(|r| r.has_error) && want.iter().any(|r| r.cost.is_some()) && want.iter().any(|r| r.name.is_empty()));
    for limit in [1, 2, 7, 50, 702, 703, 704, 10_000, usize::MAX] {
        let (count, rows, pages) = all_pages(&st, "big", limit);
        assert_eq!(count, 703);
        assert_eq!(pages, 703usize.div_ceil(limit).max(1), "limit {limit}");
        assert!(rows == want, "limit {limit}: the pages are not the trace in order");
    }
    // Only the count; a trace that is not there; the count is of the trace, not of the store.
    let p = st.trace_spans(&TraceSpansQuery { trace_id: "big".into(), limit: 0, cursor: None }).unwrap();
    assert_eq!((p.count, p.spans.len(), p.next_cursor), (703, 0, None));
    let p = st.trace_spans(&TraceSpansQuery { trace_id: "nope".into(), limit: 10, cursor: None }).unwrap();
    assert_eq!((p.count, p.spans.len(), p.next_cursor), (0, 0, None));
    assert_eq!(all_pages(&st, "other3", 2).1.iter().map(|r| r.span_id.as_str()).collect::<Vec<_>>(), ["o0", "o1", "o2"]);
    assert!(st.span_count() > 703);

    // JSON: the default limit, unknown and missing fields, the row's field names.
    let q: TraceSpansQuery = serde_json::from_value(json!({"traceId": "big", "cursor": null})).unwrap();
    assert_eq!(q.limit, DEFAULT_LIMIT);
    let page = st.trace_spans(&q).unwrap();
    assert_eq!(page.spans.len(), DEFAULT_LIMIT);
    assert!(serde_json::from_value::<TraceSpansQuery>(json!({"traceId": "big", "sort": "newest"})).unwrap_err().to_string().contains("unknown field"));
    assert!(serde_json::from_value::<TraceSpansQuery>(json!({"limit": 5})).unwrap_err().to_string().contains("traceId"));
    let row = serde_json::to_value(&page.spans[1]).unwrap();
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["cost", "endedAt", "hasError", "inputTokens", "kind", "model", "name", "outputTokens", "parentSpanId", "spanId", "startedAt"]);
    assert_eq!(serde_json::to_value(&page).unwrap().as_object().unwrap().keys().collect::<Vec<_>>(), ["count", "nextCursor", "spans"]);

    // A cursor of another list is refused, both ways; so is text that is no cursor.
    let of_list = page.next_cursor.unwrap();
    let of_search = st.search_query(&SearchQuery { limit: 1, sort: Sort::Oldest, ..Default::default() }).unwrap().next_cursor.unwrap();
    let e = st.trace_spans(&TraceSpansQuery { trace_id: "big".into(), limit: 5, cursor: Some(of_search) }).unwrap_err();
    assert!(e.to_string().contains("cursor is from the list of spans, not of trace spans"), "{e}");
    let e = st.search_query(&SearchQuery { limit: 1, sort: Sort::Oldest, cursor: Some(of_list), ..Default::default() }).unwrap_err();
    assert!(e.to_string().contains("cursor is from the list of trace spans"), "{e}");
    assert!(st.trace_spans(&TraceSpansQuery { trace_id: "big".into(), limit: 5, cursor: Some("x".into()) }).is_err());
    st.close().unwrap();
}

#[test]
fn one_span_by_its_ids() {
    let dir = TempDir::new("one");
    let st = open(&dir);
    write_big_trace(&st, 200);
    for s in st.get_trace("big").unwrap() {
        assert_eq!(st.get_span("big", &s.span_id).unwrap().as_ref(), Some(&s));
    }
    assert_eq!(st.get_span("other2", "o1").unwrap().unwrap().trace_id, "other2");
    for (t, s) in [("big", "nope"), ("nope", "s00001"), ("other2", "s00001"), ("", ""), ("big", "")] {
        assert_eq!(st.get_span(t, s).unwrap(), None, "{t:?} {s:?}");
    }
    // A new version replaces the old one; a deleted trace has no span.
    let mut v2 = st.get_span("big", "s00007").unwrap().unwrap();
    v2.output = "second version".into();
    st.upsert(vec![v2.clone()]).unwrap();
    st.delete_trace("other2").unwrap();
    assert_ne!(st.get_span("big", "s00007").unwrap(), Some(v2.clone()), "not before the commit");
    st.commit().unwrap();
    assert_eq!(st.get_span("big", "s00007").unwrap(), Some(v2));
    assert_eq!(st.get_span("other2", "o1").unwrap(), None);
    // Copies made with `write`: the one that started last.
    let (mut a, mut b) = (sp("c", "x", None, "tool_call", 5), sp("c", "x", None, "tool_call", 9));
    (a.input, b.input) = ("early".into(), "late".into());
    st.write(vec![b.clone()]).unwrap();
    st.commit().unwrap();
    st.write(vec![a]).unwrap();
    st.commit().unwrap();
    assert_eq!(st.get_span("c", "x").unwrap(), Some(b));
    // JSON shape of the call's argument
    let k: SpanKey = serde_json::from_value(json!({"traceId": "c", "spanId": "x"})).unwrap();
    assert_eq!((k.trace_id.as_str(), k.span_id.as_str()), ("c", "x"));
    assert!(serde_json::from_value::<SpanKey>(json!({"traceId": "c"})).is_err());
    st.close().unwrap();
}

/// Every character that some line reader takes as the end of a line: `\n`, `\r`, and the rest of Python's
/// `str.splitlines` (Node's `readline` splits at U+2028 and U+2029).
const LINE_ENDS: [char; 10] = ['\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}'];

/// Text with every line end, quotes, a NUL, and scripts with and without spaces.
const NASTY: &str = "one\ntwo\r\nnel\u{85}ls\u{2028}ps\u{2029}vt\u{b}ff\u{c}fs\u{1c}gs\u{1d}rs\u{1e}tab\t \"q\" back\\slash \\n \\u2028 nul\u{0} é ü ß 日本語のテキスト ภาษาไทยไม่มีช่องว่าง 한국어 🙂";

/// The whole export as text. Checks the chunks: whole lines, not empty.
fn export_text(ex: Export) -> String {
    let mut text = String::new();
    for chunk in ex {
        let chunk = chunk.unwrap();
        assert!(chunk.ends_with('\n') && chunk.len() > 1, "a chunk is whole lines");
        text.push_str(&chunk);
    }
    text
}

/// The lines of an export: one value per line under every line reader.
fn lines<T: serde::de::DeserializeOwned>(text: &str) -> Vec<T> {
    let by_newline: Vec<&str> = text.split_terminator('\n').collect();
    // What a strict reader sees: split at every line end there is. A line that holds one would give two pieces.
    let strict = text.split(LINE_ENDS).filter(|l| !l.is_empty()).count();
    assert_eq!(strict, by_newline.len(), "a line break inside a line");
    by_newline.iter().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("a line is not one value: {e}: {l:.200}"))).collect()
}

fn nanos(c: Option<f64>) -> Option<u64> {
    c.map(|c| (c * 1e9).round() as u64)
}

/// A span without its cost, and the cost as the store keeps it. (An exported cost above 2 million dollars can be
/// the number next to the stored one, so that it loads back as the same nano-dollars.)
fn key(s: &Span) -> (String, Option<u64>) {
    (serde_json::to_string(&Span { cost: None, ..s.clone() }).unwrap(), nanos(s.cost))
}

/// The store that the round trip uses. Returns the ids of its traces (and of traces that must not be there).
fn rich(st: &Store) -> Vec<String> {
    let mut root = sp("t1", "r", None, "agent_run", 1_700_000_000_000);
    (root.name, root.user_id, root.session_id) = ("chat ü\u{2028}".into(), Some("u1".into()), Some("s1".into()));
    (root.service, root.environment, root.tags) = (Some("api".into()), Some("prod".into()), vec!["eu".into(), "béta\u{85}".into()]);
    (root.input, root.output, root.ended_at) = (format!("refund policy {NASTY}"), NASTY.into(), Some(1_700_000_005_000));
    root.attributes = Some(json!({"plan": "pro", "n": 1.5, "big": u64::MAX, "neg": -7, "ok": true, "key\u{2028}with\nbreaks": NASTY, "nested": {"a.b": [1, "x\u{2029}", null]}}));
    root.events = Some(json!([{"name": "exception", "attributes": {"msg": NASTY}}, {"name": "log", "t": -1}]));
    let mut gen = sp("t1", "m", Some("r"), "model_generation", 1_700_000_000_100);
    (gen.model, gen.input_tokens, gen.output_tokens, gen.cost) = (Some("gpt-x".into()), 1200, 340, Some(0.0123));
    (gen.input, gen.output, gen.ended_at, gen.status) = ("alpha beta gamma".into(), "ภาษาไทยไม่มีช่องว่าง".into(), Some(1_700_000_002_000), Status::Ok);
    let mut tool = sp("t1", "c", Some("m"), "tool_call", 1_700_000_002_100);
    (tool.name, tool.error, tool.status) = ("lookup".into(), Some(format!("Boom: {NASTY}")), Status::Error);
    st.write(vec![root, gen, tool]).unwrap();
    st.commit().unwrap();

    // t2: a span written when it starts and again when it ends; a second root; no session on its root.
    let mut run = sp("t2", "r", None, "agent_run", -86_400_001);
    (run.user_id, run.input) = (Some("ü3".into()), "start".into());
    st.upsert(vec![run.clone(), sp("t2", "late", Some("r"), "tool_call", -86_400_000)]).unwrap();
    st.commit().unwrap();
    (run.ended_at, run.output, run.cost) = (Some(0), "done 内存不足".into(), Some(3_000_000.123456789));
    let mut second = sp("t2", "r2", None, "retrieval", -86_400_001);
    second.session_id = Some("sé 3".into());
    st.upsert(vec![run, second]).unwrap();
    // t3 is deleted with its score; t4 has copies of one span.
    st.write(vec![sp("t3", "gone", None, "agent_run", 5), sp("t3", "gone2", Some("gone"), "tool_call", 6)]).unwrap();
    let mut copy = sp("t4", "twice", None, "tool_call", 999);
    (copy.session_id, copy.user_id, copy.cost) = (Some("s1".into()), Some("u2".into()), Some(12_345_678.987654321));
    st.write(vec![copy.clone(), copy.clone()]).unwrap();
    st.write_scores(vec![Score::new("t3", "quality", 0.5, 7)]).unwrap();
    st.commit().unwrap();
    st.write(vec![copy]).unwrap();
    // t5: a big span, the largest cost, the ends of the time range.
    let mut big = sp("t5", "big", None, "model_generation", i64::MAX - 1);
    (big.model, big.cost, big.input_tokens) = (Some("Claude".into()), Some(1.8e10), 1 << 62);
    big.input = format!("{}zqxneedle {NASTY}", "lorem ipsum dolor sit amet ".repeat(80_000)); // about 2 MB
    st.write(vec![big, sp("t5", "first", None, "agent_run", i64::MIN)]).unwrap();
    st.commit().unwrap();
    // Many small traces over more commits: more segments, sessions with several traces.
    let mut ids: Vec<String> = ["t1", "t2", "t3", "t4", "t5", "orphan", "nope"].map(String::from).to_vec();
    for i in 0..300i64 {
        let t = format!("f{i}");
        let mut a = sp(&t, "a", None, "agent_run", 1_700_000_000_000 + (i * 7919) % 5_000);
        (a.session_id, a.user_id, a.ended_at) = (Some(format!("s{}", i % 7)), Some(format!("u{}", i % 3)), Some(a.started_at + i));
        a.input = format!("question {i} about refund policy");
        let mut b = sp(&t, "b", Some("a"), if i % 2 == 0 { "tool_call" } else { "model_generation" }, a.started_at + 1);
        (b.model, b.input_tokens, b.cost) = ((i % 2 == 1).then(|| "gpt-x".into()), i as u64, Some(i as f64 * 0.001));
        (b.output, b.ended_at) = (format!("answer {i} 日本語のテキスト"), (i % 5 != 0).then_some(b.started_at + 3 * i));
        if i % 17 == 0 {
            b.error = Some("timeout".into());
        }
        st.write(vec![a, b]).unwrap();
        if i % 40 == 39 {
            st.commit().unwrap();
        }
        ids.push(t);
    }
    // Scores: on a trace, on a span, two sources, text with line ends, a trace with no span, the ends of time.
    let score = |t: &str, name: &str, v: f64, at: i64, span: Option<&str>, source: Option<&str>| Score {
        span_id: span.map(Into::into),
        source: source.map(Into::into),
        label: (v >= 1.0).then(|| "pass\u{2028}".into()),
        comment: Some(NASTY.into()),
        ..Score::new(t, name, v, at)
    };
    st.write_scores(vec![
        score("t1", "quality", 1.0, 1_700_000_010_000, None, Some("human")),
        score("t1", "quality", 0.25, 1_700_000_011_000, None, Some("eval:v2")),
        score("t1", "hallucination", 1e300, i64::MAX, Some("m"), None),
        score("t2", "ü-score", -2.5, i64::MIN, None, None),
        score("orphan", "quality", 0.0, 50, None, None),
        score("f7", "quality", 3.0, 60, Some("b"), Some("human")),
    ])
    .unwrap();
    st.commit().unwrap();
    // Last, in a commit of their own: the spans of the deleted trace and the old version of the span that is
    // written again are then still in their segments, marked as deleted (a later merge would drop them). An export
    // that does not look at the marks returns them.
    let mut again = st.get_span("t1", "c").unwrap().unwrap();
    again.output = "second version".into();
    st.upsert(vec![again]).unwrap();
    st.delete_trace("t3").unwrap();
    st.commit().unwrap();
    for index in ["spans", "traces"] {
        assert!(st.segments().unwrap().iter().any(|s| s.index == index && s.deleted_docs > 0), "no deleted document in {index}: the test would not see an export that returns them");
    }
    ids
}

/// The answers of a store to a fixed list of queries of every kind, as JSON.
fn answers(st: &Store, ids: &[String]) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let mut put = |name: String, v: Value| assert!(out.insert(name, v).is_none());
    let j = |v: &dyn erased::Json| v.json();
    put("counts".into(), json!([st.span_count(), st.trace_count()]));
    for t in ids {
        put(format!("get_trace {t}"), j(&st.get_trace(t).unwrap()));
        put(format!("get_scores {t}"), j(&st.get_scores(t).unwrap()));
        put(format!("trace_spans {t}"), j(&st.trace_spans(&TraceSpansQuery { trace_id: t.clone(), limit: usize::MAX, cursor: None }).unwrap()));
    }
    let words = |t: &str| Filter { text: Some(Text::words(t)), ..Default::default() };
    let filters = [
        ("all", Filter::default()),
        ("words", words("refund policy")),
        ("thai", words("ไทยไม่มี")),
        ("phrase", Filter { text: Some(Text::phrase("alpha beta gamma")), ..Default::default() }),
        ("needle", words("zqxneedle")),
        ("failed", Filter { has_error: Some(true), ..Default::default() }),
        ("model", Filter { model: Some("gpt-x".into()), ..Default::default() }),
        ("time", Filter { from: Some(1_700_000_000_000), to: Some(1_700_000_002_500), ..Default::default() }),
        ("attr", Filter { attributes: vec![("plan".into(), json!("pro"))], ..Default::default() }),
        ("tag", Filter { tag: Some("béta\u{85}".into()), ..Default::default() }),
        ("roots", Filter { root_only: true, ..Default::default() }),
        ("tree", Filter { or: Some(vec![Filter { kind: Some("retrieval".into()), ..Default::default() }, words("timeout")]), not: Some(Box::new(Filter { user_id: Some("u1".into()), ..Default::default() })), ..Default::default() }),
    ];
    for (name, fl) in &filters {
        put(format!("count {name}"), json!(st.count(fl).unwrap()));
        for sort in [Sort::Newest, Sort::Oldest] {
            // every page, by cursor
            let mut q = SearchQuery { filter: fl.clone(), sort, limit: 37, cursor: None, preview_chars: Some(30) };
            let mut rows = Vec::new();
            loop {
                let p = st.search_query(&q).unwrap();
                rows.extend(p.spans);
                match p.next_cursor {
                    Some(c) => q.cursor = Some(c),
                    None => break,
                }
            }
            put(format!("search {name} {sort:?}"), j(&rows));
        }
        for group_by in [GroupBy::All, GroupBy::Field(StrField::Kind), GroupBy::Field(StrField::Model), GroupBy::Field(StrField::UserId), GroupBy::Field(StrField::SessionId), GroupBy::Field(StrField::Name), GroupBy::Field(StrField::TraceId), GroupBy::Time { bucket_ms: 3_600_000 }] {
            let q = AggregateQuery {
                filter: fl.clone(),
                group_by: group_by.clone(),
                metrics: vec![Metric::InputTokens, Metric::OutputTokens, Metric::CostNanos, Metric::ErrorCount],
                percentiles: vec![Percentile { p: 50.0, ..Default::default() }, Percentile { p: 99.0, ..Default::default() }],
                ..Default::default()
            };
            put(format!("aggregate {name} {group_by:?}"), j(&st.aggregate_query(&q).unwrap()));
        }
    }
    let trace_queries = [
        ("all", TraceQuery::default()),
        ("failed", TraceQuery { filter: TraceFilter { has_error: Some(true), ..Default::default() }, ..Default::default() }),
        ("session", TraceQuery { filter: TraceFilter { session_id: Some("s1".into()), ..Default::default() }, ..Default::default() }),
        ("join", TraceQuery { any_span: vec![words("refund"), Filter { kind: Some("model_generation".into()), ..Default::default() }], ..Default::default() }),
        ("score", TraceQuery { any_score: vec![ScoreFilter { name: "quality".into(), min: Some(0.5), ..Default::default() }], ..Default::default() }),
        ("cost", TraceQuery { filter: TraceFilter { cost_nanos: Some(NumRange { min: Some(100_000_000), max: None }), ..Default::default() }, ..Default::default() }),
        ("root", TraceQuery { root: Some(words("question")), ..Default::default() }),
    ];
    for (name, tq) in &trace_queries {
        for sort in [Sort::Newest, Sort::Oldest] {
            let mut q = TraceQuery { sort, limit: 23, preview_chars: Some(40), ..tq.clone() };
            let mut rows = Vec::new();
            let count = loop {
                let p = st.find_traces(&q).unwrap();
                rows.extend(p.traces);
                match p.next_cursor {
                    Some(c) => q.cursor = Some(c),
                    None => break p.count,
                }
            };
            put(format!("find_traces {name} {sort:?}"), json!({"count": count, "traces": j(&rows)}));
        }
    }
    put("find_sessions".into(), j(&st.find_sessions(&SessionQuery { sort: Sort::Oldest, limit: usize::MAX, ..Default::default() }).unwrap()));
    for s in ["s1", "s3", "sé 3", "nope"] {
        put(format!("get_session {s}"), j(&st.get_session(s).unwrap()));
    }
    out
}

/// `serde_json::to_value` for a `&dyn`: the closure in `answers` takes results of many types.
mod erased {
    pub trait Json {
        fn json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap()
        }
    }
}

#[test]
fn export_loads_back_as_the_same_store() {
    let (dir, dir2) = (TempDir::new("trip-a"), TempDir::new("trip-b"));
    let st = open(&dir);
    let ids = rich(&st);
    assert!(st.segment_count() > 3);

    let text = export_text(st.export(&ExportQuery::default()).unwrap());
    let spans: Vec<Span> = lines(&text);
    assert_eq!(spans.len() as u64, st.span_count());
    assert!(text.contains("\\u2028") && text.contains("\\u2029") && text.contains("\\u0085") && text.contains("\\u0000"));
    assert!(spans.windows(2).all(|w| w[0].started_at <= w[1].started_at), "oldest first");
    // Every span of the store is a line, as often as the store has it, field by field.
    let mut got: Vec<_> = spans.iter().map(key).collect();
    let mut want: Vec<_> = ids.iter().flat_map(|t| st.get_trace(t).unwrap()).map(|s| key(&s)).collect();
    got.sort();
    want.sort();
    assert!(got == want, "the lines are not the spans of the store");
    assert!(!spans.iter().any(|s| s.trace_id == "t3"), "a span of a deleted trace");
    assert_eq!(spans.iter().filter(|s| s.trace_id == "t1" && s.span_id == "c").map(|s| s.output.as_str()).collect::<Vec<_>>(), ["second version"], "the old version of a span");
    assert_eq!(spans.iter().filter(|s| s.span_id == "twice").count(), 3, "copies stay copies");

    let scores: Vec<Score> = lines(&export_text(st.export_scores(&ScoreExportQuery::default()).unwrap()));
    let mut want: Vec<Score> = ids.iter().flat_map(|t| st.get_scores(t).unwrap()).collect();
    assert_eq!((scores.len(), want.len()), (6, 6), "the score of the deleted trace is not in it");
    let by = |a: &Score, b: &Score| (&a.trace_id, &a.name, &a.span_id, &a.source).cmp(&(&b.trace_id, &b.name, &b.span_id, &b.source));
    let mut got = scores.clone();
    got.sort_by(by);
    want.sort_by(by);
    assert_eq!(got, want);

    // Load the lines into an empty store, in batches as a loader would, and ask both stores the same questions.
    let st2 = open(&dir2);
    for batch in spans.chunks(100) {
        st2.write(batch.to_vec()).unwrap();
    }
    st2.write_scores(scores).unwrap();
    st2.commit().unwrap();
    let (a, b) = (answers(&st, &ids), answers(&st2, &ids));
    assert!(a.len() > 300);
    for (name, want) in &a {
        assert!(b[name] == *want, "{name}: the loaded store answers\n{:.3000}\nthe first store\n{:.3000}", b[name].to_string(), want.to_string());
    }
    // A second export, of the loaded store, is the same set of lines.
    let again: Vec<Span> = lines(&export_text(st2.export(&ExportQuery::default()).unwrap()));
    let (mut x, mut y): (Vec<_>, Vec<_>) = (again.iter().map(key).collect(), spans.iter().map(key).collect());
    x.sort();
    y.sort();
    assert!(x == y);
    st.close().unwrap();
    st2.close().unwrap();
}

#[test]
fn export_of_a_filter_in_time_order() {
    let dir = TempDir::new("filter");
    let st = open(&dir);
    let ids = rich(&st);
    let ids_of = |spans: &[Span]| spans.iter().map(|s| (s.started_at, s.trace_id.clone(), s.span_id.clone())).collect::<Vec<_>>();
    for (name, filter) in [
        ("time range", Filter { from: Some(1_700_000_000_000), to: Some(1_700_000_002_500), ..Default::default() }),
        ("kind and words", Filter { kind: Some("agent_run".into()), text: Some(Text::words("refund policy")), ..Default::default() }),
        ("one trace", Filter { trace_id: Some("t1".into()), ..Default::default() }),
        ("or, not", Filter { or: Some(vec![Filter { has_error: Some(true), ..Default::default() }, Filter { model: Some("Claude".into()), ..Default::default() }]), not: Some(Box::new(Filter { trace_id: Some("t1".into()), ..Default::default() })), ..Default::default() }),
        ("nothing", Filter { user_id: Some("nobody".into()), ..Default::default() }),
    ] {
        let got: Vec<Span> = lines(&export_text(st.export(&ExportQuery { filter: filter.clone() }).unwrap()));
        assert!(got.windows(2).all(|w| w[0].started_at <= w[1].started_at), "{name}: oldest first");
        // The same spans as the search list of the filter, which has its own code.
        let list = st.search(&filter, Sort::Oldest, usize::MAX).unwrap();
        assert_eq!(got.len(), list.len(), "{name}");
        assert_eq!(name == "nothing", got.is_empty(), "{name}");
        let (mut a, mut b) = (ids_of(&got), list.iter().map(|r| (r.started_at, r.trace_id.clone(), r.span_id.clone())).collect::<Vec<_>>());
        a.sort();
        b.sort();
        assert_eq!(a, b, "{name}");
    }
    // A filter that cannot run is an error of the call, not of the first chunk.
    assert!(st.export(&ExportQuery { filter: Filter { text: Some(Text::words("--")), ..Default::default() } }).is_err());
    // JSON: `{}` and null are every span; unknown fields are refused.
    let q: ExportQuery = serde_json::from_value(json!({"filter": null})).unwrap();
    assert_eq!(lines::<Span>(&export_text(st.export(&q).unwrap())).len() as u64, st.span_count());
    assert!(serde_json::from_value::<ExportQuery>(json!({"limit": 5})).is_err());
    assert!(serde_json::from_value::<ScoreExportQuery>(json!({"traceId": "t1"})).is_err());

    // Scores by their own time: from <= at < to.
    let all: Vec<Score> = ids.iter().flat_map(|t| st.get_scores(t).unwrap()).collect();
    for (from, to) in [(None, None), (Some(50), Some(61)), (Some(51), None), (None, Some(50)), (Some(i64::MIN), Some(i64::MAX)), (Some(70), Some(60))] {
        let got: Vec<Score> = lines(&export_text(st.export_scores(&ScoreExportQuery { from, to }).unwrap()));
        let want = all.iter().filter(|s| from.is_none_or(|f| s.at >= f) && to.is_none_or(|t| s.at < t)).count();
        assert_eq!(got.len(), want, "scores from {from:?} to {to:?}");
        assert!(got.iter().all(|s| from.is_none_or(|f| s.at >= f) && to.is_none_or(|t| s.at < t)));
    }
    st.close().unwrap();
}

#[test]
fn export_reads_one_commit() {
    let dir = TempDir::new("commit");
    let st = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, final_segment_bytes: 1, ..Default::default() }).unwrap();
    for c in 0..10i64 {
        st.write((0..300).map(|i| sp(&format!("t{}", (c * 300 + i) % 50), &format!("s{c}-{i}"), None, "tool_call", c * 1_000 + i))).unwrap();
        st.commit().unwrap();
    }
    let before: Vec<Span> = (0..50).flat_map(|t| st.get_trace(&format!("t{t}")).unwrap()).collect();
    assert_eq!(before.len(), 3_000);
    let mut ex = st.export(&ExportQuery::default()).unwrap();
    let mut text = ex.next().unwrap().unwrap();
    assert!(text.lines().count() < 3_000, "the first chunk is not the whole export");
    // Deletes, new versions, new spans and more commits while the export is open.
    for t in 0..25 {
        st.delete_trace(&format!("t{t}")).unwrap();
    }
    let mut changed = before[2_999].clone();
    changed.output = "changed".into();
    st.upsert(vec![changed]).unwrap();
    for c in 10..16i64 {
        st.write((0..300).map(|i| sp(&format!("new{c}"), &format!("s{i}"), None, "tool_call", i))).unwrap();
        st.commit().unwrap();
    }
    assert_eq!(st.get_trace("t3").unwrap().len(), 0);
    for chunk in ex {
        text.push_str(&chunk.unwrap());
    }
    let got: Vec<Span> = lines(&text);
    assert_eq!(got.len(), 3_000);
    assert!(got.windows(2).all(|w| w[0].started_at <= w[1].started_at));
    let (mut a, mut b): (Vec<_>, Vec<_>) = (got.iter().map(key).collect(), before.iter().map(key).collect());
    a.sort();
    b.sort();
    assert!(a == b, "the export is not the commit it started on");
    // An export that starts now sees the new state.
    let now: Vec<Span> = lines(&export_text(st.export(&ExportQuery::default()).unwrap()));
    assert_eq!(now.len() as u64, st.span_count());
    assert!(now.iter().any(|s| s.output == "changed") && !now.iter().any(|s| s.trace_id == "t3"));
    st.close().unwrap();
}

/// Spans of 1 MB written in the reverse of their time order, between small ones: the chunks stay small, and the
/// order is by time. (The first rows in time are the last in the document store.)
#[test]
fn export_of_big_spans_keeps_chunks_small() {
    let dir = TempDir::new("big");
    let st = open(&dir);
    let body = "lorem ipsum dolor sit amet ".repeat(40_000); // about 1 MB
    let n = 40i64;
    for i in (0..n).rev() {
        let mut big = sp("big", &format!("b{i:02}"), None, "model_generation", i * 10);
        big.input = format!("{body}end{i}");
        st.write(vec![big, sp("small", &format!("s{i:02}"), None, "tool_call", i * 10 + 5)]).unwrap();
        if i % 13 == 0 {
            st.commit().unwrap();
        }
    }
    st.commit().unwrap();
    let (mut text, mut chunks, mut largest) = (String::new(), 0, 0);
    for chunk in st.export(&ExportQuery::default()).unwrap() {
        let chunk = chunk.unwrap();
        (chunks, largest) = (chunks + 1, largest.max(chunk.len()));
        text.push_str(&chunk);
    }
    // 4 MB of lines and one more line (the limit of a chunk, `CHUNK_BYTES` in export.rs).
    assert!(largest <= (4 << 20) + body.len() + 4096, "a chunk of {largest} bytes");
    assert!(chunks >= 8, "{chunks} chunks for 40 MB");
    let got: Vec<Span> = lines(&text);
    let want: Vec<(i64, String)> = (0..n).flat_map(|i| [(i * 10, format!("b{i:02}")), (i * 10 + 5, format!("s{i:02}"))]).collect();
    assert_eq!(got.iter().map(|s| (s.started_at, s.span_id.clone())).collect::<Vec<_>>(), want);
    assert!(got.iter().filter(|s| s.trace_id == "big").all(|s| s.input.len() > body.len() && s.input.ends_with(&format!("end{}", s.started_at / 10))));
    st.close().unwrap();
}

/// Segments that cover the same time, segments apart in time, and a store sorted by trace: always oldest first.
#[test]
fn export_order_with_segments_in_any_time_order() {
    for cluster in [false, true] {
        let dir = TempDir::new(&format!("order-{cluster}"));
        let st = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, cluster_by_trace: cluster, final_segment_bytes: 1, ..Default::default() }).unwrap();
        // (first time, step, count) of each commit: two that interleave, one inside them, one far later, one far
        // before, one that starts at the last time of another.
        let commits = [(0i64, 2i64, 500usize), (1, 2, 500), (300, 1, 50), (1_000_000, 3, 200), (-5_000, 7, 100), (999, 0, 30), (1_000_597, 1, 10)];
        let mut want = Vec::new();
        for (c, (first, step, count)) in commits.into_iter().enumerate() {
            let spans: Vec<Span> = (0..count).map(|i| sp(&format!("t{}", (i * 31 + c) % 17), &format!("c{c}-{i}"), None, "tool_call", first + step * i as i64)).collect();
            want.extend(spans.iter().map(|s| (s.started_at, s.span_id.clone())));
            st.write(spans).unwrap();
            st.commit().unwrap();
        }
        assert!(st.segment_count() >= 2, "{} segments", st.segment_count());
        let got: Vec<Span> = lines(&export_text(st.export(&ExportQuery::default()).unwrap()));
        assert!(got.windows(2).all(|w| w[0].started_at <= w[1].started_at), "cluster {cluster}: oldest first");
        let mut got: Vec<(i64, String)> = got.iter().map(|s| (s.started_at, s.span_id.clone())).collect();
        got.sort();
        want.sort();
        assert!(got == want, "cluster {cluster}: every span once");
        st.close().unwrap();
    }
}

/// A span whose input is laid out by hand (`testing::BY_HAND`, ANU-72 change 3b-1): (pointer number or None, words).
fn laid_out(t: &str, s: &str, kind: &str, at: i64, first: u64, pieces: &[(Option<u64>, &str)]) -> (Span, testing::HandText) {
    let mut x = sp(t, s, None, kind, at);
    let mut layout = testing::HandText { first, pieces: Vec::new() };
    for (to, words) in pieces {
        x.input.push_str(words);
        layout.pieces.push(match to {
            None => testing::HandPiece::Own(words.len()),
            Some(n) => testing::HandPiece::Pointer(*n, words.len()),
        });
    }
    (x, layout)
}

/// Writes the batches (a commit after each: two segments, which do not merge alone) into a store laid out by hand
/// and into a control store with whole texts, and gives the export of `kind` of both, line for line.
fn exports_of(tag: &str, batches: Vec<Vec<(Span, Option<testing::HandText>)>>, kind: &str) -> (String, String) {
    let dirs = [TempDir::new(&format!("{tag}-hand")), TempDir::new(&format!("{tag}-control"))];
    let stores = [open(&dirs[0]), open(&dirs[1])];
    for batch in batches {
        testing::BY_HAND.with_borrow_mut(|m| {
            for (s, layout) in &batch {
                if let Some(l) = layout {
                    m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(l.clone()), None]);
                }
            }
        });
        let spans: Vec<Span> = batch.into_iter().map(|(s, _)| s).collect();
        for st in &stores {
            st.write(spans.clone()).unwrap();
            st.commit().unwrap();
        }
    }
    assert_eq!(stores[0].segments().unwrap().iter().filter(|s| s.index == "spans").count(), 2, "{tag}: two segments");
    let q = ExportQuery { filter: Filter { kind: Some(kind.into()), ..Default::default() } };
    let out: Vec<String> = stores.iter().map(|st| st.export(&q).unwrap().collect::<Result<String>>().unwrap_or_else(|e| format!("ERROR {e}"))).collect();
    (out[0].clone(), out[1].clone())
}

/// The export reads the owners of a text with a pointer in a list of ALL segments of its commit (docs/DESIGN-PIECES.md
/// 5.2), kept apart from the rows: a filter that matches the span with the pointer and not its owner. (a) The owner
/// is in a segment with no matching row. (b) The owner's segment starts later than the pointer (its spans start later
/// in the same hour): the rows have not reached it. (c) The owner's segment has been passed: its one matching row (a
/// text of 4.5 MB, so the chunk is full after it) is a line, and the row with the pointer was handed out in the same
/// chunk and is not a line yet. The lines are those of a store with whole texts.
#[test]
fn a_filtered_export_needs_an_owner_it_does_not_match() {
    let owner = "the owner words ";
    // (a)
    let (o, lo) = laid_out("t", "O", "owner", 100, 1, &[(None, owner)]);
    let (p, lp) = laid_out("t", "P", "pointer", 1_000, 10, &[(Some(1), owner), (None, "and more ")]);
    let (hand, control) = exports_of("no-row", vec![vec![(o, Some(lo))], vec![(p, Some(lp))]], "pointer");
    assert!(hand == control && hand.contains("the owner words and more"), "(a): {hand:.300}");
    // (b)
    let (p, lp) = laid_out("t", "P", "pointer", 100, 10, &[(Some(2), owner), (None, "and more ")]);
    let (o, lo) = laid_out("t", "O", "owner", 2_000, 2, &[(None, owner)]);
    let batches = vec![vec![(p, Some(lp)), (sp("t", "R", None, "pointer", 150), None)], vec![(o, Some(lo)), (sp("t", "R2", None, "pointer", 2_500), None)]];
    let (hand, control) = exports_of("later", batches, "pointer");
    assert!(hand == control && hand.contains("the owner words and more"), "(b): {hand:.300}");
    // (c)
    let mut big = sp("t", "B", None, "pointer", 100);
    big.input = "big words ".repeat(450_000);
    let (o, lo) = laid_out("t", "O", "owner", 200, 3, &[(None, owner)]);
    let (p, lp) = laid_out("t", "P", "pointer", 3_000, 10, &[(Some(3), owner), (None, "and more ")]);
    let (hand, control) = exports_of("passed", vec![vec![(big, None), (o, Some(lo))], vec![(p, Some(lp))]], "pointer");
    assert!(hand.len() > 4 << 20 && hand == control && hand.contains("the owner words and more"), "(c): {}", &hand[hand.len().saturating_sub(300)..]);
}
