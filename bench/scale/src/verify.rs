//! Brute-force truth: keeps every span, tokenizes like the store (runs of letters and digits, lowercase), and
//! recomputes the answers the slow, obvious way. Used by `--verify` to check the streaming truth of gen.rs.

use std::collections::{BTreeMap, HashMap};

use magpiedb::Span;

use crate::gen::*;

fn toks(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

fn has_word(s: &Span, w: &str) -> bool {
    toks(&s.input).iter().chain(toks(&s.output).iter()).any(|t| t == w)
}

fn has_phrase(s: &Span, p: &str) -> bool {
    let want: Vec<&str> = p.split(' ').collect();
    [&s.input, &s.output].iter().any(|t| toks(t).windows(want.len()).any(|w| w.iter().zip(&want).all(|(a, b)| a == b)))
}

fn top(mut v: Vec<(i64, String)>) -> Top50 {
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    v.truncate(50);
    Top50(v)
}

/// `q20_cost_min`: the cost limit of Q20, a parameter of the run (gen.rs).
pub fn brute(spans: &[Span], q20_cost_min: u64) -> Truth {
    let mut t = Truth { spans: spans.len() as u64, q20_cost_min, ..Default::default() };
    let (mut q2, mut by_trace): (Vec<(i64, String)>, HashMap<&str, Vec<&Span>>) = (vec![], HashMap::new());
    for s in spans {
        by_trace.entry(&s.trace_id).or_default().push(s);
        t.raw_bytes += (s.input.len() + s.output.len()) as u64;
        t.q1_rare_spans += has_word(s, RARE) as u64;
        t.q3_phrase_spans += has_phrase(s, PHRASE) as u64;
        t.decoy_spans += has_phrase(s, DECOY) as u64;
        if has_word(s, COMMON) {
            t.q2_common_spans += 1;
            q2.push((s.started_at, s.span_id.clone()));
            t.q8_spans += (s.kind == "tool_call" && s.started_at >= AGG_FROM) as u64;
        }
        if s.kind == "model_generation" && s.started_at >= AGG_FROM {
            let e = t.q6_by_model.entry(s.model.clone().unwrap()).or_insert((0, 0));
            e.0 += 1;
            e.1 += s.input_tokens + s.output_tokens;
        }
        if s.kind == "model_generation" && s.started_at >= Q11_FROM && s.started_at < Q11_TO {
            let e = t.q11_by_model.entry(s.model.clone().unwrap()).or_insert((0, 0));
            e.0 += 1;
            e.1 += s.input_tokens + s.output_tokens;
        }
    }
    t.q2_newest50 = top(q2);
    t.traces = by_trace.len() as u64;
    let (mut q5, mut q7, mut q9, mut q10, mut q20) = (vec![], vec![], vec![], vec![], vec![]);
    let cost_of = |s: &Span| s.cost.map_or(0, |c| (c * 1e9).round() as u64);
    let mut per: BTreeMap<u64, (String, u64, u64)> = BTreeMap::new();
    for (id, sp) in &by_trace {
        let start = sp.iter().map(|s| s.started_at).min().unwrap();
        let root = sp.iter().find(|s| s.parent_span_id.is_none()).unwrap();
        q10.push((start, id.to_string()));
        if root.user_id.as_deref() == Some(Q5_USER) {
            q5.push((start, id.to_string()));
        }
        if sp.iter().any(|s| s.kind == "tool_call" && s.has_error())
            && sp.iter().any(|s| s.kind == "model_generation" && s.model.as_deref() == Some(Q7_MODEL))
        {
            q7.push((start, id.to_string()));
        }
        if sp.iter().any(|s| has_word(s, COMMON)) {
            q9.push((start, id.to_string()));
        }
        let failed_or_costly = sp.iter().any(|s| s.has_error()) || sp.iter().map(|s| cost_of(s)).sum::<u64>() >= q20_cost_min;
        if failed_or_costly && !sp.iter().any(|s| s.model.as_deref() == Some(Q20_MODEL)) {
            q20.push((start, id.to_string()));
        }
        per.insert(fnv(id), (id.to_string(), sp.len() as u64, sp.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum()));
    }
    (t.q5_traces, t.q7_traces, t.q9_traces) = (q5.len() as u64, q7.len() as u64, q9.len() as u64);
    (t.q20_traces, t.q20_newest50) = (q20.len() as u64, top(q20));
    (t.q5_newest50, t.q7_newest50, t.q9_newest50, t.q10_newest50) = (top(q5), top(q7), top(q9), top(q10));
    t.q4_traces = per.into_iter().take(20).map(|(h, (id, n, b))| (h, id, n, b)).collect();

    // Q13: group the traces by the session id of their root span
    let nanos = |s: &Span| s.cost.map_or(0, |c| (c * 1e9).round() as u64);
    let mut sessions: HashMap<&str, Vec<(i64, &str, &Vec<&Span>)>> = HashMap::new();
    for (id, sp) in &by_trace {
        let root = sp.iter().find(|s| s.parent_span_id.is_none()).unwrap();
        sessions.entry(root.session_id.as_deref().unwrap()).or_default().push((sp.iter().map(|s| s.started_at).min().unwrap(), id, sp));
    }
    fn root<'a>(sp: &[&'a Span]) -> &'a Span {
        sp.iter().find(|s| s.parent_span_id.is_none()).unwrap()
    }
    let mut rows: Vec<Session> = vec![];
    for (sid, mut ts) in sessions {
        ts.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        let first = ts[0];
        let last = *ts.iter().max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(a.1))).unwrap();
        let all = || ts.iter().flat_map(|t| t.2.iter());
        let row = Session {
            id: sid.to_string(), start: first.0, traces: ts.len() as u64,
            first_input: root(first.2).input.chars().take(PREVIEW_CHARS).collect(),
            last_output: root(last.2).output.chars().take(PREVIEW_CHARS).collect(),
            tokens: all().map(|s| s.input_tokens + s.output_tokens).sum(),
            cost_nanos: all().map(|s| nanos(s)).sum(), errors: all().filter(|s| s.has_error()).count() as u64,
            ..Default::default()
        };
        if row.start >= AGG_FROM && row.start < END_MS {
            rows.push(row);
        }
    }
    t.q13_sessions = rows.len() as u64;
    rows.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| a.id.cmp(&b.id)));
    rows.truncate(50);
    t.q13_newest50 = rows;

    // Q14, Q18, Q19, Q21a
    let mut dur: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    let mut cost: HashMap<&str, u64> = HashMap::new();
    let mut cells: BTreeMap<(i64, String), (u64, u64)> = BTreeMap::new();
    for s in spans {
        if s.kind == "model_generation" && s.started_at >= AGG_FROM && s.started_at < END_MS {
            let e = cells.entry((s.started_at - s.started_at.rem_euclid(3_600_000), s.model.clone().unwrap())).or_default();
            *e = (e.0 + 1, e.1 + nanos(s));
        }
        if s.kind == "model_generation" && s.started_at >= AGG_FROM {
            dur.entry(s.model.clone().unwrap()).or_default().push(s.ended_at.unwrap() - s.started_at);
        }
        if s.started_at >= AGG_FROM && nanos(s) > 0 {
            *cost.entry(s.user_id.as_deref().unwrap()).or_default() += nanos(s);
        }
        if s.kind == "model_generation" && s.environment.as_deref() == Some("prod") && s.started_at >= AGG_FROM && s.started_at < END_MS {
            let e = t.q19_hours.entry(s.started_at - s.started_at.rem_euclid(3_600_000)).or_default();
            *e = (e.0 + 1, e.1 + s.has_error() as u64, e.2 + s.input_tokens + s.output_tokens, e.3 + nanos(s));
        }
    }
    for (m, mut v) in dur {
        v.sort();
        let at = |p: f64| v[((p / 100.0 * v.len() as f64).ceil() as usize).max(1) - 1];
        t.q14_by_model.insert(m, (v.len() as u64, at(50.0), at(95.0), at(99.0)));
    }
    let mut users: Vec<(String, u64)> = cost.into_iter().map(|(u, c)| (u.to_string(), c)).collect();
    users.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    users.truncate(10);
    t.q18_top10 = users;
    t.q21_cells = cells.into_iter().map(|((h, m), (n, c))| (h, m, n, c)).collect();
    t
}

/// Names of the truth fields that differ.
pub fn diff(a: &Truth, b: &Truth) -> Vec<String> {
    let (x, y) = (serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
    x.as_object().unwrap().iter().filter(|(k, v)| y[k.as_str()] != **v).map(|(k, _)| k.clone()).collect()
}
