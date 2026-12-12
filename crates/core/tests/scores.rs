//! Scores for evals (ANU-45): sums of scores with answers worked out by hand, scores on a session, the types, and
//! crashes between the two commits with these scores in flight. The model test (model.rs) checks the same calls
//! against a reference on random data.

use std::collections::BTreeMap;
use std::path::PathBuf;

use magpiedb::*;
use serde_json::json;

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-scores-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, ..Default::default() }
}

fn span(trace: &str, id: &str, parent: Option<&str>, kind: &str, at: i64) -> Span {
    let mut s = Span::new(trace, id, kind, at);
    s.parent_span_id = parent.map(Into::into);
    s.ended_at = Some(at + 10);
    s
}

/// A root span with an environment, a user, a session and attributes.
fn root(trace: &str, at: i64, env: &str, user: &str, session: Option<&str>, attributes: serde_json::Value) -> Span {
    let mut s = span(trace, "r", None, "agent_run", at);
    (s.environment, s.user_id, s.session_id, s.attributes) = (Some(env.into()), Some(user.into()), session.map(Into::into), Some(attributes));
    s
}

fn generation(trace: &str, id: &str, at: i64, model: &str) -> Span {
    let mut s = span(trace, id, Some("r"), "model_generation", at);
    s.model = Some(model.into());
    s
}

fn score(json: serde_json::Value) -> Score {
    serde_json::from_value(json).unwrap()
}

fn agg(st: &Store, q: serde_json::Value) -> Result<Vec<ScoreRow>> {
    st.aggregate_scores(&serde_json::from_value(q).unwrap())
}

/// A row as (key, key2, count, average, labels).
type Row = (serde_json::Value, serde_json::Value, u64, Option<f64>, BTreeMap<String, u64>);

fn rows(st: &Store, q: serde_json::Value) -> Vec<Row> {
    agg(st, q.clone()).unwrap_or_else(|e| panic!("{q}: {e}")).into_iter().map(|r| (json!(r.key), json!(r.key2), r.count, r.avg, r.labels)).collect()
}

fn row(key: serde_json::Value, key2: serde_json::Value, count: u64, avg: Option<f64>, labels: &[(&str, u64)]) -> Row {
    (key, key2, count, avg, labels.iter().map(|(l, n)| (l.to_string(), *n)).collect())
}

/// Three traces, all on day 0. t1: prod, user u1, session s1, prompt v1, experiment A, model gpt-4o. t2: prod, u2,
/// prompt v2, experiment B, models claude and gpt-4o. t3: staging, u1, experiment A, model claude.
///
/// `quality` (numbers): t1 0.5 and, on its span g, 0.75 (day 1); t2 0.9 on day 1, replaced by 0.25 on day 2; t3
/// 0.75 with the label good (day 2); t9, a trace with no span, 1.0 (day 0); session s1 0.25 (day 1).
/// `verdict` (categories): t1 pass, t2 fail, t3 pass. `resolved` (booleans): t1 1, t2 0, t3 1, session s1 1.
fn evals(st: &Store) -> Result<()> {
    st.write(vec![
        root("t1", 1000, "prod", "u1", Some("s1"), json!({"prompt": {"version": "v1"}, "experiment": "A"})),
        generation("t1", "g", 1001, "gpt-4o"),
        root("t2", 2000, "prod", "u2", None, json!({"prompt": {"version": "v2"}, "experiment": "B"})),
        generation("t2", "g", 2001, "claude"),
        generation("t2", "g2", 2002, "gpt-4o"),
        root("t3", 3000, "staging", "u1", None, json!({"experiment": "A"})),
        generation("t3", "g", 3001, "claude"),
    ])?;
    st.write_scores(vec![
        score(json!({"traceId": "t1", "name": "quality", "value": 0.5, "at": DAY + 10})),
        score(json!({"traceId": "t1", "spanId": "g", "name": "quality", "value": 0.75, "at": DAY + 20})),
        score(json!({"traceId": "t2", "name": "quality", "value": 0.9, "at": DAY + 1})),
        score(json!({"traceId": "t3", "name": "quality", "value": 0.75, "label": "good", "at": 2 * DAY + 6})),
        score(json!({"traceId": "t9", "name": "quality", "value": 1.0, "at": 5})),
        score(json!({"sessionId": "s1", "name": "quality", "value": 0.25, "at": DAY + 30})),
        score(json!({"traceId": "t1", "name": "verdict", "label": "pass", "at": DAY})),
        score(json!({"traceId": "t2", "name": "verdict", "label": "fail", "type": "category", "at": DAY})),
        score(json!({"traceId": "t3", "name": "verdict", "label": "pass", "at": DAY})),
        score(json!({"traceId": "t1", "name": "resolved", "value": 1, "type": "boolean", "at": DAY})),
        score(json!({"traceId": "t2", "name": "resolved", "value": 0, "type": "boolean", "at": DAY})),
        score(json!({"traceId": "t3", "name": "resolved", "value": 1, "type": "boolean", "at": DAY})),
        score(json!({"sessionId": "s1", "name": "resolved", "value": 1, "type": "boolean", "at": DAY})),
    ])?;
    st.commit()?;
    // a late change of a score: the new value and the new time count, once
    st.write_scores(vec![score(json!({"traceId": "t2", "name": "quality", "value": 0.25, "at": 2 * DAY + 5}))])?;
    st.commit()?;
    Ok(())
}

#[test]
fn sums_by_hand() -> Result<()> {
    let _together = together();
    let d = dir("sums");
    let st = Store::open(&d, manual())?;
    evals(&st)?;
    let null = serde_json::Value::Null;
    let no: &[(&str, u64)] = &[];

    // 1. The average per day, by the time of the score (every trace is on day 0). The score on a span counts once,
    //    the replaced score once and on its new day.
    let per_day = json!({"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": DAY}}, "percentiles": [50, 100]});
    let got = agg(&st, per_day)?;
    let want = [(0, 1, 1.0, [1.0, 1.0]), (DAY, 3, 0.5, [0.5, 0.75]), (2 * DAY, 2, 0.5, [0.25, 0.75])];
    assert_eq!(got.len(), 3);
    for (r, (day, count, avg, ps)) in got.iter().zip(want) {
        assert_eq!((&r.key, &r.key2, r.count, r.avg, &r.percentiles), (&GroupKey::Time(day), &None, count, Some(avg), &ps.map(Some).to_vec()), "day {day}");
    }
    assert_eq!(got[2].labels, BTreeMap::from([("good".to_string(), 1)]));
    // The JSON of a row: no key2 with one key, no percentiles when none are asked for.
    let all = agg(&st, json!({"score": {"name": "quality"}}))?;
    assert_eq!(json!(all), json!([{"key": null, "count": 6, "avg": 3.5 / 6.0, "labels": {"good": 1}}]));

    // 2. Per model of the trace. t2 has two models: its score is in both groups. The scores with no trace in the
    //    store (t9, the one on the session) have no model.
    let per_model = json!({"score": {"name": "quality"}, "groupBy": {"traceField": "model"}});
    assert_eq!(rows(&st, per_model.clone()), [
        row(null.clone(), null.clone(), 2, Some(0.625), no),
        row(json!("claude"), null.clone(), 2, Some(0.5), &[("good", 1)]),
        row(json!("gpt-4o"), null.clone(), 3, Some(0.5), no),
    ]);
    // Per user, environment and session of the trace, and per prompt version (an attribute of the root span).
    let by = |key: serde_json::Value| rows(&st, json!({"score": {"name": "quality"}, "groupBy": key}));
    assert_eq!(by(json!({"traceField": "userId"})), [row(null.clone(), null.clone(), 2, Some(0.625), no), row(json!("u1"), null.clone(), 3, Some(2.0 / 3.0), &[("good", 1)]), row(json!("u2"), null.clone(), 1, Some(0.25), no)]);
    assert_eq!(by(json!({"traceField": "environment"})), [row(null.clone(), null.clone(), 2, Some(0.625), no), row(json!("prod"), null.clone(), 3, Some(0.5), no), row(json!("staging"), null.clone(), 1, Some(0.75), &[("good", 1)])]);
    assert_eq!(by(json!({"traceField": "sessionId"})), [row(null.clone(), null.clone(), 4, Some(0.5625), &[("good", 1)]), row(json!("s1"), null.clone(), 2, Some(0.625), no)]);
    assert_eq!(by(json!({"rootAttribute": "prompt.version"})), [row(null.clone(), null.clone(), 3, Some(2.0 / 3.0), &[("good", 1)]), row(json!("v1"), null.clone(), 2, Some(0.625), no), row(json!("v2"), null.clone(), 1, Some(0.25), no)]);

    // 3. Counts per label. A category has no value: no average.
    assert_eq!(rows(&st, json!({"score": {"name": "verdict"}})), [row(null.clone(), null.clone(), 3, None, &[("fail", 1), ("pass", 2)])]);
    assert_eq!(rows(&st, json!({"score": {"name": "verdict", "label": "pass"}, "groupBy": {"traceField": "environment"}})), [
        row(json!("prod"), null.clone(), 1, None, &[("pass", 1)]),
        row(json!("staging"), null.clone(), 1, None, &[("pass", 1)]),
    ]);

    // 4. The scores on a session: listed with the session, not with its traces.
    let on_s1: Vec<(String, f64)> = st.get_session_scores("s1")?.into_iter().map(|s| (s.name, s.value)).collect();
    assert_eq!(on_s1, [("resolved".to_string(), 1.0), ("quality".to_string(), 0.25)]);
    assert_eq!(st.get_scores("t1")?.len(), 4);
    assert!(st.get_scores("s1")?.is_empty() && st.get_session_scores("t1")?.is_empty());

    // 5. The average of a boolean is the share of true: 3 of 4, and per environment.
    assert_eq!(rows(&st, json!({"score": {"name": "resolved"}})), [row(null.clone(), null.clone(), 4, Some(0.75), no)]);
    assert_eq!(rows(&st, json!({"score": {"name": "resolved"}, "groupBy": {"traceField": "environment"}})), [
        row(null.clone(), null.clone(), 1, Some(1.0), no),
        row(json!("prod"), null.clone(), 2, Some(0.5), no),
        row(json!("staging"), null.clone(), 1, Some(1.0), no),
    ]);

    // 6. Two groups compared: the same sum with a filter on the trace side, once per group. Here two experiments
    //    (an attribute of the root span), then two environments. A score with no trace is in neither.
    let of = |traces: serde_json::Value| rows(&st, json!({"score": {"name": "quality"}, "traces": traces}));
    assert_eq!(of(json!({"root": {"attributes": {"experiment": "A"}}})), [row(null.clone(), null.clone(), 3, Some(2.0 / 3.0), &[("good", 1)])]);
    assert_eq!(of(json!({"root": {"attributes": {"experiment": "B"}}})), [row(null.clone(), null.clone(), 1, Some(0.25), no)]);
    assert_eq!(of(json!({"environment": "prod"})), [row(null.clone(), null.clone(), 3, Some(0.5), no)]);
    assert_eq!(of(json!({"environment": "staging"})), [row(null.clone(), null.clone(), 1, Some(0.75), &[("good", 1)])]);
    assert_eq!(of(json!({"environment": "nowhere"})), []);
    // with a filter, the group by a trace field has no group of scores with no trace
    assert_eq!(rows(&st, json!({"score": {"name": "quality"}, "traces": {"userId": "u1"}, "groupBy": {"traceField": "model"}})), [
        row(json!("claude"), null.clone(), 1, Some(0.75), &[("good", 1)]),
        row(json!("gpt-4o"), null.clone(), 2, Some(0.625), no),
    ]);

    // A time series per model. `sort` and `limit` are about the series: gpt-4o has the most scores (3).
    let series = |sort: serde_json::Value, limit: u64| rows(&st, json!({"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": DAY}}, "thenBy": {"traceField": "model"}, "sort": sort, "limit": limit}));
    assert_eq!(series(json!({"by": "count"}), 1), [row(json!(DAY), json!("gpt-4o"), 2, Some(0.625), no), row(json!(2 * DAY), json!("gpt-4o"), 1, Some(0.25), no)]);
    // by the average, lowest first: claude 0.5 and gpt-4o 0.5 (a tie: by key), then the scores with no trace (0.625)
    assert_eq!(series(json!({"by": "avg", "order": "asc"}), 2), [
        row(json!(DAY), json!("gpt-4o"), 2, Some(0.625), no),
        row(json!(2 * DAY), json!("claude"), 2, Some(0.5), &[("good", 1)]),
        row(json!(2 * DAY), json!("gpt-4o"), 1, Some(0.25), no),
    ]);
    // One key, sorted: the lowest average first.
    assert_eq!(rows(&st, json!({"score": {"name": "quality"}, "groupBy": {"traceField": "userId"}, "sort": {"by": "avg", "order": "asc"}, "limit": 1})), [row(json!("u2"), null.clone(), 1, Some(0.25), no)]);

    // ... and the highest first (the default order).
    assert_eq!(rows(&st, json!({"score": {"name": "quality"}, "groupBy": {"traceField": "userId"}, "sort": {"by": "avg"}, "limit": 1})), [row(json!("u1"), null.clone(), 3, Some(2.0 / 3.0), &[("good", 1)])]);

    // Conditions on the score: its own time, its value.
    assert_eq!(rows(&st, json!({"score": {"name": "quality", "from": DAY, "to": 2 * DAY}})), [row(null.clone(), null.clone(), 3, Some(0.5), no)]);
    assert_eq!(rows(&st, json!({"score": {"name": "quality", "min": 0.75}})), [row(null.clone(), null.clone(), 3, Some(2.5 / 3.0), &[("good", 1)])]);
    assert_eq!(rows(&st, json!({"score": {"name": "no such score"}, "groupBy": {"traceField": "model"}})), []);

    // The trace changes after the score was written: the groups follow the trace as it is now.
    st.upsert(vec![generation("t1", "g", 1001, "claude")])?;
    st.commit()?;
    assert_eq!(rows(&st, per_model.clone()), [
        row(null.clone(), null.clone(), 2, Some(0.625), no),
        row(json!("claude"), null.clone(), 4, Some(0.5625), &[("good", 1)]),
        row(json!("gpt-4o"), null.clone(), 1, Some(0.25), no),
    ]);
    // A score that came before its trace: t9 gets its spans now.
    st.write(vec![root("t9", 9000, "prod", "u9", None, json!({})), generation("t9", "g", 9001, "gpt-4o")])?;
    st.commit()?;
    assert_eq!(rows(&st, per_model.clone())[2], row(json!("gpt-4o"), null.clone(), 2, Some(0.625), no));
    // A deleted trace takes its scores out of every sum.
    st.delete_trace("t3")?;
    st.commit()?;
    assert_eq!(rows(&st, json!({"score": {"name": "quality"}})), [row(null.clone(), null.clone(), 5, Some(0.55), no)]);

    // A score before 1970: its day starts at -DAY (the floor, not a cut toward zero).
    st.write_scores(vec![Score::new("t1", "early", 1.0, -1)])?;
    st.commit()?;
    assert_eq!(rows(&st, json!({"score": {"name": "early"}, "groupBy": {"time": {"bucketMs": DAY}}})), [row(json!(-DAY), null.clone(), 1, Some(1.0), no)]);

    // Queries that are refused.
    for bad in [
        json!({}),
        json!({"score": {"name": ""}}),
        json!({"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": 0}}}),
        json!({"score": {"name": "quality"}, "thenBy": {"traceField": "model"}}),
        json!({"score": {"name": "quality"}, "groupBy": {"traceField": "model"}, "thenBy": {"traceField": "userId"}}),
        json!({"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": 5}}, "thenBy": "all"}),
        json!({"score": {"name": "quality"}, "percentiles": [101]}),
        json!({"score": {"name": "quality"}, "traces": {"anySpan": [{"text": {"words": "!!"}}]}}),
    ] {
        assert!(matches!(agg(&st, bad.clone()), Err(Error::InvalidQuery(_))), "{bad}");
    }
    st.close()?;
    // A read-only store gives the same sums.
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    assert_eq!(rows(&ro, json!({"score": {"name": "resolved"}}))[0].3, Some(2.0 / 3.0));
    drop(ro);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A root span that is stored twice (`write` twice: a retry) gives each of its values once: the score counts once
/// in each group.
#[test]
fn a_root_span_stored_twice_counts_once() -> Result<()> {
    let _together = together();
    let d = dir("twice");
    let st = Store::open(&d, manual())?;
    let r = root("t", 1, "prod", "u", None, json!({"version": "v1", "kinds": ["a", "a", "b"]}));
    st.write(vec![r.clone(), r])?;
    st.write_scores(vec![Score::new("t", "q", 0.5, 2)])?;
    st.commit()?;
    assert_eq!(st.get_trace("t")?.len(), 2);
    let by = |key: serde_json::Value| rows(&st, json!({"score": {"name": "q"}, "groupBy": key}));
    let one = |key: &str| row(json!(key), json!(null), 1, Some(0.5), &[]);
    assert_eq!(by(json!({"rootAttribute": "version"})), [one("v1")]);
    assert_eq!(by(json!({"rootAttribute": "kinds"})), [one("a"), one("b")]); // a list: one group per value
    assert_eq!(by(json!({"traceField": "environment"})), [one("prod")]);
    assert_eq!(by(json!({"traceField": "userId"})), [one("u")]);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The names and values of the scores on a session, in the order of the list.
fn on_session(st: &Store, id: &str) -> Vec<(String, f64)> {
    st.get_session_scores(id).unwrap().into_iter().map(|s| (s.name, s.value)).collect()
}

fn in_session(trace: &str, at: i64, session: &str, user: &str) -> Span {
    root(trace, at, "prod", user, Some(session), json!({}))
}

#[test]
fn scores_on_a_session() -> Result<()> {
    let _together = together();
    let d = dir("session");
    let st = Store::open(&d, manual())?;
    // A score can come before the session has a trace.
    st.write_scores(vec![Score::on_session("s1", "resolved", 1.0, 5), Score::on_session("ghost", "resolved", 0.0, 6)])?;
    st.commit()?;
    assert_eq!(on_session(&st, "s1"), [("resolved".to_string(), 1.0)]);
    assert!(st.get_session("s1")?.is_none());
    // Who gave it and which eval made it tell scores apart; the same target, name, source, author and eval id replace.
    let by = |author: Option<&str>, eval: Option<&str>, value: f64, at: i64| Score { author_id: author.map(Into::into), eval_id: eval.map(Into::into), ..Score::on_session("s1", "tone", value, at) };
    st.write_scores(vec![by(Some("ann"), None, 1.0, 10), by(Some("bob"), None, 2.0, 11), by(None, Some("run-1"), 3.0, 12), by(None, Some("run-2"), 4.0, 13), by(None, None, 5.0, 14)])?;
    st.write_scores(vec![by(Some("ann"), None, 1.5, 20), by(None, Some("run-2"), 4.5, 21), by(None, None, 5.5, 22)])?;
    st.commit()?;
    let tone: Vec<f64> = st.get_session_scores("s1")?.into_iter().filter(|s| s.name == "tone").map(|s| s.value).collect();
    assert_eq!(tone, [2.0, 3.0, 1.5, 4.5, 5.5]); // by time: bob 11, run-1 12, ann 20, run-2 21, no one 22
    let of = |score: serde_json::Value| rows(&st, json!({"score": score}))[0].clone();
    assert_eq!((of(json!({"name": "tone", "authorId": "ann"})).3, of(json!({"name": "tone", "evalId": "run-1"})).3, of(json!({"name": "tone"})).2), (Some(1.5), Some(3.0), 5));
    // a trace score with an author: the same rule, and `any_score` can ask for the author
    st.write(vec![in_session("a", 100, "s1", "u1"), in_session("b", 200, "s2", "u1"), in_session("c", 300, "s2", "u2"), in_session("d", 400, "s3", "u2")])?;
    let human = |author: &str, value: f64| Score { source: Some("human".into()), author_id: Some(author.into()), ..Score::new("a", "tone", value, 30) };
    st.write_scores(vec![human("ann", 1.0), human("bob", 0.0), human("ann", 0.5)])?;
    st.write_scores(vec![Score::on_session("s2", "resolved", 1.0, 7), Score::on_session("s3", "resolved", 1.0, 8)])?;
    st.commit()?;
    assert_eq!(st.get_scores("a")?.iter().map(|s| (s.author_id.as_deref(), s.value)).collect::<Vec<_>>(), [(Some("ann"), 0.5), (Some("bob"), 0.0)]);
    let found = |f: ScoreFilter| st.find_traces(&TraceQuery { any_score: vec![f], limit: 10, ..Default::default() }).unwrap().count;
    let tone = || ScoreFilter { name: "tone".into(), ..Default::default() };
    assert_eq!((found(ScoreFilter { author_id: Some("bob".into()), ..tone() }), found(ScoreFilter { author_id: Some("eve".into()), ..tone() })), (1, 0));
    assert_eq!((found(ScoreFilter { from: Some(30), to: Some(31), ..tone() }), found(ScoreFilter { from: Some(31), ..tone() })), (1, 0));
    // a score on a session is no score of a trace
    assert_eq!(found(ScoreFilter { name: "resolved".into(), ..Default::default() }), 0);
    assert_eq!(st.get_session("s1")?.unwrap().session.trace_count, 1);

    // `delete_trace` (one trace, no commit of its own) leaves the scores on the session, also when it takes the last trace.
    st.delete_trace("d")?;
    st.commit()?;
    assert!(st.get_session("s3")?.is_none());
    assert_eq!(on_session(&st, "s3"), [("resolved".to_string(), 1.0)]);
    // A trace that moves to another session leaves the scores of the old one.
    st.upsert(vec![in_session("a", 100, "s9", "u1")])?;
    st.commit()?;
    assert!(st.get_session("s1")?.is_none());
    assert_eq!(st.get_session_scores("s1")?.len(), 6);
    st.upsert(vec![in_session("a", 100, "s1", "u1")])?;
    st.commit()?;

    // A delete that takes one of two traces of a session leaves its scores; the delete of the last one takes them.
    let r = st.delete_user("u2")?; // c of s2 (b stays)
    assert_eq!((r.traces_deleted, r.scores_deleted), (1, 0));
    assert_eq!(on_session(&st, "s2").len(), 1);
    let r = st.delete_traces(&DeleteTraces::TraceIds(vec!["b".into()]))?;
    assert_eq!((r.traces_deleted, r.scores_deleted), (1, 1));
    assert!(on_session(&st, "s2").is_empty() && st.get_session("s2")?.is_none());
    // `delete_session` takes the traces, their scores and the scores on the session: 1 trace, 2 + 6 scores.
    let r = st.delete_session("s1")?;
    assert_eq!((r.traces_deleted, r.scores_deleted), (1, 8));
    assert!(on_session(&st, "s1").is_empty() && st.get_scores("a")?.is_empty());
    // ... also of a session that has no trace: only scores go.
    let r = st.delete_session("s3")?;
    assert_eq!((r.traces_deleted, r.spans_deleted, r.scores_deleted), (0, 0, 1));
    assert!(on_session(&st, "s3").is_empty());
    assert_eq!(on_session(&st, "ghost").len(), 1);
    assert_eq!(st.delete_session("ghost")?.scores_deleted, 1);
    assert_eq!(st.delete_session("ghost")?.scores_deleted, 0);
    st.close()?;
    // After a reopen: nothing came back.
    let st = Store::open(&d, manual())?;
    for s in ["s1", "s2", "s3", "ghost"] {
        assert!(on_session(&st, s).is_empty(), "{s}");
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Retention: a session whose traces are all dropped loses the scores on it. A session that keeps a trace, a
/// session that is cut, and a session that never had a trace keep theirs.
fn retention_data(st: &Store) -> Result<()> {
    let mut late = span("cut", "late", Some("r"), "tool_call", 2 * HOUR);
    late.session_id = Some("cut-session".into());
    st.write(vec![
        in_session("old1", 5, "old", "u1"),
        in_session("old2", HOUR - 1, "old", "u1"),
        in_session("old3", 6, "mixed", "u1"),
        in_session("new1", HOUR, "mixed", "u1"),
        in_session("cut", 7, "cut-session", "u1"),
        late,
    ])?;
    let resolved = |s: &str| Score { score_type: Some(ScoreType::Boolean), ..Score::on_session(s, "resolved", 1.0, 3) };
    st.write_scores(vec![resolved("old"), resolved("mixed"), resolved("cut-session"), resolved("never"), Score::on_session("old", "tone", 0.5, 4)])?;
    Ok(())
}

fn check_retention(st: &Store, what: &str) {
    assert_eq!((st.span_count(), st.trace_count()), (2, 2), "{what}");
    assert!(on_session(st, "old").is_empty(), "{what}: the scores of a session with no trace left");
    for s in ["mixed", "cut-session", "never"] {
        assert_eq!(on_session(st, s), [("resolved".to_string(), 1.0)], "{what}: {s}");
    }
    assert_eq!(rows(st, json!({"score": {"name": "resolved"}}))[0].2, 3, "{what}");
    assert!(agg(st, json!({"score": {"name": "tone"}})).unwrap().is_empty(), "{what}");
}

#[test]
fn a_drop_takes_the_scores_of_a_session_with_no_trace_left() -> Result<()> {
    let _together = together();
    let d = dir("drop");
    let st = Store::open(&d, manual())?;
    retention_data(&st)?;
    st.commit()?;
    assert_eq!(on_session(&st, "old").len(), 2);
    let r = st.drop_before(HOUR + 5)?;
    assert_eq!((r.cutoff, r.spans_dropped, r.traces_dropped, r.traces_cut), (HOUR, 4, 3, 1));
    check_retention(&st, "after the drop");
    st.close()?;
    let st = Store::open(&d, manual())?;
    check_retention(&st, "after a reopen");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

fn child_store(var: &str) -> Result<Option<Store>> {
    let Ok(dir) = std::env::var(var) else { return Ok(None) };
    let durability = match std::env::var("MAGPIE_CHILD_DURABILITY").as_deref() {
        Ok("none") => Durability::None,
        Ok("os") => Durability::Os,
        _ => Durability::Disk,
    };
    Ok(Some(Store::open(&dir, Options { commit_interval: None, durability, ..Default::default() })?))
}

/// A child process gets, from its start to its `exec`, a copy of every open file of this process: also of the writer
/// lock of a store that another test of this file has open, and the lock stays held while the copy lives. A test that
/// drops its store and opens it again in that moment is refused ("another writer has this store open"):
/// `old_scores_stay_valid` failed that way once in a run with `pieces-default` (2026-12-03). So, as in
/// `tests/references.rs`: a child starts while no other test of this file runs (`run_child` takes `CHILDREN` alone),
/// and every other test holds `together` from its first line to its end. A test that starts a child holds `together`
/// too, from the end of its child to the end of its work on the store: with no hold there, the child of another test
/// started while this one had its store open, and its second open was refused (seen once, 2026-12-05, in
/// `crash_between_the_two_commits_of_a_drop_with_session_scores`, in a run with `pieces-default`).
static CHILDREN: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn together() -> std::sync::RwLockReadGuard<'static, ()> {
    CHILDREN.read().unwrap_or_else(|e| e.into_inner())
}

fn run_child(test: &str, var: &str, dir: &PathBuf, durability: &str) -> Result<()> {
    let _alone = CHILDREN.write().unwrap_or_else(|e| e.into_inner());
    let out = std::process::Command::new(std::env::current_exe()?)
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env(var, dir)
        .env("MAGPIE_CHILD_DURABILITY", durability)
        .output()?;
    assert!(!out.status.success(), "{durability}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
    Ok(())
}

/// The scores of the first commit of `crash_between_the_two_commits_with_scores`, and those of the commit that
/// stops half way: a replaced score on a session, a replaced category, a new boolean, a new score of a second author,
/// a new score on a session.
fn first_scores() -> Vec<Score> {
    vec![
        score(json!({"sessionId": "s1", "name": "resolved", "value": 1, "type": "boolean", "comment": "first", "at": 10})),
        score(json!({"traceId": "a", "name": "verdict", "label": "pass", "authorId": "ann", "evalId": "run-1", "at": 11})),
        score(json!({"traceId": "a", "name": "quality", "value": 0.5, "at": 12})),
    ]
}

fn second_scores() -> Vec<Score> {
    vec![
        score(json!({"sessionId": "s1", "name": "resolved", "value": 0, "type": "boolean", "comment": "second", "at": 20})),
        score(json!({"traceId": "a", "name": "verdict", "label": "fail", "authorId": "ann", "evalId": "run-1", "at": 21})),
        score(json!({"traceId": "a", "name": "verdict", "label": "pass", "authorId": "bob", "evalId": "run-1", "at": 22})),
        score(json!({"traceId": "a", "spanId": "r", "name": "grounded", "value": 1, "type": "boolean", "at": 23})),
        score(json!({"sessionId": "s2", "name": "resolved", "value": 1, "type": "boolean", "at": 24})),
    ]
}

/// The child half of `crash_between_the_two_commits_with_scores`. Does nothing unless that test started it.
#[test]
fn crash_between_the_two_commits_with_scores_child() -> Result<()> {
    let _together = together();
    let Some(st) = child_store("MAGPIE_SCORES_CHILD_DIR")? else { return Ok(()) };
    st.write(vec![in_session("a", 1, "s1", "u1")])?;
    st.write_scores(first_scores())?;
    st.commit()?;
    st.write(vec![in_session("b", 2, "s2", "u1")])?;
    st.write_scores(second_scores())?;
    testing::ABORT_BETWEEN_COMMITS.store(true, std::sync::atomic::Ordering::Relaxed);
    st.commit()?;
    unreachable!("the commit did not stop the process");
}

/// A crash after the traces index committed and before the span index did, with scores of the new kinds in the
/// commit: after open the store holds all of that commit (with a write log) or none of it (with no log). With no
/// log, the replaced score on the session and the replaced category are back as they were.
#[test]
fn crash_between_the_two_commits_with_scores() -> Result<()> {
    // The scores as the store gives them: normalized (a category with no value has the value 0).
    let stored = |v: Vec<Score>| -> Vec<serde_json::Value> { v.into_iter().map(|s| json!(s)).map(|mut s| if s["value"].is_null() { s["value"] = json!(0.0); s["type"] = json!("category"); s } else { s }).collect() };
    for durability in ["none", "os", "disk"] {
        let d = dir(&format!("between-{durability}"));
        run_child("crash_between_the_two_commits_with_scores_child", "MAGPIE_SCORES_CHILD_DIR", &d, durability)?;
        let _together = together();
        let st = Store::open(&d, manual())?;
        let (first, second) = (stored(first_scores()), stored(second_scores()));
        let all = |v: Vec<Score>| -> Vec<serde_json::Value> { v.into_iter().map(|s| json!(s)).collect() };
        let (on_s1, on_s2, of_a) = (all(st.get_session_scores("s1")?), all(st.get_session_scores("s2")?), all(st.get_scores("a")?));
        if durability == "none" {
            // No log: the half-done commit is lost. All of it.
            assert_eq!((on_s1, on_s2, of_a), (vec![first[0].clone()], vec![], vec![first[1].clone(), first[2].clone()]), "{durability}");
            assert_eq!(st.trace_count(), 1, "{durability}");
            assert_eq!(rows(&st, json!({"score": {"name": "resolved"}})), [row(json!(null), json!(null), 1, Some(1.0), &[])], "{durability}");
            assert_eq!(rows(&st, json!({"score": {"name": "verdict"}}))[0].4, BTreeMap::from([("pass".to_string(), 1)]), "{durability}");
        } else {
            // The log applies the lost commit again. All of it.
            assert_eq!((on_s1, on_s2), (vec![second[0].clone()], vec![second[4].clone()]), "{durability}");
            assert_eq!(of_a, vec![first[2].clone(), second[1].clone(), second[2].clone(), second[3].clone()], "{durability}");
            assert_eq!(st.trace_count(), 2, "{durability}");
            assert_eq!(rows(&st, json!({"score": {"name": "resolved"}})), [row(json!(null), json!(null), 2, Some(0.5), &[])], "{durability}");
            assert_eq!(rows(&st, json!({"score": {"name": "verdict"}}))[0].4, BTreeMap::from([("fail".to_string(), 1), ("pass".to_string(), 1)]), "{durability}");
        }
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The child half of `crash_between_the_two_commits_of_a_drop_with_session_scores`.
#[test]
fn crash_in_a_drop_with_session_scores_child() -> Result<()> {
    let _together = together();
    let Some(st) = child_store("MAGPIE_SCORES_DROP_CHILD_DIR")? else { return Ok(()) };
    retention_data(&st)?; // not committed: the drop commits it first, then stops between its own two commits
    testing::ABORT_IN_DROP.store(true, std::sync::atomic::Ordering::Relaxed);
    st.drop_before(HOUR)?;
    unreachable!("the drop did not stop the process");
}

/// A crash between the two commits of a drop: open finishes the drop, and the scores of the session that lost its
/// last trace are gone with it, with every durability.
#[test]
fn crash_between_the_two_commits_of_a_drop_with_session_scores() -> Result<()> {
    for durability in ["none", "os", "disk"] {
        let d = dir(&format!("drop-between-{durability}"));
        run_child("crash_in_a_drop_with_session_scores_child", "MAGPIE_SCORES_DROP_CHILD_DIR", &d, durability)?;
        let _together = together();
        let st = Store::open(&d, manual())?;
        check_retention(&st, &format!("{durability}: after the repair"));
        st.close()?;
        let st = Store::open(&d, manual())?;
        check_retention(&st, &format!("{durability}: after a reopen"));
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The child half of `crash_between_the_two_commits_of_a_delete_with_session_scores`.
#[test]
fn crash_in_a_delete_with_session_scores_child() -> Result<()> {
    let _together = together();
    let Some(st) = child_store("MAGPIE_SCORES_DELETE_CHILD_DIR")? else { return Ok(()) };
    retention_data(&st)?;
    testing::ABORT_IN_DELETE.store(true, std::sync::atomic::Ordering::Relaxed);
    st.delete_session("old")?;
    unreachable!("the delete did not stop the process");
}

/// A crash between the two commits of `delete_session`: open finishes the delete. The two traces of the session, and
/// the scores on it, are gone; the other sessions keep theirs.
#[test]
fn crash_between_the_two_commits_of_a_delete_with_session_scores() -> Result<()> {
    for durability in ["none", "os", "disk"] {
        let d = dir(&format!("delete-between-{durability}"));
        run_child("crash_in_a_delete_with_session_scores_child", "MAGPIE_SCORES_DELETE_CHILD_DIR", &d, durability)?;
        let _together = together();
        for what in ["after the repair", "after a reopen"] {
            let st = Store::open(&d, manual())?;
            assert_eq!((st.span_count(), st.trace_count()), (4, 3), "{durability}: {what}");
            assert!(on_session(&st, "old").is_empty() && st.get_session("old")?.is_none(), "{durability}: {what}");
            for s in ["mixed", "cut-session", "never"] {
                assert_eq!(on_session(&st, s), [("resolved".to_string(), 1.0)], "{durability}: {what}: {s}");
            }
            st.close()?;
        }
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A score of a store made before schema 8 has a key of four parts. A score with no session, author and eval id
/// still has that key: written again, it replaces. And a store of another schema version is refused.
#[test]
fn old_scores_stay_valid() -> Result<()> {
    let _together = together();
    let d = dir("old");
    let st = Store::open(&d, manual())?;
    // the JSON of a score as it was before: these fields only
    let old = r#"{"traceId":"t","spanId":null,"name":"q","value":0.5,"label":"pass","source":"human","comment":null,"at":1}"#;
    st.write_scores(vec![serde_json::from_str::<Score>(old).unwrap()])?;
    st.commit()?;
    let got = st.get_scores("t")?;
    assert_eq!(serde_json::to_string(&got[0]).unwrap(), old);
    // no type: a number (it is in the average), and its label counts
    assert_eq!(rows(&st, json!({"score": {"name": "q"}})), [row(json!(null), json!(null), 1, Some(0.5), &[("pass", 1)])]);
    st.write_scores(vec![Score { label: Some("fail".into()), source: Some("human".into()), ..Score::new("t", "q", 0.25, 2) }])?;
    st.commit()?;
    assert_eq!(st.get_scores("t")?.iter().map(|s| s.value).collect::<Vec<_>>(), [0.25]);
    st.close()?;
    // The commit of another schema version: the store is refused, with the versions in the message. Schema 13 is
    // the one before this build's (schema 14 packs the postings and positions files, D-s2-1): a writer and a
    // read-only open both refuse it. The way up is `export` with the old build and `magpie-server import` with this one.
    for meta in [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")] {
        let text = std::fs::read_to_string(&meta)?;
        let this = format!(r#"\"schema_version\":{}"#, magpiedb::internals::SCHEMA_VERSION);
        assert!(text.contains(&this), "{text}");
        std::fs::write(&meta, text.replace(&this, r#"\"schema_version\":13"#))?;
    }
    for read_only in [false, true] {
        let e = Store::open(&d, Options { read_only, ..manual() }).err().expect("a store of schema 13 opened").to_string();
        assert!(e.contains(&format!("format version 13, and this build of magpiedb reads format version {}", magpiedb::internals::SCHEMA_VERSION)), "read_only {read_only}: {e}");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
