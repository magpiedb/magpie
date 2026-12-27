//! Not a test: what one text search costs on a store that exists, in INSTRUCTIONS and in the counts of the engine
//! (F213). Run it on two stores of the same data, one loaded with pieces off and one with pieces on: the number of
//! each case (a count, the length of a list) must be equal, and the instructions say what pieces cost. It compares no
//! rows: the tests of the engine do. No time is measured. Never a text of the data: a case goes
//! out as its name, a hash of its filter and its counts.
//!
//! `COST_STORE=<store> COST_DATA=<data/<set>> [COST_CASES="a;b"] [COST_OUT=<file.jsonl>] [COST_SIDE=<label>] [COST_LOOP=<seconds>]
//!  cargo test --release -p magpiedb --test text_cost -- --ignored --nocapture`
//!
//! The needles come from `truth.json` of the data set (and `truth-extra.json` when it is there): the same ones as
//! `bench/magpie` (Q3: the phrase, Q8: the common word with a kind and a time range, Q12: `contains`). One number for a
//! case: the instructions of the whole process for `n` warm calls, divided by `n` (n until 200 million instructions),
//! the middle of three rounds.

use std::hash::{Hash, Hasher};

use magpiedb::*;
use serde_json::{json, Value};

/// The instructions that this process ran (macOS; 0 elsewhere: the tool then gives the counts only).
fn instructions() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
        if rc == 0 {
            return info.ri_instructions;
        }
    }
    0
}

/// One case: a call of the store that gives a number (a count, or a count and the rows of a list).
type Call = Box<dyn Fn(&Store) -> u64>;

fn count(f: Filter) -> Call {
    Box::new(move |s| s.count(&f).unwrap())
}

/// The count and the 50 newest, two calls (Q12 of the bench).
fn count_and_newest(f: Filter) -> Call {
    Box::new(move |s| s.count(&f).unwrap() * 1_000 + s.search(&f, Sort::Newest, 50).unwrap().len() as u64)
}

fn newest(f: Filter) -> Call {
    Box::new(move |s| s.search(&f, Sort::Newest, 50).unwrap().len() as u64)
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// The cases of a data set, each with the JSON of its filter (hashed, never printed).
fn cases(store: &Store, data: &std::path::Path) -> Vec<(&'static str, String, Call)> {
    let truth: Value = serde_json::from_slice(&std::fs::read(data.join("truth.json")).unwrap()).unwrap();
    let extra: Option<Value> = std::fs::read(data.join("truth-extra.json")).ok().map(|b| serde_json::from_slice(&b).unwrap());
    let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
    let (common, phrase, decoy, rare) = (needle("COMMON"), needle("PHRASE"), needle("DECOY"), needle("RARE"));
    let from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    let user = truth["params"]["Q5_USER"].as_str().unwrap().to_string();
    // Q12's string when the data set has one, else the middle of the common word.
    let sub = match &extra {
        Some(e) => e["params"]["SUBSTRING"].as_str().unwrap().to_string(),
        None => {
            let c: Vec<char> = common.chars().collect();
            c[1.min(c.len() - 1)..(c.len() - 1).max(2).min(c.len())].iter().collect()
        }
    };
    // A phrase with its first and last letter off: a `contains` of several pieces; with the last off: a `prefix`.
    let chars: Vec<char> = phrase.chars().collect();
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    let start: String = chars[..chars.len() - 1].iter().collect();
    let short: String = common.chars().take(4).collect();
    // A word of an error of the store, for `errorText`.
    let failed = store.search(&Filter { has_error: Some(true), ..Default::default() }, Sort::Newest, 1).unwrap();
    let error = failed.first().and_then(|h| store.get_span(&h.trace_id, &h.span_id).unwrap()).and_then(|s| s.error).and_then(|e| e.split_whitespace().next().map(str::to_string));
    let kind = Some("tool_call".to_string());
    let mut out: Vec<(&'static str, Filter, fn(Filter) -> Call)> = vec![
        ("q1 rare word", text(Text::words(&rare)), count),
        ("common word", text(Text::words(&common)), count),
        ("q3 phrase", text(Text::phrase(&phrase)), count),
        ("q3 phrase, newest 50", text(Text::phrase(&phrase)), newest),
        ("q8 common word, kind, from", Filter { kind: kind.clone(), from: Some(from), ..text(Text::words(&common)) }, count),
        ("q12 contains of one piece, count and newest 50", text(Text::contains(&sub)), count_and_newest),
        ("contains of one piece", text(Text::contains(&sub)), count),
        ("prefix of one piece", text(Text::prefix(&short)), count),
        ("contains of several pieces", text(Text::contains(&inner)), count),
        ("prefix of several pieces", text(Text::prefix(&start)), count),
        ("phrase, from", Filter { from: Some(from), ..text(Text::phrase(&phrase)) }, count),
        ("phrase, kind", Filter { kind: kind.clone(), ..text(Text::phrase(&phrase)) }, count),
        ("phrase, user", Filter { user_id: Some(user.clone()), ..text(Text::phrase(&phrase)) }, count),
        ("contains, from", Filter { from: Some(from), ..text(Text::contains(&sub)) }, count),
        ("contains, kind", Filter { kind: kind.clone(), ..text(Text::contains(&sub)) }, count),
        ("contains, user", Filter { user_id: Some(user.clone()), ..text(Text::contains(&sub)) }, count),
        ("phrase nested in an and, kind", Filter { kind: kind.clone(), and: vec![text(Text::phrase(&phrase))], ..Default::default() }, count),
        ("or of two phrases", Filter { or: Some(vec![text(Text::phrase(&phrase)), text(Text::phrase(&decoy))]), ..Default::default() }, count),
        ("word and phrase", text(Text::words(format!("{common} {}", phrase.replace(' ', "-")))), count),
        ("not a phrase, kind", Filter { kind, not: Some(Box::new(text(Text::phrase(&phrase)))), ..Default::default() }, count),
    ];
    if let Some(e) = error {
        out.push(("errorText word", Filter { error_text: Some(Text::words(&e)), ..Default::default() }, count));
        out.push(("errorText contains", Filter { error_text: Some(Text::contains(&e)), ..Default::default() }, count));
    }
    let mut out: Vec<(&'static str, String, Call)> = out.into_iter().map(|(name, f, way)| (name, serde_json::to_string(&f).unwrap(), way(f))).collect();
    // A phrase in a span of a trace, next to a score of the trace (`find_traces`): the data sets with scores.
    if let Some(e) = &extra {
        let q = TraceQuery {
            any_span: vec![text(Text::phrase(&phrase))],
            any_score: vec![ScoreFilter { name: e["params"]["SCORE"].as_str().unwrap().into(), max: e["params"]["SCORE_BELOW"].as_f64(), ..Default::default() }],
            limit: 50,
            ..Default::default()
        };
        let key = serde_json::to_string(&q).unwrap();
        out.push(("traces with the phrase and a score", key, Box::new(move |s| s.find_traces(&q).unwrap().count)));
    }
    out
}

fn hash(s: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish())
}

#[test]
#[ignore]
fn cost() {
    let (Some(dir), Some(data)) = (std::env::var_os("COST_STORE"), std::env::var_os("COST_DATA")) else {
        println!("text_cost: set COST_STORE and COST_DATA");
        return;
    };
    let only: Option<Vec<String>> = std::env::var("COST_CASES").ok().map(|c| c.split(';').map(str::to_string).collect());
    let side = std::env::var("COST_SIDE").unwrap_or_default();
    let store = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
    let segs = store.segments().unwrap();
    let spans: Vec<_> = segs.iter().filter(|s| s.index == "spans").collect();
    let (segments, deleted) = (spans.len(), spans.iter().map(|s| s.deleted_docs as u64).sum::<u64>());
    let mut lines = Vec::new();
    for (name, key, call) in cases(&store, std::path::Path::new(&data)) {
        if only.as_ref().is_some_and(|o| !o.iter().any(|x| x == name)) {
            continue;
        }
        let answer = call(&store);
        // COST_LOOP=<seconds>: the case runs again and again for that long, for a profiler (`sample <pid>`).
        if let Some(secs) = std::env::var("COST_LOOP").ok().and_then(|v| v.parse::<u64>().ok()) {
            println!("text_cost: pid {} loops {name} for {secs} s", std::process::id());
            let t0 = std::time::Instant::now();
            while t0.elapsed().as_secs() < secs {
                (0..64).for_each(|_| assert_eq!(call(&store), answer));
            }
            continue;
        }
        assert_eq!(call(&store), answer, "{name}: the answer changed");
        // The counts of ONE warm call.
        let before = (testing::fast_counts(&store), testing::word_counts(&store), testing::scan_read(&store), testing::owner_counts(&store));
        testing::walks(&store);
        assert_eq!(call(&store), answer);
        let walks = testing::walks(&store);
        let after = (testing::fast_counts(&store), testing::word_counts(&store), testing::scan_read(&store), testing::owner_counts(&store));
        let named = |names: &[&str], a: &[u64], b: &[u64]| -> Value {
            Value::Object(names.iter().zip(a.iter().zip(b)).filter(|(_, (a, b))| b > a).map(|(n, (a, b))| (n.to_string(), json!(b - a))).collect())
        };
        // The instructions of one warm call: the middle of three rounds.
        let mut rounds = Vec::new();
        for _ in 0..3 {
            let mut n = 1u64;
            rounds.push(loop {
                let t0 = instructions();
                (0..n).for_each(|_| assert_eq!(call(&store), answer));
                let used = instructions() - t0;
                if used >= 200_000_000 || n >= 1 << 16 || t0 == 0 {
                    break used / n;
                }
                n = (n * (200_000_000 / used.max(1) + 1).clamp(2, 16)).min(1 << 16);
            });
        }
        rounds.sort_unstable();
        let line = json!({
            "side": side, "case": name, "filter": hash(&key), "answer": answer, "segments": segments, "deleted": deleted,
            "instructions": rounds[1], "rounds": rounds,
            "fast": named(&testing::FAST_NAMES, &before.0, &after.0),
            "words": named(&testing::WORD_NAMES, &before.1, &after.1),
            "walks": named(&testing::WALK_NAMES, &[0; testing::WALK_COUNT], &walks),
            "scan_read": [after.2[0] - before.2[0], after.2[1] - before.2[1]],
            "owner_docs_read": after.3[3] - before.3[3],
        });
        println!("{line}");
        lines.push(line.to_string());
    }
    if let Some(out) = std::env::var_os("COST_OUT") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out).unwrap();
        lines.iter().for_each(|l| writeln!(f, "{l}").unwrap());
    }
}
