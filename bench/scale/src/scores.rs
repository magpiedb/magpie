//! `magpie-scale scores`: writes scores on the traces of a kept store, runs the sums of scores (ANU-45) and checks
//! every answer against what it wrote.
//!
//! One score named `quality` on each of the newest `--scores` traces (all traces if the store has fewer): a value
//! k / 1000 and a time up to 7 days after the start of the trace, both from the trace id; every fifth score has a
//! label (`bad` below 0.5, `good` from 0.5). The tool keeps what it wrote: per day the count and the sum, per user
//! the count, the scores of the traces that failed, the counts per label.
//!
//! The sums: per day (the scores alone); all scores with three percentiles; per user, the 10 users with the most
//! scores (a join with the trace summaries, the key from a column); per model (a join, the key from the facts of
//! the summary; checked against `find_traces` with the same score and model); the traces that failed (a trace
//! filter); a root attribute that no span has (the pass over the root spans).
//!
//! Counts do not depend on the machine. Times (`*_ms`) do: the result names the power source, and a time counts
//! only from a quiet machine on AC power (AGENTS.md rule 2).
//!
//! The store is changed in place (it gets the scores): run it on a copy if the store is needed again (`cp -cR` on
//! APFS costs no disk). The result goes to stdout and `--out` only.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use magpiedb::*;
use serde_json::{json, Value};

const DAY: i64 = 86_400_000;
const NAME: &str = "quality";

/// FNV-1a: the same on every machine and build.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Runs `f` four times. (answer of the first run, cold ms, warm ms).
fn timed<T>(f: impl Fn() -> Result<T, Error>) -> Result<(T, f64, Vec<f64>), String> {
    let mut times = Vec::new();
    let mut first = None;
    for _ in 0..4 {
        let t = Instant::now();
        let r = f().map_err(|e| e.to_string())?;
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        first.get_or_insert(r);
    }
    Ok((first.expect("four runs"), times[0], times[1..].to_vec()))
}

pub fn run(dir: &Path, n: u64) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    let st = Store::open(dir, Options { durability: Durability::None, commit_interval: None, pieces: crate::pieces(), ..Options::default() }).map_err(e)?;
    let traces_in_store = st.trace_count();
    // The traces, newest first, page by page.
    let mut traces: Vec<TraceRef> = Vec::new();
    let mut cursor = None;
    while (traces.len() as u64) < n {
        let page = st.find_traces(&TraceQuery { limit: 10_000.min((n - traces.len() as u64) as usize), cursor, ..Default::default() }).map_err(e)?;
        traces.extend(page.traces);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    // One score per trace; what the sums must give.
    let mut days: BTreeMap<i64, (u64, f64)> = BTreeMap::new();
    let mut users: BTreeMap<Option<String>, u64> = BTreeMap::new();
    let mut labels: BTreeMap<String, u64> = BTreeMap::new();
    let (mut failed, mut failed_sum, mut total) = (0u64, 0.0f64, 0.0f64);
    let t = Instant::now();
    for chunk in traces.chunks(10_000) {
        let mut batch = Vec::with_capacity(chunk.len());
        for tr in chunk {
            let h = hash(&tr.trace_id);
            let value = (h % 1000) as f64 / 1000.0;
            let at = tr.started_at + ((h >> 10) % (7 * DAY as u64)) as i64;
            let mut s = Score::new(tr.trace_id.clone(), NAME, value, at);
            s.source = Some("llm-judge".into());
            if h % 5 == 0 {
                let label = if value < 0.5 { "bad" } else { "good" };
                s.label = Some(label.into());
                *labels.entry(label.into()).or_default() += 1;
            }
            let d = days.entry(at.div_euclid(DAY) * DAY).or_default();
            *d = (d.0 + 1, d.1 + value);
            *users.entry(tr.user_id.clone()).or_default() += 1;
            if tr.error_count > 0 {
                (failed, failed_sum) = (failed + 1, failed_sum + value);
            }
            total += value;
            batch.push(s);
        }
        st.write_scores(batch).map_err(e)?;
    }
    st.commit().map_err(e)?;
    let write_ms = t.elapsed().as_secs_f64() * 1000.0;
    let scores = traces.len() as u64;
    let close = |a: Option<f64>, sum: f64, count: u64| a.is_some_and(|a| (a - sum / count as f64).abs() <= 1e-9);
    let query = |q: Value| -> ScoreAggregateQuery { serde_json::from_value(q).expect("a valid query") };
    let mut out = serde_json::Map::new();
    let mut pass = true;
    let mut report = |name: &str, what: &str, rows: usize, ok: bool, cold: f64, warm: Vec<f64>| {
        pass &= ok;
        out.insert(name.into(), json!({"what": what, "ok": ok, "rows": rows, "cold_ms": cold, "warm_ms": warm}));
    };

    let q = query(json!({"score": {"name": NAME}, "groupBy": {"time": {"bucketMs": DAY}}}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    let ok = rows.len() == days.len() && rows.iter().all(|r| matches!(&r.key, GroupKey::Time(t) if days.get(t).is_some_and(|d| d.0 == r.count && close(r.avg, d.1, d.0))));
    report("per_day", "count and average per day of the score's own time: the columns of the scores, no join", rows.len(), ok, cold, warm);

    let q = query(json!({"score": {"name": NAME}, "percentiles": [50, 95, 99]}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    let ok = rows.len() == usize::from(scores > 0) && rows.iter().all(|r| r.count == scores && close(r.avg, total, scores) && r.labels == labels && r.percentiles.iter().all(Option::is_some));
    report("all_with_percentiles", "every score: count, average, p50, p95, p99 and the counts per label", rows.len(), ok, cold, warm);

    let q = query(json!({"score": {"name": NAME}, "groupBy": {"traceField": "userId"}, "sort": {"by": "count"}, "limit": 10}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    let mut top: Vec<(GroupKey, u64)> = users.iter().map(|(u, c)| (u.clone().map_or(GroupKey::Missing, GroupKey::Str), *c)).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(10);
    let ok = rows.iter().map(|r| (r.key.clone(), r.count)).collect::<Vec<_>>() == top;
    report("top_10_users", "the 10 users with the most scores: a join with one summary per scored trace, the key from a column", rows.len(), ok, cold, warm);

    let q = query(json!({"score": {"name": NAME}, "groupBy": {"traceField": "model"}}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    // Another way to the same count: the traces with the score and a span of the model (one score per trace).
    let mut ok = rows.iter().map(|r| r.count).sum::<u64>() >= scores;
    for r in &rows {
        let GroupKey::Str(model) = &r.key else { continue };
        let any_span = vec![Filter { model: Some(model.clone()), ..Default::default() }];
        let any_score = vec![ScoreFilter { name: NAME.into(), ..Default::default() }];
        ok &= st.find_traces(&TraceQuery { any_span, any_score, limit: 0, ..Default::default() }).map_err(e)?.count == r.count;
    }
    report("per_model", "per model of the trace: a join, the key from the facts of the summaries (a trace with two models is in both groups)", rows.len(), ok, cold, warm);

    let q = query(json!({"score": {"name": NAME}, "traces": {"hasError": true}}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    let ok = rows.len() == usize::from(failed > 0) && rows.iter().all(|r| r.count == failed && close(r.avg, failed_sum, failed));
    report("failed_traces", "the scores of the traces that failed: a trace filter", rows.len(), ok, cold, warm);

    let q = query(json!({"score": {"name": NAME}, "groupBy": {"rootAttribute": "no.such.attribute"}}));
    let (rows, cold, warm) = timed(|| st.aggregate_scores(&q))?;
    let ok = rows.len() == usize::from(scores > 0) && rows.iter().all(|r| r.key == GroupKey::Missing && r.count == scores);
    report("root_attribute", "by an attribute of the root span that no span has: the summaries, then one root span per scored trace", rows.len(), ok, cold, warm);

    let segments = st.segments().map_err(e)?;
    let of = |index: &str| segments.iter().filter(|s| s.index == index).count();
    st.close().map_err(e)?;
    Ok(json!({
        "pass": pass, "power": crate::delete::power(), "store": dir,
        "scores_written": scores, "scored_traces": scores, "traces_in_store": traces_in_store, "write_and_commit_ms": write_ms,
        "segments": {"spans": of("spans"), "traces": of("traces")},
        "reads": {
            "per_day": {"score_documents": scores},
            "a_join": {"score_documents": scores, "trace_ids_looked_up_in_each_traces_segment": scores, "summaries": scores.min(traces_in_store)},
            "root_attribute": {"score_documents": scores, "summaries": scores.min(traces_in_store), "root_spans": scores.min(traces_in_store)},
        },
        "queries": out,
    }))
}
