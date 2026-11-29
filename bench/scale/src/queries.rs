//! Q1..Q11 (and Q13, Q14, Q18, Q19, Q20, Q21a of SPEC) against a store, each checked against the truth, and the concurrent mix.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::*;
use serde_json::{json, Value};

use crate::gen::*;

pub const NAMES: [&str; 17] = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8", "Q9", "Q10", "Q11", "Q13", "Q14", "Q18", "Q19", "Q20", "Q21a"];

/// Checks the engine cannot answer today (bench/SPEC.md): reported, not run. None since ANU-39 gave a session list.
fn not_supported(_q: usize, _t: &Truth) -> Option<String> {
    None
}

/// Answers built in the harness from several engine calls (SPEC: say so). None since ANU-41 gave aggregate
/// percentiles, top-N and an error count.
fn client_side(_q: usize) -> bool {
    false
}

fn words(w: &str) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

fn same(what: &str, got: &[String], want: &[String]) -> Result<(), String> {
    if got == want {
        return Ok(());
    }
    let i = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
    Err(format!("{what}: got {} ids, want {}; first difference at {i}: got {:?}, want {:?}", got.len(), want.len(), got.get(i), want.get(i)))
}

fn num(what: &str, got: u64, want: u64) -> Result<String, String> {
    if got == want { Ok(format!("{what}={got}")) } else { Err(format!("{what}: got {got}, want {want}")) }
}

fn traces(st: &Store, any_span: Vec<Filter>, user: Option<&str>) -> Result<TraceList, String> {
    let filter = TraceFilter { user_id: user.map(Into::into), ..Default::default() };
    st.find_traces(&TraceQuery { filter, any_span, limit: 50, ..Default::default() }).map_err(|e| e.to_string())
}

fn trace_check(what: &str, r: TraceList, count: u64, top: &Top50) -> Result<String, String> {
    let note = num(what, r.count, count)?;
    same(what, &r.traces.iter().map(|t| t.trace_id.clone()).collect::<Vec<_>>(), &top.ids())?;
    Ok(note)
}

/// Runs query `q` (index in NAMES) once and checks the answer. `tick` picks the trace for Q4.
pub fn exec(st: &Store, t: &Truth, q: usize, tick: usize) -> Result<String, String> {
    let e = |e: Error| e.to_string();
    match q {
        0 => num("count", st.count(&words(RARE)).map_err(e)?, t.q1_rare_spans),
        1 => {
            let hits = st.search(&words(COMMON), Sort::Newest, 50).map_err(e)?;
            same("Q2", &hits.iter().map(|h| h.span_id.clone()).collect::<Vec<_>>(), &t.q2_newest50.ids())?;
            Ok(format!("{} newest of {} spans", hits.len(), t.q2_common_spans))
        }
        2 => num("count", st.count(&Filter { text: Some(Text::phrase(PHRASE)), ..Default::default() }).map_err(e)?, t.q3_phrase_spans),
        3 => {
            let (_, id, spans, bytes) = &t.q4_traces[tick % t.q4_traces.len()];
            let sp = st.get_trace(id).map_err(e)?;
            let got: u64 = sp.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum();
            num("spans", sp.len() as u64, *spans)?;
            num("bytes", got, *bytes)
        }
        4 => trace_check("Q5 traces", traces(st, vec![], Some(Q5_USER))?, t.q5_traces, &t.q5_newest50),
        5 => by_model(st, "Q6", Some(AGG_FROM), None, &t.q6_by_model),
        6 => {
            let any = vec![
                Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() },
                Filter { kind: Some("model_generation".into()), model: Some(Q7_MODEL.into()), ..Default::default() },
            ];
            trace_check("Q7 traces", traces(st, any, None)?, t.q7_traces, &t.q7_newest50)
        }
        7 => {
            let f = Filter { text: Some(Text::words(COMMON)), kind: Some("tool_call".into()), from: Some(AGG_FROM), ..Default::default() };
            num("count", st.count(&f).map_err(e)?, t.q8_spans)
        }
        8 => trace_check("Q9 traces", traces(st, vec![words(COMMON)], None)?, t.q9_traces, &t.q9_newest50),
        9 => trace_check("Q10 traces", traces(st, vec![], None)?, t.traces, &t.q10_newest50),
        10 => by_model(st, "Q11", Some(Q11_FROM), Some(Q11_TO), &t.q11_by_model),
        11 => {
            // the newest 50 sessions that started in [AGG_FROM, END_MS), with the count: one find_sessions call
            let q = SessionQuery { filter: SessionFilter { from: Some(AGG_FROM), to: Some(END_MS), ..Default::default() }, limit: 50, ..Default::default() };
            let l = st.find_sessions(&q).map_err(e)?;
            num("Q13 sessions", l.count, t.q13_sessions)?;
            let got: Vec<Session> = l
                .sessions
                .into_iter()
                .map(|s| Session {
                    id: s.session_id,
                    start: s.started_at,
                    traces: s.trace_count,
                    first_input: preview(&s.first_input),
                    last_output: preview(&s.last_output),
                    tokens: s.input_tokens + s.output_tokens,
                    cost_nanos: s.cost_nanos,
                    errors: s.error_count,
                    ..Default::default()
                })
                .collect();
            let key = |v: &[Session]| v.iter().map(|s| (s.id.clone(), s.start, s.traces, s.first_input.clone(), s.last_output.clone(), s.tokens, s.cost_nanos, s.errors)).collect::<Vec<_>>();
            if key(&got) != key(&t.q13_newest50) {
                let i = got.iter().zip(&t.q13_newest50).position(|(a, b)| key(std::slice::from_ref(a)) != key(std::slice::from_ref(b)));
                return Err(format!("Q13: {} rows, want {}; first difference at {i:?}", got.len(), t.q13_newest50.len()));
            }
            Ok(format!("{} sessions, newest 50, one find_sessions (previews cut to {PREVIEW_CHARS} characters here)", l.count))
        }
        12 => {
            // per model: n and the exact p50/p95/p99 of the duration (nearest rank), one aggregate call
            let q = AggregateQuery {
                filter: Filter { kind: Some("model_generation".into()), from: Some(AGG_FROM), ..Default::default() },
                group_by: GroupBy::Field(StrField::Model),
                percentiles: [50.0, 95.0, 99.0].map(|p| Percentile { p, ..Default::default() }).to_vec(),
                ..Default::default()
            };
            let got: std::collections::BTreeMap<String, (u64, i64, i64, i64)> = st.aggregate_query(&q).map_err(e)?.into_iter().filter_map(|r| match (r.key, r.percentiles.as_slice()) {
                (GroupKey::Str(m), [Some(a), Some(b), Some(c)]) => Some((m, (r.count, *a as i64, *b as i64, *c as i64))),
                _ => None,
            }).collect();
            if got != t.q14_by_model {
                return Err(format!("Q14: got {got:?}, want {:?}", t.q14_by_model));
            }
            Ok(format!("{} models, exact p50/p95/p99, one aggregate_query", got.len()))
        }
        13 => {
            // the 10 users with the highest cost: top-N in one aggregate call
            let q = AggregateQuery {
                filter: Filter { from: Some(AGG_FROM), ..Default::default() },
                group_by: GroupBy::Field(StrField::UserId),
                metrics: vec![Metric::CostNanos],
                sort: Some(GroupSort { by: GroupSortBy::Sum(0), order: Order::Desc }),
                limit: Some(10),
                ..Default::default()
            };
            let v: Vec<(String, u64)> = st.aggregate_query(&q).map_err(e)?.into_iter().filter_map(|r| match r.key {
                GroupKey::Str(u) if r.sums[0] > 0 => Some((u, r.sums[0])),
                _ => None,
            }).collect();
            if v != t.q18_top10 {
                return Err(format!("Q18: got {v:?}, want {:?}", t.q18_top10));
            }
            Ok("top 10 by cost, one aggregate_query (sort + limit)".to_string())
        }
        14 => {
            // per hour: count, errors, tokens, cost in one aggregate call
            let q = AggregateQuery {
                filter: Filter { kind: Some("model_generation".into()), environment: Some(Q19_ENV.into()), from: Some(AGG_FROM), to: Some(END_MS), ..Default::default() },
                group_by: GroupBy::Time { bucket_ms: HOUR_MS },
                metrics: vec![Metric::ErrorCount, Metric::TotalTokens, Metric::CostNanos],
                ..Default::default()
            };
            let got: std::collections::BTreeMap<i64, (u64, u64, u64, u64)> = st.aggregate_query(&q).map_err(e)?
                .into_iter().map(|r| (if let GroupKey::Time(h) = r.key { h } else { i64::MIN }, (r.count, r.sums[0], r.sums[1], r.sums[2])))
                .collect();
            if got != t.q19_hours {
                let d = got.iter().find(|(h, v)| t.q19_hours.get(h) != Some(v));
                return Err(format!("Q19: {} hours, want {}; first difference {d:?}", got.len(), t.q19_hours.len()));
            }
            Ok(format!("{} hours, one aggregate_query", got.len()))
        }
        15 => {
            // a filter tree: (failed OR a cost of the limit or more) AND NOT (a span of the model)
            let filter = TraceFilter {
                or: Some(vec![
                    TraceFilter { has_error: Some(true), ..Default::default() },
                    TraceFilter { cost_nanos: Some(NumRange { min: Some(t.q20_cost_min), max: None }), ..Default::default() },
                ]),
                not: Some(Box::new(TraceFilter { any_span: vec![Filter { model: Some(Q20_MODEL.into()), ..Default::default() }], ..Default::default() })),
                ..Default::default()
            };
            let r = st.find_traces(&TraceQuery { filter, limit: 50, ..Default::default() }).map_err(e)?;
            trace_check("Q20", r, t.q20_traces, &t.q20_newest50)
        }
        16 => {
            // a time series per model: spans and cost per hour and model, one aggregate call (from the saved sums)
            let q = AggregateQuery {
                filter: Filter { kind: Some("model_generation".into()), from: Some(AGG_FROM), to: Some(END_MS), ..Default::default() },
                group_by: GroupBy::Time { bucket_ms: HOUR_MS },
                then_by: Some(GroupBy::Field(StrField::Model)),
                metrics: vec![Metric::CostNanos],
                ..Default::default()
            };
            let got: Vec<(i64, String, u64, u64)> = st.aggregate_query(&q).map_err(e)?.into_iter().filter_map(|r| match (r.key, r.key2) {
                (GroupKey::Time(h), Some(GroupKey::Str(m))) => Some((h, m, r.count, r.sums[0])),
                _ => None,
            }).collect();
            if got != t.q21_cells {
                let d = got.iter().zip(&t.q21_cells).find(|(a, b)| a != b);
                return Err(format!("Q21a: {} rows, want {}; first difference {d:?}", got.len(), t.q21_cells.len()));
            }
            Ok(format!("{} rows (hour x model), one aggregate_query with then_by", got.len()))
        }
        q => Err(format!("no query {q}")),
    }
}

/// Count and total tokens per model of model_generation spans in [from, to): Q6 and Q11.
fn by_model(st: &Store, q: &str, from: Option<i64>, to: Option<i64>, want: &std::collections::BTreeMap<String, (u64, u64)>) -> Result<String, String> {
    let f = Filter { kind: Some("model_generation".into()), from, to, ..Default::default() };
    let rows = st.aggregate(&f, GroupBy::Field(StrField::Model), &[Metric::TotalTokens]).map_err(|e| e.to_string())?;
    let got: Vec<(String, (u64, u64))> =
        rows.into_iter().map(|r| (if let GroupKey::Str(s) = r.key { s } else { format!("{:?}", r.key) }, (r.count, r.sums[0]))).collect();
    let want: Vec<(String, (u64, u64))> = want.iter().map(|(k, v)| (k.clone(), *v)).collect();
    if got != want {
        return Err(format!("{q}: got {got:?}, want {want:?}"));
    }
    Ok(format!("{} models, {} tokens", got.len(), got.iter().map(|x| x.1 .1).sum::<u64>()))
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 * p) as usize).min(v.len() - 1)]
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Each query 8 times. Run 1 = cold_ms (new process or not, the OS cache may be warm), runs 2..8 = warm.
/// Q4 = 20 traces per run; the time of a run is the median time of one get_trace.
pub fn sequential(st: &Store, t: &Truth) -> (Value, bool) {
    let (mut out, mut all_ok) = (serde_json::Map::new(), true);
    for (q, name) in NAMES.iter().enumerate() {
        if let Some(why) = not_supported(q, t) {
            eprintln!("{name:>4} n/a  not supported: {why}");
            out.insert(name.to_string(), json!({"ok": false, "cold_ms": null, "warm_ms": [], "note": format!("not supported: {why}")}));
            continue;
        }
        let (mut times, mut fail, mut note) = (vec![], None::<String>, String::new());
        for _ in 0..8 {
            let reps = if q == 3 { t.q4_traces.len().max(1) } else { 1 };
            let mut one = vec![];
            for i in 0..reps {
                let t0 = Instant::now();
                let r = exec(st, t, q, i);
                one.push(t0.elapsed().as_secs_f64() * 1000.0);
                match r {
                    Ok(n) => note = n,
                    Err(m) => fail = fail.or(Some(m)),
                }
            }
            times.push(pct(&mut one, 0.5));
        }
        let ok = fail.is_none();
        all_ok &= ok;
        let mut warm: Vec<f64> = times[1..].to_vec();
        let med = pct(&mut warm.clone(), 0.5);
        let note = fail.map_or(note, |m| format!("FAIL: {m}"));
        eprintln!("{:>4} {} cold {:>9.2} ms  warm median {:>9.2} ms  {}", name, if ok { "ok  " } else { "FAIL" }, times[0], med, note);
        warm.iter_mut().for_each(|x| *x = r3(*x));
        let mut v = json!({"ok": ok, "cold_ms": r3(times[0]), "warm_ms": warm, "warm_median_ms": r3(med), "note": note});
        if client_side(q) {
            v["client_side"] = true.into();
        }
        out.insert(name.to_string(), v);
    }
    (Value::Object(out), all_ok)
}

/// `threads` threads run Q1 Q2 Q3 Q4 Q5 Q7 Q8 round robin for `secs` seconds. Answers are checked too.
pub fn concurrent(st: &Store, t: &Truth, threads: usize, secs: u64) -> (Value, bool) {
    const MIX: [usize; 7] = [0, 1, 2, 3, 4, 6, 7];
    let stop = AtomicBool::new(false);
    let t0 = Instant::now();
    let per: Vec<Vec<(usize, f64, Option<String>)>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..threads)
            .map(|th| {
                let stop = &stop;
                sc.spawn(move || {
                    let mut log = vec![];
                    let mut i = th;
                    while !stop.load(Relaxed) {
                        let q = MIX[i % MIX.len()];
                        let s = Instant::now();
                        let r = exec(st, t, q, i * 7 + th);
                        log.push((q, s.elapsed().as_secs_f64() * 1000.0, r.err()));
                        i += 1;
                    }
                    log
                })
            })
            .collect();
        std::thread::sleep(Duration::from_secs(secs));
        stop.store(true, Relaxed);
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let wall = t0.elapsed().as_secs_f64();
    let all: Vec<_> = per.into_iter().flatten().collect();
    let fails: Vec<&String> = all.iter().filter_map(|x| x.2.as_ref()).collect();
    let mut by = serde_json::Map::new();
    for q in MIX {
        let mut v: Vec<f64> = all.iter().filter(|x| x.0 == q).map(|x| x.1).collect();
        by.insert(NAMES[q].into(), json!({"n": v.len(), "p50_ms": r3(pct(&mut v, 0.5)), "p99_ms": r3(pct(&mut v, 0.99)), "max_ms": r3(pct(&mut v, 1.0))}));
    }
    let qps = all.len() as f64 / wall;
    eprintln!("concurrency: {threads} threads, {:.1}s, {:.1} queries/s, {} failures", wall, qps, fails.len());
    for (k, v) in &by {
        eprintln!("  {k:>3} n={} p50 {} ms p99 {} ms max {} ms", v["n"], v["p50_ms"], v["p99_ms"], v["max_ms"]);
    }
    let v = json!({"threads": threads, "seconds": r3(wall), "total_queries": all.len(), "qps": r3(qps), "failures": fails.len(),
        "first_failure": fails.first(), "per_query": by});
    (v, fails.is_empty())
}
