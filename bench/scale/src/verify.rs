//! Brute-force truth: keeps every span, tokenizes like the store (runs of letters and digits, lowercase), and
//! recomputes the answers the slow, obvious way. Used by `--verify` to check the streaming truth of gen.rs.

use std::collections::{BTreeMap, HashMap};

use magpie_core::Span;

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

pub fn brute(spans: &[Span]) -> Truth {
    let mut t = Truth { spans: spans.len() as u64, ..Default::default() };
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
    let (mut q5, mut q7, mut q9, mut q10) = (vec![], vec![], vec![], vec![]);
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
        per.insert(fnv(id), (id.to_string(), sp.len() as u64, sp.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum()));
    }
    (t.q5_traces, t.q7_traces, t.q9_traces) = (q5.len() as u64, q7.len() as u64, q9.len() as u64);
    (t.q5_newest50, t.q7_newest50, t.q9_newest50, t.q10_newest50) = (top(q5), top(q7), top(q9), top(q10));
    t.q4_traces = per.into_iter().take(20).map(|(h, (id, n, b))| (h, id, n, b)).collect();
    t
}

/// Names of the truth fields that differ.
pub fn diff(a: &Truth, b: &Truth) -> Vec<String> {
    let (x, y) = (serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
    x.as_object().unwrap().iter().filter(|(k, v)| y[k.as_str()] != **v).map(|(k, _)| k.clone()).collect()
}
