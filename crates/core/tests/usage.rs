//! The usage fields of a span (ANU-43): cached and reasoning tokens, time to first token, the two parts of the
//! cost, a cost computed from a price table, and text search in error messages. Each test here fails for one
//! plain mistake; the model test (model.rs) checks the same rules on random data.

use std::path::{Path, PathBuf};

use magpiedb::*;
use serde_json::json;

const HOUR: i64 = 3_600_000;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-usage-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

/// The made-up price table of these tests: an input token is 3 dollars per million, an output token 15.
fn prices() -> Prices {
    serde_json::from_str(r#"{"perMillionTokens": {"made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75}}}"#).unwrap()
}

/// A model call: `input` tokens of which `read` came from the cache and `write` went into it, `output` tokens of
/// which `reasoning` were reasoning.
fn call(trace: &str, id: &str, at: i64, (input, read, write): (u64, u64, u64), (output, reasoning): (u64, u64)) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    s.model = Some("made-up-large".into());
    s.session_id = Some("sess".into());
    (s.input_tokens, s.cache_read_tokens, s.cache_write_tokens, s.output_tokens, s.reasoning_tokens) = (input, read, write, output, reasoning);
    s
}

fn sums(st: &Store, filter: Filter, group_by: GroupBy, metrics: &[Metric]) -> Vec<(GroupKey, u64, Vec<u64>)> {
    st.aggregate(&filter, group_by, metrics).unwrap().into_iter().map(|r| (r.key, r.count, r.sums)).collect()
}

const ALL: [Metric; 9] = [
    Metric::InputTokens,
    Metric::OutputTokens,
    Metric::TotalTokens,
    Metric::CacheReadTokens,
    Metric::CacheWriteTokens,
    Metric::ReasoningTokens,
    Metric::InputCostNanos,
    Metric::OutputCostNanos,
    Metric::CostNanos,
];

/// Cached and reasoning tokens are parts of the two counts: no total has them twice. Spans, the trace, the session
/// and the sums (from the spans and from the saved rows) say the same.
#[test]
fn the_parts_are_never_added_to_a_total() -> Result<()> {
    let dir = dir("total");
    let st = Store::open(&dir, opts())?;
    let mut a = call("t1", "a", 10, (1000, 600, 100), (200, 64));
    (a.input_cost, a.output_cost) = (Some(0.001), Some(0.002)); // no total: it is their sum
    let b = call("t1", "b", 20, (50, 0, 0), (7, 0));
    let mut old = Span::new("t1", "c", "tool_call", 30); // a span as before these fields: all of them 0 or not set
    old.session_id = Some("sess".into());
    st.write(vec![a.clone(), b, old])?;
    st.commit()?;

    let whole = vec![(GroupKey::All, 3, vec![1050, 207, 1257, 600, 100, 64, 1_000_000, 2_000_000, 3_000_000])];
    // With no filter the whole hours come from the saved rows; with a trace id every span is read.
    assert_eq!(sums(&st, Filter::default(), GroupBy::All, &ALL), whole);
    assert_eq!(sums(&st, Filter { trace_id: Some("t1".into()), ..Default::default() }, GroupBy::All, &ALL), whole);

    let t = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?.traces.remove(0);
    assert_eq!((t.input_tokens, t.output_tokens, t.cache_read_tokens, t.cache_write_tokens, t.reasoning_tokens), (1050, 207, 600, 100, 64));
    assert_eq!((t.input_cost_nanos, t.output_cost_nanos, t.cost_nanos, t.time_to_first_token_ms), (1_000_000, 2_000_000, 3_000_000, None));
    // The range of the total tokens is of input + output.
    let total = |min, max| TraceFilter { total_tokens: Some(NumRange { min: Some(min), max: Some(max) }), ..Default::default() };
    assert_eq!(st.find_traces(&TraceQuery { filter: total(1257, 1257), ..Default::default() })?.count, 1);
    assert_eq!(st.find_traces(&TraceQuery { filter: total(1258, u64::MAX), ..Default::default() })?.count, 0);

    let s = st.get_session("sess")?.unwrap().session;
    assert_eq!((s.input_tokens, s.output_tokens, s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens), (1050, 207, 600, 100, 64));
    assert_eq!((s.input_cost_nanos, s.output_cost_nanos, s.cost_nanos), (1_000_000, 2_000_000, 3_000_000));

    // The span comes back as it was written, with its total; the light row has the same numbers.
    let got = st.get_span("t1", "a")?.unwrap();
    assert_eq!(got, Span { cost: Some(0.003), ..a });
    let row = st.trace_spans(&TraceSpansQuery { trace_id: "t1".into(), limit: 10, cursor: None })?.spans.remove(0);
    assert_eq!((row.cache_read_tokens, row.cache_write_tokens, row.reasoning_tokens, row.input_cost, row.output_cost, row.cost), (600, 100, 64, Some(0.001), Some(0.002), Some(0.003)));
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// An upsert that replaces a span, and a delete, move every saved sum and the summary: nothing of the old version
/// stays. The sums per hour and model come from the saved rows (whole hours, a filter on the model only).
#[test]
fn a_replaced_span_leaves_no_sum_behind() -> Result<()> {
    let dir = dir("replace");
    let st = Store::open(&dir, opts())?;
    let first = |id: &str, at: i64| {
        let mut s = call("t1", id, at, (1000, 600, 100), (200, 64));
        (s.time_to_first_token_ms, s.input_cost, s.output_cost) = (Some(300), Some(0.5), Some(0.25));
        s
    };
    st.write(vec![first("a", 10), first("b", HOUR + 10)])?;
    st.commit()?;
    let usage = [Metric::CacheReadTokens, Metric::CacheWriteTokens, Metric::ReasoningTokens, Metric::InputCostNanos, Metric::OutputCostNanos, Metric::TimeToFirstTokenMs, Metric::CostNanos];
    let per_hour = |st: &Store| sums(st, Filter { model: Some("made-up-large".into()), ..Default::default() }, GroupBy::Time { bucket_ms: HOUR }, &usage);
    let row = vec![600, 100, 64, 500_000_000, 250_000_000, 300, 750_000_000];
    assert_eq!(per_hour(&st), vec![(GroupKey::Time(0), 1, row.clone()), (GroupKey::Time(HOUR), 1, row.clone())]);

    // The second version of span a, in another commit: fewer cached tokens, no reasoning, no time, another cost.
    let mut again = call("t1", "a", 10, (1000, 50, 0), (200, 0));
    again.cost = Some(0.125);
    st.upsert(vec![again])?;
    st.commit()?;
    assert_eq!(per_hour(&st), vec![(GroupKey::Time(0), 1, vec![50, 0, 0, 0, 0, 0, 125_000_000]), (GroupKey::Time(HOUR), 1, row.clone())]);
    let t = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?.traces.remove(0);
    assert_eq!((t.cache_read_tokens, t.cache_write_tokens, t.reasoning_tokens), (650, 100, 64));
    assert_eq!((t.input_cost_nanos, t.output_cost_nanos, t.cost_nanos), (500_000_000, 250_000_000, 875_000_000));
    // The first token of the trace is now that of span b: an hour and 10 ms after the start of the trace, plus 300.
    assert_eq!(t.time_to_first_token_ms, Some(HOUR as u64 + 300));
    let s = st.get_session("sess")?.unwrap().session;
    assert_eq!((s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.input_cost_nanos, s.output_cost_nanos), (650, 100, 64, 500_000_000, 250_000_000));

    // The same after the store was closed and opened (rows and summaries from the files, not from memory).
    st.close()?;
    let st = Store::open(&dir, opts())?;
    assert_eq!(per_hour(&st), vec![(GroupKey::Time(0), 1, vec![50, 0, 0, 0, 0, 0, 125_000_000]), (GroupKey::Time(HOUR), 1, row)]);
    // One more span for the trace: its summary is made again from the spans in the files, with all their parts.
    let mut c = call("t1", "c", 20, (10, 5, 1), (4, 2));
    (c.input_cost, c.output_cost, c.time_to_first_token_ms) = (Some(0.001), Some(0.002), Some(90));
    st.write(vec![c])?;
    st.commit()?;
    let t = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?.traces.remove(0);
    assert_eq!((t.cache_read_tokens, t.cache_write_tokens, t.reasoning_tokens), (655, 101, 66));
    assert_eq!((t.input_cost_nanos, t.output_cost_nanos, t.cost_nanos, t.time_to_first_token_ms), (501_000_000, 252_000_000, 878_000_000, Some(100)));
    let s = st.get_session("sess")?.unwrap().session;
    assert_eq!((s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.input_cost_nanos, s.output_cost_nanos), (655, 101, 66, 501_000_000, 252_000_000));
    // A second trace of the session, in a commit that does not touch the first: the row is the summary of t1 as
    // the files have it, plus the new trace. Every sum has another value, so a wrong column shows.
    let mut d = call("t2", "d", 50, (100, 7, 3), (10, 2));
    (d.input_cost, d.output_cost) = (Some(0.000_004), Some(0.000_005));
    st.write(vec![d])?;
    st.commit()?;
    let s = st.get_session("sess")?.unwrap().session;
    assert_eq!((s.trace_count, s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.input_cost_nanos, s.output_cost_nanos), (2, 662, 104, 68, 501_004_000, 252_005_000));
    st.delete_trace("t2")?;
    st.delete_trace("t1")?;
    st.commit()?;
    assert_eq!(per_hour(&st), vec![]);
    assert_eq!(st.get_session("sess")?, None);
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A span with no time to first token is not a 0 in a percentile of it; the same for a part of the cost. A span
/// with no cached tokens IS a 0 in a percentile of them. The time of a trace is from its start to its first token.
#[test]
fn percentiles_of_the_usage_fields() -> Result<()> {
    let dir = dir("pct");
    let st = Store::open(&dir, opts())?;
    let mut spans = Vec::new();
    // Four model calls with a time to first token and a part of the cost, four without.
    for (i, ttft) in [Some(400u64), Some(100), Some(250), Some(0), None, None, None, None].into_iter().enumerate() {
        let mut s = call(&format!("t{i}"), "s", 1000 + i as i64, (100, if i < 2 { 80 } else { 0 }, 0), (10, 0));
        s.time_to_first_token_ms = ttft;
        s.input_cost = ttft.map(|t| t as f64 / 1e9);
        spans.push(s);
    }
    // One trace whose first span has no time: the trace's time is 500 (start of the call) + 20 - 0.
    let mut root = Span::new("agent", "root", "agent_run", 0);
    root.ended_at = Some(900);
    let mut late = call("agent", "late", 500, (1, 0, 0), (1, 0));
    (late.parent_span_id, late.time_to_first_token_ms, late.session_id) = (Some("root".into()), Some(20), None);
    spans.extend([root, late]);
    st.write(spans)?;
    st.commit()?;

    let p = |p: f64, of: Metric| Percentile { p, approx: false, of: Some(of) };
    let q = AggregateQuery {
        filter: Filter { kind: Some("model_generation".into()), session_id: Some("sess".into()), ..Default::default() },
        percentiles: vec![p(50.0, Metric::TimeToFirstTokenMs), p(0.0, Metric::TimeToFirstTokenMs), p(50.0, Metric::InputCostNanos), p(50.0, Metric::CacheReadTokens), p(100.0, Metric::CacheReadTokens)],
        metrics: vec![Metric::TimeToFirstTokenMs],
        ..Default::default()
    };
    let rows = st.aggregate_query(&q)?;
    // Times 0, 100, 250, 400: the median (rank 2 of 4) is 100. With the four spans that have none as 0, it would be 0.
    assert_eq!((rows[0].count, &rows[0].sums, &rows[0].percentiles), (8, &vec![750], &vec![Some(100), Some(0), Some(100), Some(0), Some(80)]));
    // No span of the group has a time: no value, not 0.
    let none = AggregateQuery { filter: Filter { kind: Some("agent_run".into()), ..Default::default() }, percentiles: vec![p(50.0, Metric::TimeToFirstTokenMs)], ..Default::default() };
    assert_eq!(st.aggregate_query(&none)?[0].percentiles, vec![None]);
    // The approximate percentile takes the same spans.
    let approx = AggregateQuery { percentiles: vec![Percentile { p: 100.0, approx: true, of: Some(Metric::TimeToFirstTokenMs) }, Percentile { p: 0.0, approx: true, of: Some(Metric::TimeToFirstTokenMs) }], ..q.clone() };
    assert_eq!(st.aggregate_query(&approx)?[0].percentiles, vec![Some(400), Some(0)]);
    assert!(st.aggregate_query(&AggregateQuery { percentiles: vec![p(50.0, Metric::ErrorCount)], ..Default::default() }).is_err());

    let agent = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some("agent".into()), ..Default::default() }, limit: 1, ..Default::default() })?.traces.remove(0);
    assert_eq!(agent.time_to_first_token_ms, Some(520));
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The files of an open store as they are now (a crash), without the lock files.
fn crash_copy(from: &Path, to: &Path) {
    let to = &magpiedb::testing::copy_layout(from, to).unwrap(); // the copy has the layout of the store
    for sub in ["", "wal", "traces"] {
        std::fs::create_dir_all(to.join(sub)).unwrap();
        for e in std::fs::read_dir(magpiedb::testing::live(&from).join(sub)).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.path().is_file() && !name.contains("lock") && !name.ends_with(".tmp") {
                std::fs::copy(e.path(), to.join(sub).join(name)).unwrap();
            }
        }
    }
}

/// A price table computes the cost of a span that comes with tokens and no cost, once, when the span is written:
/// with the input price for the input and the output price for the output, stored, and marked. A span that comes
/// with a cost keeps it; a model that is not in the table has none. A later table (or none) changes no stored span:
/// not after a reopen, and not when the span comes back from the write log after a crash.
#[test]
fn cost_from_a_price_table_is_computed_once() -> Result<()> {
    let (dir, copy) = (dir("prices"), dir("prices-copy"));
    let with = |prices: Option<Prices>| Options { durability: Durability::Os, commit_interval: None, prices, ..Options::default() };
    let st = Store::open(&dir, with(Some(prices())))?;
    let computed = call("t1", "computed", 10, (1000, 600, 100), (200, 64));
    let mut given = call("t1", "given", 20, (1000, 0, 0), (200, 0));
    given.cost = Some(0.5);
    let mut part = call("t1", "part", 30, (1000, 0, 0), (200, 0));
    part.output_cost = Some(0.25); // a part of the cost came with the span: nothing is computed, the total is the part
    let mut unknown = call("t1", "unknown", 40, (1000, 0, 0), (200, 0));
    unknown.model = Some("Made-Up-Large".into()); // names are exact
    let mut no_model = call("t1", "no-model", 50, (1000, 0, 0), (200, 0));
    no_model.model = None;
    let no_tokens = call("t1", "no-tokens", 60, (0, 0, 0), (0, 0));
    st.write(vec![computed, given, part])?;
    st.upsert(vec![unknown, no_model, no_tokens])?;
    // Not committed: a crash now leaves these spans in the write log only.
    crash_copy(&dir, &copy);
    st.commit()?;

    // input: 300 x 3 + 600 x 0.3 + 100 x 3.75 dollars per million tokens; output: 200 x 15. In nano-dollars:
    let want = |st: &Store, ctx: &str| -> Result<()> {
        let costs = |id: &str| st.get_span("t1", id).map(|s| s.map(|s| (s.input_cost, s.output_cost, s.cost, s.cost_computed)).unwrap());
        assert_eq!(costs("computed")?, (Some(0.001455), Some(0.003), Some(0.004455), true), "{ctx}");
        assert_eq!(costs("given")?, (None, None, Some(0.5), false), "{ctx}");
        assert_eq!(costs("part")?, (None, Some(0.25), Some(0.25), false), "{ctx}");
        for id in ["unknown", "no-model", "no-tokens"] {
            assert_eq!(costs(id)?, (None, None, None, false), "{ctx}: {id}");
        }
        let got = sums(st, Filter::default(), GroupBy::All, &[Metric::InputCostNanos, Metric::OutputCostNanos, Metric::CostNanos]);
        assert_eq!(got, vec![(GroupKey::All, 6, vec![1_455_000, 253_000_000, 754_455_000])], "{ctx}");
        Ok(())
    };
    want(&st, "written")?;
    st.close()?;

    // Ten times the prices, and no table: the stored spans keep their cost, in the index and from the write log.
    let dear: Prices = serde_json::from_str(r#"{"perMillionTokens": {"made-up-large": {"input": 30, "output": 150}, "Made-Up-Large": {"input": 30, "output": 150}}}"#).unwrap();
    for (tag, prices) in [("ten times the prices", Some(dear)), ("no table", None)] {
        let st = Store::open(&dir, with(prices.clone()))?;
        want(&st, &format!("reopened, {tag}"))?;
        st.close()?;
        let again = dir.with_extension(format!("log-{}", prices.is_some()));
        let _ = std::fs::remove_dir_all(&again);
        crash_copy(&copy, &again);
        let st = Store::open(&again, with(prices))?;
        want(&st, &format!("from the write log, {tag}"))?;
        st.close()?;
        std::fs::remove_dir_all(again)?;
    }
    // A new span gets the cost of the table of now.
    let st = Store::open(&dir, with(Some(serde_json::from_str(r#"{"perMillionTokens": {"made-up-large": {"input": 1, "output": 0}}}"#).unwrap())))?;
    st.upsert(vec![call("t2", "new", 10, (1_000_000, 0, 0), (5, 0))])?;
    st.commit()?;
    let s = st.get_span("t2", "new")?.unwrap();
    assert_eq!((s.input_cost, s.output_cost, s.cost, s.cost_computed), (Some(1.0), Some(0.0), Some(1.0), true));
    st.close()?;
    for d in [dir, copy] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// `error_text` looks in the error message and nowhere else; `text` looks in input and output and not in the error
/// message, as before.
#[test]
fn text_search_in_error_messages() -> Result<()> {
    let dir = dir("errors");
    let st = Store::open(&dir, opts())?;
    let span = |id: &str, input: &str, output: &str, error: Option<&str>| {
        let mut s = Span::new(format!("t-{id}"), id, "tool_call", 10);
        (s.input, s.output, s.error) = (input.into(), output.into(), error.map(Into::into));
        s
    };
    st.write(vec![
        span("failed", "look up the order", "", Some("TimeoutError: orders API timed out after 30 s")),
        span("asked", "why did I get a timeout error", "a timeout means the API was slow", None),
        span("other", "refund", "", Some("rate limit reached, retry later")),
        span("thai", "", "", Some("ข้อผิดพลาด: หมดเวลาเชื่อมต่อ")),
    ])?;
    st.commit()?;
    let ids = |f: Filter| -> Vec<String> {
        let mut v: Vec<String> = st.search(&f, Sort::Newest, 10).unwrap().into_iter().map(|s| s.span_id).collect();
        v.sort();
        v
    };
    let err = |t: Text| Filter { error_text: Some(t), ..Default::default() };
    let text = |t: Text| Filter { text: Some(t), ..Default::default() };
    // "timeout" is a word of the input and the output of `asked`, and no word of an error message
    // ("TimeoutError" is one word, "timed out" two others).
    assert_eq!(ids(err(Text::words("timeout"))), Vec::<String>::new());
    assert_eq!(ids(text(Text::words("timeout"))), ["asked"]);
    assert_eq!(ids(err(Text::words("timeouterror orders"))), ["failed"]);
    assert_eq!(ids(err(Text::phrase("timed out"))), ["failed"]);
    assert_eq!(ids(err(Text::phrase("out timed"))), Vec::<String>::new());
    assert_eq!(ids(err(Text::words("retry RATE"))), ["other"]);
    // The words of an error message are not found by `text`: old requests mean what they meant.
    assert_eq!(ids(text(Text::words("timeouterror"))), Vec::<String>::new());
    assert_eq!(ids(text(Text::words("retry"))), Vec::<String>::new());
    // Inside a word and at its start, in the error message alone.
    assert_eq!(ids(err(Text::contains("imeout"))), ["failed"]);
    assert_eq!(ids(err(Text::prefix("time"))), ["failed"]);
    assert_eq!(ids(err(Text::contains("efun"))), Vec::<String>::new()); // "refund" is in an input
    assert_eq!(ids(text(Text::contains("efun"))), ["other"]);
    // A script with no spaces: a piece from inside the run.
    assert_eq!(ids(err(Text::words("หมดเวลา"))), ["thai"]);
    // Both conditions on one span; in a tree; in a trace query (a join: the summary has no error text).
    assert_eq!(ids(Filter { text: Some(Text::words("order")), ..err(Text::words("api")) }), ["failed"]);
    assert_eq!(ids(Filter { or: Some(vec![err(Text::words("retry")), text(Text::words("slow"))]), ..Default::default() }), ["asked", "other"]);
    assert_eq!(ids(Filter { not: Some(Box::new(err(Text::words("api")))), has_error: Some(true), ..Default::default() }), ["other", "thai"]);
    let found = st.find_traces(&TraceQuery { any_span: vec![err(Text::words("limit"))], limit: 10, ..Default::default() })?;
    assert_eq!(found.traces.iter().map(|t| t.trace_id.as_str()).collect::<Vec<_>>(), ["t-other"]);
    assert_eq!(st.count(&err(Text::words("api")))?, 1);
    // No searchable word: an error, as for `text`.
    assert!(matches!(st.count(&err(Text::words("!!!"))), Err(Error::InvalidQuery(_))));
    // JSON: a field of its own, next to `text`.
    let f: Filter = serde_json::from_value(json!({"errorText": {"phrase": "rate limit"}, "hasError": true})).unwrap();
    assert_eq!(ids(f), ["other"]);
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A span in the JSON of before these fields loads (a record of an old write log, a line of an old export), and a
/// span that has none of them is written as before, byte for byte.
#[test]
fn a_span_of_before_these_fields_loads_and_is_written_the_same() {
    let old = r#"{"traceId":"t","spanId":"s","parentSpanId":null,"name":"","kind":"model_generation","model":"m","userId":null,"sessionId":null,"service":null,"environment":null,"tags":[],"startedAt":5,"endedAt":9,"inputTokens":10,"outputTokens":3,"cost":0.001,"status":"unset","error":null,"input":"hi","output":"ho","attributes":null,"events":null}"#;
    let s: Span = serde_json::from_str(old).unwrap();
    assert_eq!((s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.time_to_first_token_ms, s.input_cost, s.output_cost, s.cost_computed), (0, 0, 0, None, None, None, false));
    assert_eq!(serde_json::to_string(&s).unwrap(), old);
    // `null` is "not set" for the new fields too; with values, they are in the JSON under these names.
    let nulls: Span = serde_json::from_value(json!({"traceId": "t", "spanId": "s", "kind": "k", "startedAt": 1, "cacheReadTokens": null, "cacheWriteTokens": null, "reasoningTokens": null, "timeToFirstTokenMs": null, "inputCost": null, "outputCost": null, "costComputed": null})).unwrap();
    assert_eq!(nulls, Span::new("t", "s", "k", 1));
    let mut full = Span::new("t", "s", "k", 1);
    (full.input_tokens, full.output_tokens, full.cache_read_tokens, full.cache_write_tokens, full.reasoning_tokens) = (9, 4, 5, 2, 3);
    (full.time_to_first_token_ms, full.input_cost, full.output_cost, full.cost_computed) = (Some(0), Some(0.5), Some(0.0), true);
    let v = serde_json::to_value(&full).unwrap();
    for (k, want) in [("cacheReadTokens", json!(5)), ("cacheWriteTokens", json!(2)), ("reasoningTokens", json!(3)), ("timeToFirstTokenMs", json!(0)), ("inputCost", json!(0.5)), ("outputCost", json!(0.0)), ("costComputed", json!(true))] {
        assert_eq!(v[k], want, "{k}");
    }
    assert_eq!(serde_json::from_value::<Span>(v).unwrap(), full);
}

/// A part above its whole is refused (the whole batch, as for every invalid span), with a message that says why.
#[test]
fn a_part_above_its_whole_is_refused() -> Result<()> {
    let dir = dir("invalid");
    let st = Store::open(&dir, opts())?;
    let refused = |s: Span, what: &str| match st.write(vec![Span::new("ok", "ok", "k", 1), s]) {
        Err(Error::InvalidSpan(m)) => assert!(m.contains(what), "{m}"),
        other => panic!("{what}: {other:?}"),
    };
    refused(call("t", "s", 1, (10, 11, 0), (0, 0)), "input_tokens counts every input token");
    refused(call("t", "s", 1, (10, 6, 5), (0, 0)), "input_tokens counts every input token");
    refused(call("t", "s", 1, (u64::MAX, u64::MAX, 1), (0, 0)), "input_tokens counts every input token");
    refused(call("t", "s", 1, (0, 0, 0), (5, 6)), "output_tokens counts every output token");
    let cost = |input: Option<f64>, output: Option<f64>| Span { input_cost: input, output_cost: output, ..Span::new("t", "s", "k", 1) };
    refused(cost(Some(-0.1), None), "input_cost must be a number from 0 to 1.8e10");
    refused(cost(None, Some(f64::NAN)), "output_cost must be a number from 0 to 1.8e10");
    refused(cost(Some(1.8e10), Some(1.8e10)), "cost must be a number from 0 to 1.8e10"); // their sum
    // The parts may be all of the whole, and the largest cost is a cost.
    st.write(vec![call("t", "s", 1, (10, 6, 4), (5, 5)), cost(Some(1.8e10), Some(0.0))])?;
    st.commit()?;
    assert_eq!(st.span_count(), 2);
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The export lines hold the new fields, and a store loaded from them gives the same spans and sums, whatever
/// price table it has.
#[test]
fn export_and_load_keep_the_usage_fields() -> Result<()> {
    let (dir, loaded) = (dir("export"), dir("export-loaded"));
    let st = Store::open(&dir, Options { prices: Some(prices()), ..opts() })?;
    let mut a = call("t1", "a", 10, (1000, 600, 100), (200, 64)); // its cost is computed
    a.time_to_first_token_ms = Some(321);
    let mut b = call("t1", "b", 20, (5, 0, 0), (5, 0));
    (b.input_cost, b.output_cost, b.cost) = (Some(4_000_000.000000123), Some(1.0), Some(1.8e10)); // parts that do not add up to the total
    st.write(vec![a, b, Span::new("t1", "c", "tool_call", 30)])?;
    st.commit()?;
    let lines: String = st.export(&ExportQuery::default())?.collect::<Result<Vec<String>>>()?.concat();
    assert_eq!(lines.lines().count(), 3);
    assert!(lines.contains(r#""cacheReadTokens":600"#) && lines.contains(r#""timeToFirstTokenMs":321"#) && lines.contains(r#""costComputed":true"#), "{lines}");
    // The span with none of the fields is a line with none of their names.
    let plain = lines.lines().find(|l| l.contains(r#""spanId":"c""#)).unwrap();
    assert!(["cacheReadTokens", "reasoningTokens", "timeToFirstTokenMs", "inputCost", "outputCost", "costComputed"].iter().all(|k| !plain.contains(k)), "{plain}");

    let dear: Prices = serde_json::from_str(r#"{"perMillionTokens": {"made-up-large": {"input": 30, "output": 150}}}"#).unwrap();
    let st2 = Store::open(&loaded, Options { prices: Some(dear), ..opts() })?;
    st2.write(lines.lines().map(|l| serde_json::from_str::<Span>(l).unwrap()))?;
    st2.commit()?;
    assert_eq!(st2.get_trace("t1")?, st.get_trace("t1")?);
    let all = [&ALL[..], &[Metric::TimeToFirstTokenMs]].concat();
    assert_eq!(sums(&st2, Filter::default(), GroupBy::All, &all), sums(&st, Filter::default(), GroupBy::All, &all));
    assert_eq!(sums(&st, Filter::default(), GroupBy::All, &all)[0].2[3..], [600, 100, 64, 4_000_000_001_455_123, 1_003_000_000, 18_000_000_000_004_455_000, 321]);
    for s in [st, st2] {
        s.close()?;
    }
    for d in [dir, loaded] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
