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

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;
use serde_json::{json, Value};

fn dir(tag: &str) -> PathBuf {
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
    testing::CUT_TEXTS.set(false);
    testing::READ_BACK.set(false);
    let st = Store::open(&d, opts())?;
    let mut spans = vec![Span::new("t1", "a", "tool_call", 1), Span::new("t1", "b", "tool_call", 2), Span::new("t2", "a", "model_generation", 3)];
    spans.iter_mut().for_each(|s| s.user_id = Some("u".into()));
    spans[1].error = Some("boom".into());
    st.write(spans)?;
    st.commit()?;
    Ok((st, d))
}

/// Runs `f` on a thread whose stack is 192 KB: a few hundred calls deep is the most it holds.
fn small_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(192 << 10).spawn_scoped(s, f).unwrap().join().unwrap())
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

fn refused<T>(r: Result<T>, what: &str) {
    let e = match r {
        Ok(_) => panic!("{what}: taken"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("nested deeper than 64 levels"), "{what}: {e}");
}

/// A delete by a filter of 20,000 `not` in each other: `InvalidQuery`, and nothing in the log.
#[test]
fn a_delete_by_a_very_deep_filter_is_an_error() -> Result<()> {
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
            small_stack(|| refused(if replace { st.upsert(batch) } else { st.write(batch) }, &format!("{which}, 200,000 lists")));
        }
    }
    st.commit()?;
    assert_eq!(st.get_trace("deep")?.len(), 0, "a span of a refused batch is in the store");
    // `validate` only looks: the caller keeps the span, and takes it apart.
    let mut kept = Span::new("deep", "s", "k", 9);
    kept.events = Some(lists(200_000));
    small_stack(|| refused(kept.validate(), "validate"));
    undo_lists(kept.events.take().unwrap());
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A value of an attribute condition with a list in a list 200,000 times: in a query and in a delete.
#[test]
fn a_very_deep_value_in_an_attribute_filter_is_an_error() -> Result<()> {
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

/// The edges, for a query and for a delete, with the same count: 64 levels are taken, 65 are refused. A level is
/// each `and`, `or`, `not` and each span condition of a trace filter (`anySpan`, `root`), counted on the filter
/// itself. (Before, a delete counted the levels of its JSON, where an `and` is two and the envelope three more:
/// 61 `not` or 30 `and` were taken, 62 or 31 refused; and a query had no limit.)
#[test]
fn a_filter_of_64_levels_is_taken_and_65_are_refused() -> Result<()> {
    let (st, d) = store("edges")?;
    // The filters are "user u" under an even number of `not`, or under `and` and `or` of one: both traces.
    for kind in ["not", "and", "or"] {
        assert_eq!(st.count(&span_levels(kind, 64))?, 3, "{kind}");
        refused(st.count(&span_levels(kind, 65)), &format!("count, 65 `{kind}`"));
        refused(st.search(&span_levels(kind, 65), Sort::Newest, 5), "search");
        refused(st.aggregate(&span_levels(kind, 65), GroupBy::All, &[]), "aggregate");
        refused(st.export(&ExportQuery { filter: span_levels(kind, 65) }).map(|_| ()), "export");
    }
    for kind in ["not", "and", "or", "anySpan", "root"] {
        let query = |levels: usize| TraceQuery { filter: trace_levels(kind, levels), limit: 5, ..Default::default() };
        assert!(st.find_traces(&query(64)).is_ok(), "find_traces, 64 `{kind}`: {:?}", st.find_traces(&query(64)).err());
        refused(st.find_traces(&query(65)), &format!("find_traces, 65 `{kind}`"));
        refused(st.delete_traces(&DeleteTraces::Filter(trace_levels(kind, 65))), &format!("delete, 65 `{kind}`"));
    }
    assert_eq!(st.find_traces(&TraceQuery { filter: trace_levels("not", 64), limit: 5, ..Default::default() })?.count, 2);
    // A span condition of the query itself is one level, as one in the filter.
    assert!(st.find_traces(&TraceQuery { any_span: vec![span_levels("not", 63)], ..Default::default() }).is_ok());
    refused(st.find_traces(&TraceQuery { any_span: vec![span_levels("not", 64)], ..Default::default() }), "find_traces, a span condition of 64 levels");
    refused(st.find_traces(&TraceQuery { root: Some(span_levels("or", 64)), ..Default::default() }), "find_traces, a root condition of 64 levels");
    // A value of an attribute condition counts on from the level of its filter.
    let value = |filter_levels: usize, value_levels: usize| {
        (0..filter_levels).fold(Filter { attributes: vec![("k".into(), lists(value_levels))], ..Default::default() }, |f, _| Filter { not: Some(Box::new(f)), ..Default::default() })
    };
    // (A value that is a list is no value of an attribute condition: the query is refused for THAT, after the
    // count of the levels. A number is a value.)
    assert!(st.count(&value(64, 0)).is_ok());
    for (f, v) in [(0, 64), (10, 54), (63, 1)] {
        let e = st.count(&value(f, v)).unwrap_err().to_string();
        assert!(!e.contains("nested deeper than 64 levels"), "{f} levels of filter, {v} of value: {e}");
    }
    for (f, v) in [(0, 65), (10, 55), (64, 1)] {
        refused(st.count(&value(f, v)), &format!("{f} levels of filter, {v} of value"));
    }
    // The deletes of 64 levels, each kind: taken. (The last ones find nothing: the traces are gone.)
    for kind in ["not", "and", "or", "anySpan", "root"] {
        let report = st.delete_traces(&DeleteTraces::Filter(trace_levels(kind, 64))).map_err(|e| Error::InvalidQuery(format!("delete, 64 `{kind}`: {e}")))?;
        assert_eq!(report.traces_deleted, if kind == "not" { 2 } else { 0 }, "{kind}");
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The readers of JSON text keep their own limit and their own error: a text deeper than they read never comes to
/// the rule of the store. The spans of a package call, a filter of a query, a delete.
#[test]
fn the_reader_of_json_stops_a_deeper_text_by_itself() {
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
    assert!(serde_json::from_str::<TraceFilter>(&nots(100)).is_ok());
}

/// The child half of `a_delete_of_64_levels_is_applied_again_after_a_crash`.
#[test]
fn a_delete_of_64_levels_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_DEPTH_DELETE") else { return Ok(()) };
    testing::CUT_TEXTS.set(false);
    let st = Store::open(Path::new(&d), opts())?;
    let mut s = Span::new("gone", "s", "k", 1);
    s.user_id = Some("u".into());
    st.write(vec![s, Span::new("kept", "s", "k", 2)])?;
    st.commit()?;
    // The process stops between the two commits of the delete: its record is in the log, and the next open reads it.
    testing::ABORT_IN_DELETE.store(true, Relaxed);
    let _ = st.delete_traces(&DeleteTraces::Filter(trace_levels("and", 64)));
    std::process::abort();
}

/// A delete by a filter of 64 levels of `and` is taken. Its record in the write log is then deeper than the
/// reader of JSON reads by itself (an `and` is two levels of JSON: 132 with the record around it, and the reader
/// stops at 128), and a store that stops between the two commits of the delete must still apply it again.
#[test]
fn a_delete_of_64_levels_is_applied_again_after_a_crash() -> Result<()> {
    let d = dir("crash");
    let out = std::process::Command::new(std::env::current_exe()?).args(["a_delete_of_64_levels_child", "--exact", "--test-threads=1", "--nocapture"]).env("MAGPIE_DEPTH_DELETE", &d).output()?;
    assert!(!out.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
    testing::CUT_TEXTS.set(false);
    let st = Store::open(&d, opts()).map_err(|e| Error::InvalidQuery(format!("a delete of 64 levels was taken, and the store does not open after a crash: {e}")))?;
    assert_eq!((st.get_trace("gone")?.len(), st.get_trace("kept")?.len()), (0, 1), "the delete was not finished by the open");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
