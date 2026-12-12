//! "Why?" (ANU-135) on a store that exists, from the command line: the answer of `Store::why_traces` as JSON, its
//! counts checked by a slow reader of its own, and the clock for a quiet machine.
//!
//!   cargo build --release -p magpie-bench --example why
//!   why --store DIR --groups TSV [--top 5] [--max-runs 5000] [--time-ms 60000] [--compare auto|whole|beforeFailure]
//!       [--check] [--times N] [--no-text] [--threads N]
//!   why --store DIR --groups TSV --shuffles N [--seed S]     how many answers on random groups show a fact
//!
//! `TSV`: one line for each run, `<trace id> TAB A` or `B`. The store is opened read-only.
//! The answer holds words of the store: keep it on the screen. `--no-text` prints kinds, fields and counts only.
use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use magpiedb::internals::{plain_json, with_why_limits, WhyLimits};
use magpiedb::{Options, Span, Store, WhyAnswer, WhyCompare, WhyFact, WhyGroup, WhyKind, WhyPart, WhyQuery};
use serde_json::{json, Value};

type Res<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let number = |name: &str, or: usize| value(name).map_or(Ok(or), |v| v.parse());
    let (store, groups) = (value("--store").ok_or("--store DIR")?, value("--groups").ok_or("--groups TSV")?);
    let mut runs: BTreeMap<String, bool> = BTreeMap::new();
    for l in std::fs::read_to_string(&groups)?.lines() {
        let (id, g) = l.split_once('\t').ok_or("a line is: trace id, a tab, A or B")?;
        if !matches!(g, "A" | "B") || runs.insert(id.into(), g == "A").is_some() {
            return Err("a line is: trace id (once), a tab, A or B".into());
        }
    }
    let compare = match value("--compare").as_deref() {
        None | Some("auto") => WhyCompare::Auto,
        Some("whole") => WhyCompare::Whole,
        Some("beforeFailure") => WhyCompare::BeforeFailure,
        Some(_) => return Err("--compare is auto, whole or beforeFailure".into()),
    };
    let limits = WhyLimits { threads: number("--threads", 0)?, ..WhyLimits::DEFAULT };
    let (top, max_runs, ms) = (number("--top", 5)?, number("--max-runs", 5_000)?, number("--time-ms", 60_000)?);
    let question = |runs: &BTreeMap<String, bool>| {
        let group = |a: bool| WhyGroup { trace_ids: Some(runs.iter().filter(|r| *r.1 == a).map(|r| r.0.clone()).collect()), ..Default::default() };
        WhyQuery { a: group(true), b: Some(group(false)), compare, limit: Some(top), max_runs: Some(max_runs), time_limit_ms: Some(ms as u64) }
    };
    let st = Store::open(&store, Options { read_only: true, ..Default::default() })?;

    let shuffles = number("--shuffles", 0)?;
    if shuffles > 0 {
        let mut seed = number("--seed", 1)? as u64;
        let ids: Vec<String> = runs.keys().cloned().collect();
        let (n, mut wrong) = (ids.len(), 0);
        for k in 0..shuffles {
            // The sizes of the judge: half, few, most, very few.
            let size = [n / 2, n * 2 / 15, n * 13 / 15, n / 20][k % 4].max(1);
            let mut at: Vec<usize> = (0..n).collect();
            for i in 0..size {
                let j = i + (random(&mut seed) % (n - i) as u64) as usize;
                at.swap(i, j);
            }
            let a: HashSet<usize> = at[..size].iter().copied().collect();
            let runs = ids.iter().enumerate().map(|(i, id)| (id.clone(), a.contains(&i))).collect();
            let w = with_why_limits(limits, || st.why_traces(&question(&runs)))?;
            if !w.facts.is_empty() || !w.errors.is_empty() {
                wrong += 1;
                println!("{}", json!({"shuffle": k, "a": size, "facts": w.facts.iter().chain(&w.errors).map(|f| json!({"kind": f.kind, "a": f.a, "b": f.b})).collect::<Vec<_>>()}));
            }
        }
        println!("{}", json!({"shuffles": shuffles, "withAStory": wrong}));
        return Ok(());
    }

    let q = question(&runs);
    let times = number("--times", 0)?;
    if times > 0 {
        let mut took = Vec::new();
        let mut last = None;
        for _ in 0..times {
            let t = Instant::now();
            last = Some(with_why_limits(limits, || st.why_traces(&q))?);
            took.push((t.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0);
        }
        let w = last.unwrap();
        println!("{}", json!({"msFirst": took[0], "ms": took, "work": w.work, "runs": [w.a.read, w.b.read], "facts": w.facts.len()}));
        return Ok(());
    }
    let w = with_why_limits(limits, || st.why_traces(&q))?;
    let checked = if flag("--check") { Some(check(&st, &runs, &w)?) } else { None };
    let fact = |f: &WhyFact| {
        let part = |p: &WhyPart| {
            let field = p.tool.as_ref().map_or_else(|| p.field.clone(), |t| format!("{}:{t}", p.field));
            match flag("--no-text") {
                true => json!({"kind": p.kind, "field": p.field, "by": p.by, "words": p.words}),
                false => json!({"kind": p.kind, "field": field, "by": p.by, "value": p.text, "then": p.then, "times": p.times, "words": p.words}),
            }
        };
        let mut o = json!({"kind": f.kind, "parts": f.parts.iter().map(part).collect::<Vec<_>>(), "a": f.a, "b": f.b, "allRuns": f.all_runs, "inside": f.inside, "folded": f.folded});
        if !flag("--no-text") {
            o["fact"] = json!(f.fact);
            o["examples"] = json!(f.examples);
        }
        o
    };
    let out = json!({
        "errors": w.errors.iter().map(fact).collect::<Vec<_>>(),
        "facts": w.facts.iter().map(fact).collect::<Vec<_>>(),
        "nothingElse": w.nothing_else,
        "notLookedAt": w.not_looked_at,
        "notes": w.notes,
        "compared": w.compared,
        "sample": w.sample,
        "work": w.work,
        "checked": checked,
    });
    println!("{out}");
    Ok(())
}

fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Counts each fact of the answer again with whole runs of `get_trace` and words of its own. It shares no code with
/// the engine. Needs an answer on every run. Gives the number of facts; another count is an error.
fn check(st: &Store, runs: &BTreeMap<String, bool>, w: &WhyAnswer) -> Res<Value> {
    if w.a.read < w.a.runs || w.b.read < w.b.runs {
        return Err("--check needs an answer on every run: ask with a larger --max-runs".into());
    }
    let facts: Vec<(&WhyFact, bool)> = w.errors.iter().map(|f| (f, false)).chain(w.facts.iter().map(|f| (f, w.compared == WhyCompare::BeforeFailure))).collect();
    let mut got = vec![(0u64, 0u64); facts.len()];
    for (id, a) in runs {
        let run = st.get_trace(id)?;
        for ((f, cut), got) in facts.iter().zip(&mut got) {
            if f.parts.iter().all(|p| has(&run, *cut && *a, p)) {
                *(if *a { &mut got.0 } else { &mut got.1 }) += 1;
            } else if f.examples.iter().any(|e| e.trace_id == *id) {
                return Err(format!("an example of fact {:?} does not have it", f.kind).into());
            }
        }
    }
    for ((f, _), got) in facts.iter().zip(&got) {
        if (f.a.with, f.b.with) != *got {
            return Err(format!("the slow reader counts {got:?}, the answer says {:?} {:?} ({:?})", f.a, f.b, f.kind).into());
        }
    }
    Ok(json!(facts.len()))
}

/// Runs of letters and digits; a Chinese or Japanese character is a word of its own.
fn words(t: &str) -> Vec<String> {
    let one = |c: char| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F);
    let mut out = vec![String::new()];
    for c in t.chars() {
        if one(c) {
            out.extend([c.to_string(), String::new()]);
        } else if c.is_alphanumeric() {
            out.last_mut().expect("a word").push(c);
        } else if !out.last().expect("a word").is_empty() {
            out.push(String::new());
        }
    }
    out.retain(|w| !w.is_empty());
    out.iter().map(|w| w.to_lowercase()).collect()
}

fn tool(s: &Span) -> Option<String> {
    let named = s.attributes.as_ref().and_then(|a| a.get("gen_ai.tool.name")).and_then(Value::as_str).map(str::to_owned);
    named.or_else(|| matches!(s.kind.as_str(), "tool_call" | "tool" | "execute_tool").then(|| s.name.clone()))
}

fn label(s: &Span) -> String {
    tool(s).unwrap_or_else(|| if s.name.is_empty() { s.kind.clone() } else { s.name.clone() })
}

/// What a user surely wrote in an input: the text of the messages of the role user, or the plain input of a first
/// step that is no call of a tool or of a model and has no line of another role.
fn of_user(s: &Span) -> Vec<String> {
    let t = s.input.trim_start();
    if t.starts_with('[') || t.starts_with('{') {
        let Ok(v) = plain_json(&s.input) else { return Vec::new() };
        let list = v.as_array().or_else(|| v["messages"].as_array()).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for m in list.iter().filter(|m| m["role"] == "user") {
            for body in [&m["content"], &m["parts"]] {
                out.extend(body.as_str().map(str::to_owned));
                for part in body.as_array().into_iter().flatten() {
                    let text = part["text"].as_str().or(part["content"].as_str());
                    out.extend(part.as_str().or(text.filter(|_| part.get("type").is_none_or(|t| t == "text"))).map(str::to_owned));
                }
            }
        }
        return out;
    }
    let says = |l: &str, roles: &[&str]| roles.iter().any(|r| l.strip_prefix(r).is_some_and(|l| l.starts_with(": ")));
    let user = says(t, &["user"]);
    let lines = || s.input.split('\n').enumerate().filter(|(i, _)| *i > 0 || !user).map(|l| l.1);
    let other = lines().any(|l| says(l, &["system", "developer", "assistant", "tool", "function", "model", "ai", "user"]));
    let call = s.model.is_some() || ["model_generation", "chat", "text_completion", "generate_content", "llm"].contains(&s.kind.as_str());
    if s.parent_span_id.is_some() || tool(s).is_some() || other || (call && !user) { Vec::new() } else { vec![s.input.clone()] }
}

fn has(run: &[Span], cut: bool, p: &WhyPart) -> bool {
    let first = run.iter().filter(|s| s.has_error()).min_by_key(|s| (s.ended_at.unwrap_or(s.started_at), s.started_at));
    let kept: Vec<(&Span, bool)> = match first.filter(|_| cut) {
        None => run.iter().map(|s| (s, true)).collect(),
        Some(f) => run.iter().filter(|s| s.started_at <= f.started_at).map(|s| (s, !s.has_error() && s.ended_at.is_some_and(|e| e <= f.started_at))).collect(),
    };
    let path = |v: &Value, path: &str| v.get(path).cloned().or_else(|| path.split('.').try_fold(v, |v, k| v.get(k)).cloned()).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
    let attribute = |s: &Span| path(s.attributes.as_ref()?, p.field.strip_prefix("attributes.")?);
    match p.kind {
        WhyKind::Word | WhyKind::Phrase => {
            let want = words(&p.text);
            let in_it = |t: &str| words(t).windows(want.len()).any(|w| w == want);
            match p.field.as_str() {
                "error" => run.iter().any(|s| s.error.as_deref().is_some_and(in_it)),
                "input" if p.by.is_some() => kept.iter().any(|k| of_user(k.0).iter().any(|t| in_it(t))),
                "input" => kept.iter().any(|k| in_it(&k.0.input)),
                "output" => kept.iter().any(|k| k.1 && in_it(&k.0.output)),
                "toolResult" => kept.iter().any(|k| k.1 && tool(k.0) == p.tool && in_it(&k.0.output)),
                _ => kept.iter().any(|k| attribute(k.0).is_some_and(|t| in_it(&t))),
            }
        }
        WhyKind::Value => kept.iter().any(|(s, _)| match p.field.as_str() {
            "name" => s.name == p.text,
            "kind" => s.kind == p.text,
            "model" => s.model.as_ref() == Some(&p.text),
            "userId" => s.user_id.as_ref() == Some(&p.text),
            "service" => s.service.as_ref() == Some(&p.text),
            "environment" => s.environment.as_ref() == Some(&p.text),
            "tag" => s.tags.contains(&p.text),
            "tool" => tool(s).as_ref() == Some(&p.text),
            _ => attribute(s).as_ref() == Some(&p.text),
        }),
        WhyKind::FailedStep => first.is_some_and(|s| label(s) == p.text),
        WhyKind::Order => kept.iter().any(|x| label(x.0) == p.text && kept.iter().any(|y| y.0.started_at > x.0.started_at && Some(label(y.0)) == p.then)),
        WhyKind::Repeat => p.times.is_some_and(|t| kept.iter().filter(|s| label(s.0) == p.text).count() >= t as usize),
        WhyKind::More => {
            let total = match p.field.as_str() {
                "tokens" => kept.iter().map(|(s, out)| s.input_tokens + if *out { s.output_tokens } else { 0 }).sum::<u64>(),
                _ => {
                    let from = kept.iter().map(|k| k.0.started_at).min().unwrap_or(0);
                    let to = kept.iter().map(|(s, out)| if *out { s.ended_at.unwrap_or(s.started_at).max(s.started_at) } else { s.started_at }).max().unwrap_or(0);
                    (to - from) as u64
                }
            };
            p.text.parse().is_ok_and(|than: u64| total > than)
        }
        WhyKind::Together => false,
    }
}
