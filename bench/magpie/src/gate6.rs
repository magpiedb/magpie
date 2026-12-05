//! Gate 6 cases (bench/gate6/run.py; docs/gate6/acceptance.md): the search kinds of gates 4 and 5, the public reads,
//! a fixed upsert workload and the reader states, each timed per call and each answer checked against an oracle
//! outside its timer. Public API only, plus the counters and the threaded count of `magpiedb::testing` (hidden from
//! the docs; they count and change nothing).
//!
//!   magpie-bench g6-cases   <data dir> <cases.json> [--seed 1] [--per-kind 8]
//!   magpie-bench g6-kinds   <store> <variant> <cases.json> <out.json> [--repeats 7] [--round 0] [--threads 4] [--kinds a,b] [--oracle <kinds.json>]
//!   magpie-bench g6-reads   <store> <variant> <cases.json> <out.json> [--repeats 7] [--export-repeats 1 (0: no export)] [--oracle <reads.json>]
//!   magpie-bench g6-upserts <new store> <variant> <out.json> [--traces 2000] [--children 6] [--stream 2000] [--seed 1]
//!   magpie-bench g6-readers <store copy> <variant> <cases.json> <out.json> [--repeats 7] [--callers 4] [--oracle <kinds.json>]
//!
//! PRIVATE: cases.json holds words, phrases and ids taken from the data (real text for the real-* sets). It stays
//! in the run's scratch folder. The out files hold case ids, kinds, sha256 of the case text and of each answer,
//! counts and times only: never a word of the data (AGENTS.md "Cross-area facts").
//!
//! Exit 1 when an answer differs from the oracle or between two runs of one call, or a call fails where its oracle
//! did not (an error is an answer too: its sha256 and length). The out file is written first, with `status`.
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Instant;

use magpiedb::{ExportQuery, Filter, Options, SearchQuery, Sort, Span, Store, Text, TraceQuery};
use serde::Deserialize;
use serde_json::{json, Value};

type R<T> = magpiedb::Result<T>;

fn sha(b: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, b).as_ref().iter().map(|x| format!("{x:02x}")).collect()
}
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
fn flag<'a>(a: &'a [String], name: &str) -> Option<&'a str> {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).map(String::as_str)
}
fn num(a: &[String], name: &str, default: u64) -> u64 {
    flag(a, name).map(|v| v.parse().unwrap_or_else(|_| panic!("{name}: a number, not {v:?}"))).unwrap_or(default)
}
fn read_json(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}
/// An error as an answer: a fixed code, the sha256 and the length of its text (the text can quote the data: stderr only).
fn err_answer(e: impl std::fmt::Display) -> Value {
    let t = e.to_string();
    eprintln!("g6: a call failed: {t}");
    json!({"error_sha256": sha(t.as_bytes()), "error_len": t.len()})
}
/// The answer of rows: their count, the sha256 of their JSON, whether a next page exists.
fn rows_answer<T: serde::Serialize>(rows: &[T], more: bool) -> Value {
    json!({"rows": rows.len(), "rows_sha256": sha(&serde_json::to_vec(rows).unwrap()), "next_page": more})
}

fn arg(a: &[String], i: usize) -> &Path {
    Path::new(a.get(i).unwrap_or_else(|| panic!("{}: argument {i} missing (see bench/magpie/src/gate6.rs)", a[0])))
}

pub fn main(a: &[String], opts: impl Fn(&str, bool) -> Options) -> R<()> {
    let p = |i: usize| arg(a, i);
    match a[0].as_str() {
        "g6-cases" => cases(p(1), p(2), num(a, "--seed", 1), num(a, "--per-kind", 8) as usize),
        "g6-kinds" => kinds(p(1), &a[2], p(3), p(4), a, &opts),
        "g6-reads" => reads(p(1), &a[2], p(3), p(4), a, &opts),
        "g6-upserts" => upserts(p(1), &a[2], p(3), a, &opts),
        "g6-readers" => readers(p(1), &a[2], p(3), p(4), a, &opts),
        c => panic!("unknown command {c}"),
    }
}

// ---------- cases ----------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    trace_id: String,
    #[serde(default)]
    user_id: Option<String>,
    span_id: String,
    #[serde(default)]
    span_type: Option<String>,
    started_at: i64,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    input: String,
    #[serde(default)]
    output: String,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Words of a text: runs of letters and digits (an approximation of the store's tokenizer, only to pick query
/// strings; the oracle decides each answer, never this split).
fn words_of(t: &str) -> Vec<&str> {
    t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && w.len() <= 40).collect()
}

/// The kinds of gates 4 and 5 (docs/gate6/acceptance.md, workload W-KINDS). Each case: a filter; its text is private.
const KINDS: [&str; 17] = [
    "word", "word_common", "word_miss", "phrase_short", "phrase_long", "phrase_trace", "phrase_user", "phrase_hour", "phrase_session",
    "contains_one", "contains_multi", "prefix_short", "prefix_long", "and_kind", "or_words", "not_kind", "phrase_miss",
];

fn cases(data: &Path, out: &Path, seed: u64, per_kind: usize) -> R<()> {
    // One pass: spans per trace, a seeded sample of spans with long text (reservoir), the word counts of the sample.
    let mut per_trace: HashMap<String, (u64, Vec<String>)> = HashMap::new();
    let mut sample: Vec<Line> = Vec::new();
    let want = (per_kind * 4).max(16);
    let (mut rng, mut seen_long, mut lines, mut with_session) = (Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1), 0u64, 0u64, 0u64);
    for line in BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?).lines() {
        let l: Line = serde_json::from_str(&line?).expect("bad span line");
        lines += 1;
        with_session += l.session_id.is_some() as u64;
        let e = per_trace.entry(l.trace_id.clone()).or_default();
        e.0 += 1;
        if e.1.len() < 3 {
            e.1.push(l.span_id.clone());
        }
        // at least 40 words: counted lazily (the big data sets have texts of megabytes)
        let some_words = |t: &str| t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(40).count();
        if l.input.len() + l.output.len() >= 1024 && some_words(&l.input) + some_words(&l.output) >= 40 {
            seen_long += 1;
            if sample.len() < want {
                sample.push(l);
            } else {
                let j = (rng.next() % seen_long) as usize;
                if j < want {
                    sample[j] = l;
                }
            }
        }
    }
    sample.sort_by(|a, b| (&a.trace_id, &a.span_id).cmp(&(&b.trace_id, &b.span_id)));
    let mut freq: HashMap<String, u64> = HashMap::new();
    for s in &sample {
        for w in words_of(&s.input).into_iter().chain(words_of(&s.output)) {
            if w.len() >= 3 {
                *freq.entry(w.to_lowercase()).or_default() += 1;
            }
        }
    }
    let mut common: Vec<(&String, &u64)> = freq.iter().collect();
    common.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let mut out_cases: Vec<Value> = Vec::new();
    let mut add = |kind: &str, k: usize, filter: Filter| {
        let f = serde_json::to_value(&filter).unwrap();
        out_cases.push(json!({"id": format!("{kind}-{k}"), "kind": kind, "filter": f, "text_sha256": sha(f.to_string().as_bytes())}));
    };
    for k in 0..per_kind.min(sample.len()) {
        let s = &sample[(k * 7 + 3) % sample.len()];
        let text = if words_of(&s.input).len() >= words_of(&s.output).len() { &s.input } else { &s.output };
        let w = words_of(text);
        let n = w.len();
        let at = |i: usize| -> String { w[(i % n.max(1)).min(n.saturating_sub(1))].to_string() };
        let mid = n / 2 + rng.below(n / 4 + 1);
        let pick = |from: usize, min: usize| -> String { (0..n).map(|d| at(from + d)).find(|x| x.chars().count() >= min).unwrap_or_else(|| at(from)) };
        let phrase = |from: usize, len: usize| -> String { (0..len).map(|d| at(from + d)).collect::<Vec<_>>().join(" ") };
        let txt = |t: Text| Filter { text: Some(t), ..Default::default() };
        let one = pick(mid, 4);
        add("word", k, txt(Text::words(&one)));
        if let Some((c, _)) = common.get(k) {
            add("word_common", k, txt(Text::words(c.as_str())));
        }
        add("word_miss", k, txt(Text::words(format!("zqxv{:x}j", rng.next() % 0xfffff))));
        let short = phrase(mid, 3);
        add("phrase_short", k, txt(Text::phrase(&short)));
        add("phrase_long", k, txt(Text::phrase(phrase(mid.saturating_sub(6), 12))));
        add("phrase_trace", k, Filter { trace_id: Some(s.trace_id.clone()), ..txt(Text::phrase(&short)) });
        if let Some(u) = &s.user_id {
            add("phrase_user", k, Filter { user_id: Some(u.clone()), ..txt(Text::phrase(&short)) });
        }
        let hour = s.started_at.div_euclid(3_600_000) * 3_600_000;
        add("phrase_hour", k, Filter { from: Some(hour), to: Some(hour + 3_600_000), ..txt(Text::phrase(&short)) });
        if let Some(sess) = &s.session_id {
            add("phrase_session", k, Filter { session_id: Some(sess.clone()), ..txt(Text::phrase(&short)) });
        }
        let long = pick(mid + 1, 8);
        let lc: Vec<char> = long.chars().collect();
        if lc.len() >= 8 {
            add("contains_one", k, txt(Text::contains(lc[2..6].iter().collect::<String>())));
        }
        let (w1, w2, w3): (Vec<char>, String, Vec<char>) = (at(mid + 2).chars().collect(), at(mid + 3), at(mid + 4).chars().collect());
        let end = w1[w1.len().saturating_sub(3)..].iter().collect::<String>();
        let start = w3[..w3.len().min(3)].iter().collect::<String>();
        add("contains_multi", k, txt(Text::contains(format!("{end} {w2} {start}"))));
        let pw: Vec<char> = pick(mid + 5, 6).chars().collect();
        add("prefix_short", k, txt(Text::prefix(pw[..pw.len().min(3)].iter().collect::<String>())));
        add("prefix_long", k, txt(Text::prefix(format!("{} {} {}", at(mid + 6), at(mid + 7), at(mid + 8).chars().take(3).collect::<String>()))));
        if let Some(kind) = &s.span_type {
            add("and_kind", k, Filter { kind: Some(kind.clone()), ..txt(Text::words(&one)) });
            add("not_kind", k, Filter { not: Some(Box::new(Filter { kind: Some(kind.clone()), ..Default::default() })), ..txt(Text::words(&one)) });
        }
        add("or_words", k, Filter { or: Some(vec![txt(Text::words(&one)), txt(Text::words(pick(mid + 9, 4)))]), ..Default::default() });
        add("phrase_miss", k, txt(Text::phrase(format!("{short} zqxv{:x}j", rng.next() % 0xfffff))));
    }
    // The traces of the reads (D): the smallest, the typical (median span count) and the largest trace.
    let mut sizes: Vec<(&String, &(u64, Vec<String>))> = per_trace.iter().collect();
    sizes.sort_by(|a, b| a.1 .0.cmp(&b.1 .0).then(a.0.cmp(b.0)));
    let pick_trace = |i: usize| sizes.get(i).map(|(t, (n, spans))| json!({"trace_id": t, "spans": n, "span_ids": spans}));
    let traces = json!({"tiny": pick_trace(0), "typical": pick_trace(sizes.len() / 2), "largest": pick_trace(sizes.len().saturating_sub(1))});
    let by_kind: BTreeMap<&str, usize> = KINDS.iter().map(|k| (*k, out_cases.iter().filter(|c| c["kind"] == *k).count())).collect();
    let v = json!({"schema": "g6-cases/1", "private": "holds text of the data: keep in the run's scratch folder, never in results/",
        "seed": seed, "per_kind": per_kind, "spans_in_data": lines, "long_spans_in_data": seen_long, "spans_with_a_session": with_session,
        "cases_per_kind": by_kind, "cases": out_cases, "traces": traces});
    fs::write(out, serde_json::to_string_pretty(&v).unwrap())?;
    println!("{}", json!({"cases": v["cases"].as_array().unwrap().len(), "cases_per_kind": by_kind, "spans_in_data": lines, "spans_with_a_session": with_session}));
    Ok(())
}

// ---------- shared: time, check, compare ----------

/// One call: `runs` runs (the first in this process is `cold`), each timed alone, each answer computed after its
/// clock stopped. Every run must give the same answer.
fn timed(runs: usize, mut call: impl FnMut() -> Value) -> (Vec<f64>, Value, bool) {
    let (mut times, mut first, mut same) = (Vec::with_capacity(runs), None::<Value>, true);
    for _ in 0..runs {
        let t = Instant::now();
        let answer = call(); // the call builds its answer value inside; see each caller: the hash is after `t`
        times.push(ms(t));
        match &first {
            None => first = Some(answer),
            Some(f) => same &= *f == answer,
        }
    }
    (times, first.unwrap_or(Value::Null), same)
}

/// A call whose clock stops BEFORE its answer is hashed: `call` returns the raw result, `answer` turns it into a
/// value outside the clock.
fn timed2<T>(runs: usize, mut call: impl FnMut() -> T, answer: impl Fn(T) -> Value) -> (Vec<f64>, Value, bool) {
    let mut out = Vec::with_capacity(runs);
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t = Instant::now();
        let r = call();
        times.push(ms(t));
        out.push(answer(r));
    }
    let same = out.windows(2).all(|w| w[0] == w[1]);
    (times, out.into_iter().next().unwrap_or(Value::Null), same)
}

fn oracle_map(a: &[String]) -> Option<HashMap<String, Value>> {
    let o = read_json(Path::new(flag(a, "--oracle")?));
    Some(o["results"].as_array().into_iter().flatten().map(|r| (r["key"].as_str().unwrap().to_string(), r["answer"].clone())).collect())
}

/// Writes the out file with its status, then exits 1 on any failed check.
fn finish(out: &Path, mut v: Value) -> R<()> {
    let rs = v["results"].as_array().cloned().unwrap_or_default();
    let bad: Vec<String> = rs.iter().filter(|r| r["ok"] != true).map(|r| r["key"].as_str().unwrap_or("?").to_string()).collect();
    v["status"] = if bad.is_empty() { "ok".into() } else { "fail".into() };
    v["failed"] = json!(bad);
    v["pieces_default_build"] = magpiedb::testing::PIECES_DEFAULT.into();
    fs::write(out, serde_json::to_string_pretty(&v).unwrap())?;
    println!("{}", json!({"out": out, "status": v["status"], "results": rs.len(), "failed": bad.len()}));
    if !bad.is_empty() {
        eprintln!("g6: {} call(s) gave a wrong or unstable answer: {:?}", bad.len(), &bad[..bad.len().min(10)]);
        std::process::exit(1);
    }
    Ok(())
}

fn record(key: String, kind: &str, times: Vec<f64>, answer: Value, same: bool, oracle: &Option<HashMap<String, Value>>) -> Value {
    let want = oracle.as_ref().map(|o| o.get(&key).cloned().unwrap_or(Value::Null));
    let ok = same && want.as_ref().is_none_or(|w| *w == answer);
    let why = if !same { "UNSTABLE" } else if !ok { if want == Some(Value::Null) { "NOT_IN_ORACLE" } else { "ORACLE_MISMATCH" } } else { "OK" };
    json!({"key": key, "kind": kind, "cold_ms": times.first(), "warm_ms": times.get(1..).unwrap_or(&[]), "answer": answer, "ok": ok, "code": why,
        "checked_against": if oracle.is_some() { "oracle" } else { "none (this file is an oracle)" }})
}

fn load_cases(p: &Path) -> (Value, Vec<(String, String, Filter)>) {
    let c = read_json(p);
    let list = c["cases"].as_array().expect("cases").iter().map(|x| {
        (x["id"].as_str().unwrap().to_string(), x["kind"].as_str().unwrap().to_string(), serde_json::from_value::<Filter>(x["filter"].clone()).expect("a case filter"))
    }).collect();
    (c, list)
}

fn file_sha(p: &Path) -> String {
    sha(&fs::read(p).unwrap_or_default())
}

// ---------- kinds (rows A, C) ----------

fn kinds(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, round, threads) = (num(a, "--repeats", 7) as usize, num(a, "--round", 0) as usize, num(a, "--threads", 4) as usize);
    let oracle = oracle_map(a);
    let (_, mut list) = load_cases(cases_p);
    if let Some(only) = flag(a, "--kinds") {
        let only: Vec<&str> = only.split(',').collect();
        list.retain(|c| only.contains(&c.1.as_str()));
    }
    let t = Instant::now();
    let st = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    // A deterministic order that moves with the round, so no case is always first (warmth).
    if !list.is_empty() {
        let k = (round * 7919) % list.len();
        list.rotate_left(k);
    }
    let mut results = Vec::new();
    // The work of a call over all its runs, counted: the reads of the scan search (the way out of the fast search)
    // and the counts of the fast search by name (`testing::FAST_NAMES`: answered, fell back, direct path, fuel, room).
    // Counts, not times; read outside the clock.
    let scan = |st: &Store| (magpiedb::testing::scan_read(st), magpiedb::testing::fast_counts(st));
    type Work = ([u64; 3], [u64; magpiedb::testing::FAST_COUNT]);
    let with_scan = |mut r: Value, before: Work, after: Work| {
        r["scan_read_delta_all_runs"] = json!((0..3).map(|i| after.0[i] - before.0[i]).collect::<Vec<u64>>());
        r["fast_delta_all_runs"] = magpiedb::testing::FAST_NAMES.iter().enumerate().filter(|(i, _)| after.1[*i] != before.1[*i])
            .map(|(i, n)| (n.to_string(), json!(after.1[i] - before.1[i]))).collect::<serde_json::Map<String, Value>>().into();
        r
    };
    for (id, kind, f) in &list {
        let s0 = scan(&st);
        let (times, ans, same) = timed2(1 + repeats, || st.count(f), |r| r.map_or_else(err_answer, |n| json!({"count": n})));
        results.push(with_scan(record(format!("{id}/count"), kind, times, ans, same, &oracle), s0, scan(&st)));
        let q = SearchQuery { filter: f.clone(), sort: Sort::Newest, limit: 50, cursor: None, preview_chars: None };
        let s0 = scan(&st);
        let (times, ans, same) = timed2(1 + repeats, || st.search_query(&q), |r| r.map_or_else(err_answer, |l| rows_answer(&l.spans, l.next_cursor.is_some())));
        results.push(with_scan(record(format!("{id}/newest50"), kind, times, ans, same, &oracle), s0, scan(&st)));
        let s0 = scan(&st);
        let (times, ans, same) = timed2(1 + repeats, || magpiedb::testing::count_on_threads(&st, f, threads), |r| r.map_or_else(err_answer, |n| json!({"count": n})));
        results.push(with_scan(record(format!("{id}/threaded_count"), kind, times, ans, same, &oracle), s0, scan(&st)));
    }
    finish(out, json!({"schema": "g6-kinds/1", "variant": variant, "pieces": opts(variant, false).pieces, "round": round, "repeats": repeats,
        "threads_of_threaded_count": threads, "open_ms": open_ms, "cases_sha256": file_sha(cases_p), "order_rotation": round,
        "modes": "count = Store::count; newest50 = Store::search_query newest, limit 50, no preview; threaded_count = testing::count_on_threads (a pool of `threads` per call, made inside the clock)",
        "timing": "cold_ms = first run of the call in this process (other calls ran before it in the round); warm_ms = the next `repeats` runs; the answer is hashed after the clock stops",
        "reader_state_bytes_at_the_end": magpiedb::testing::state_used(&st),
        "results": results}))
}

// ---------- reads (row D) ----------

fn reads(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, export_repeats) = (num(a, "--repeats", 7) as usize, num(a, "--export-repeats", 1) as usize);
    let oracle = oracle_map(a);
    let (c, list) = load_cases(cases_p);
    let t = Instant::now();
    let st = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    let mut results = Vec::new();
    for class in ["tiny", "typical", "largest"] {
        let tr = &c["traces"][class];
        let Some(tid) = tr["trace_id"].as_str() else { continue };
        let (times, ans, same) = timed2(1 + repeats, || st.get_trace(tid), |r| r.map_or_else(err_answer, |s| rows_answer(&s, false)));
        results.push(record(format!("get_trace/{class}"), "get_trace", times, ans, same, &oracle));
        for (k, sid) in tr["span_ids"].as_array().into_iter().flatten().enumerate() {
            let sid = sid.as_str().unwrap();
            let (times, ans, same) = timed2(1 + repeats, || st.get_span(tid, sid), |r| r.map_or_else(err_answer, |s| rows_answer(&s.into_iter().collect::<Vec<Span>>(), false)));
            results.push(record(format!("get_span/{class}/{k}"), "get_span", times, ans, same, &oracle));
        }
    }
    // Pages of 50 with previews: every span, and the first text case; 200 and 7 characters (UTF-8 boundaries).
    let text_case = list.iter().find(|x| x.1 == "phrase_short").map(|x| x.2.clone());
    for (name, f) in [("all", Some(Filter::default())), ("text", text_case)] {
        let Some(f) = f else { continue };
        for chars in [200usize, 7] {
            let q = SearchQuery { filter: f.clone(), sort: Sort::Newest, limit: 50, cursor: None, preview_chars: Some(chars) };
            let (times, ans, same) = timed2(1 + repeats, || st.search_query(&q), |r| r.map_or_else(err_answer, |l| rows_answer(&l.spans, l.next_cursor.is_some())));
            results.push(record(format!("page50_previews/{name}/{chars}"), "page50_previews", times, ans, same, &oracle));
        }
    }
    let tq = TraceQuery { limit: 50, preview_chars: Some(200), ..Default::default() };
    let (times, ans, same) = timed2(1 + repeats, || st.find_traces(&tq), |r| r.map_or_else(err_answer, |l| json!({"count": l.count, "page": rows_answer(&l.traces, l.next_cursor.is_some())})));
    results.push(record("trace_page50_previews".into(), "trace_page50_previews", times, ans, same, &oracle));
    // The complete export: every chunk read and hashed as it comes (the hash is inside the clock here: the export is
    // a stream, and holding it to hash later would change its memory). The same hash work on both sides.
    if export_repeats > 0 {
    let (times, ans, same) = timed(export_repeats, || {
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let (mut bytes, mut lines) = (0u64, 0u64);
        let r = (|| -> R<()> {
            for chunk in st.export(&ExportQuery::default())? {
                let chunk = chunk?;
                bytes += chunk.len() as u64;
                lines += chunk.matches('\n').count() as u64;
                ctx.update(chunk.as_bytes());
            }
            Ok(())
        })();
        match r {
            Ok(()) => json!({"bytes": bytes, "lines": lines, "sha256": ctx.finish().as_ref().iter().map(|x| format!("{x:02x}")).collect::<String>()}),
            Err(e) => err_answer(e),
        }
    });
    results.push(record("export".into(), "export", times, ans, same, &oracle));
    }
    finish(out, json!({"schema": "g6-reads/1", "variant": variant, "pieces": opts(variant, false).pieces, "repeats": repeats, "export_repeats": export_repeats,
        "open_ms": open_ms, "cases_sha256": file_sha(cases_p),
        "timing": "cold_ms = first run in this process; export: the stream read and hashed inside the clock (both sides)", "results": results}))
}

// ---------- upserts (row E) ----------

/// A text of `len` bytes from a seeded word stream (no private text).
fn gen_text(len: usize, seed: u64) -> String {
    const W: [&str; 24] = ["alpha", "beta", "gamma", "delta", "tool", "call", "result", "user", "assistant", "system", "plan", "step",
        "error", "retry", "fetch", "parse", "write", "read", "token", "model", "trace", "span", "agent", "memory"];
    let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let mut s = String::with_capacity(len + 16);
    while s.len() < len {
        s.push_str(W[r.below(W.len())]);
        s.push_str(if r.below(9) == 0 { ".\n" } else { " " });
    }
    s
}

fn up_span(t: u64, i: u32, version: u32, moved: bool, history: &str) -> Span {
    let start = 1_700_000_000_000 + (t as i64) * 7_000 + i as i64 + if moved { 2 * 3_600_000 } else { 0 };
    let mut s = Span::new(format!("g6u{t}"), if i == 0 { "root".to_string() } else { format!("c{i}") }, if i == 0 { "agent_run" } else { "model_generation" }, start);
    if i > 0 {
        s.parent_span_id = Some("root".into());
    }
    s.name = format!("step{i}");
    s.user_id = Some(format!("user{}", t % 50));
    s.ended_at = Some(start + 10);
    let own = gen_text(1200, t * 1000 + i as u64 * 10 + version as u64);
    s.input = format!("{history}{own}");
    s.output = gen_text(300, t * 7 + i as u64 + 1_000_000 * version as u64);
    s
}

fn upserts(dir: &Path, variant: &str, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (traces, children, stream) = (num(a, "--traces", 2000), num(a, "--children", 6) as u32, num(a, "--stream", 2000));
    if dir.exists() {
        panic!("{} exists: refused (a load never deletes a folder)", dir.display());
    }
    let o = Options { commit_interval: None, ..opts(variant, false) };
    let pieces = o.pieces;
    let mut expect: BTreeMap<(String, String), Span> = BTreeMap::new();
    let (mut write_ms, mut commit_ms, mut single_ms, mut calls, mut versions) = (0f64, Vec::new(), Vec::new(), 0u64, 0u64);
    let t_all = Instant::now();
    let st = Store::open(dir, o)?;
    // Scenarios by trace number (each a fixed number of operations):
    //   0 one commit: parent, its children, the parent again (same text: kept), the parent changed: one commit
    //   1 across commits: the same steps, a commit after each
    //   2 moved hour, one commit: as 0, the changed parent moved 2 hours later
    //   3 moved hour, across commits
    let mut batch: Vec<Span> = Vec::new();
    let flush = |st: &Store, batch: &mut Vec<Span>, write_ms: &mut f64, calls: &mut u64| -> R<()> {
        if !batch.is_empty() {
            let t = Instant::now();
            st.upsert(std::mem::take(batch))?;
            *write_ms += ms(t);
            *calls += 1;
        }
        Ok(())
    };
    let commit = |st: &Store, commit_ms: &mut Vec<f64>| -> R<()> {
        let t = Instant::now();
        st.commit()?;
        commit_ms.push(ms(t));
        Ok(())
    };
    for t in 0..traces {
        let (across, moved) = (t % 2 == 1, (t / 2) % 2 == 1);
        let parent = up_span(t, 0, 0, false, "");
        let hist = format!("{}\n", parent.input);
        let kids: Vec<Span> = (1..=children).map(|i| up_span(t, i, 0, false, &hist)).collect();
        let changed = up_span(t, 0, 1, moved, "");
        let steps: Vec<Vec<Span>> = vec![vec![parent.clone()], kids.clone(), vec![parent.clone()], vec![changed.clone()]];
        for step in steps {
            versions += step.len() as u64;
            batch.extend(step);
            if across {
                flush(&st, &mut batch, &mut write_ms, &mut calls)?;
                commit(&st, &mut commit_ms)?;
            } else if batch.len() >= 1000 {
                flush(&st, &mut batch, &mut write_ms, &mut calls)?;
            }
        }
        for s in kids.into_iter().chain([changed]) {
            expect.insert((s.trace_id.clone(), s.span_id.clone()), s);
        }
        if !across && t % 64 == 63 {
            flush(&st, &mut batch, &mut write_ms, &mut calls)?;
            commit(&st, &mut commit_ms)?;
        }
    }
    flush(&st, &mut batch, &mut write_ms, &mut calls)?;
    commit(&st, &mut commit_ms)?;
    // Streaming: one span per call, each call timed alone (latency), into traces that grow by one child at a time.
    for k in 0..stream {
        let t = traces + k / 16;
        let i = (k % 16) as u32;
        let s = if i == 0 { up_span(t, 0, 0, false, "") } else { up_span(t, i, 0, false, &format!("{}\n", up_span(t, 0, 0, false, "").input)) };
        expect.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
        let c = Instant::now();
        st.upsert([s])?;
        single_ms.push(ms(c));
        versions += 1;
    }
    commit(&st, &mut commit_ms)?;
    let counts = super_counts(&st);
    let t = Instant::now();
    st.close()?;
    let close_ms = ms(t);
    let total_ms = ms(t_all);
    // The check, outside every clock: the export equals the expected last version of every span.
    let ro = Store::open(dir, Options { read_only: true, ..Options::default() })?;
    let mut got: Vec<Span> = Vec::new();
    for chunk in ro.export(&ExportQuery::default())? {
        for line in chunk?.split_terminator('\n') {
            got.push(serde_json::from_str(line).expect("an export line"));
        }
    }
    got.sort_by(|a, b| (&a.trace_id, &a.span_id).cmp(&(&b.trace_id, &b.span_id)));
    let want: Vec<&Span> = expect.values().collect();
    let first_diff = got.iter().zip(&want).position(|(g, w)| g != *w);
    let ok = got.len() == want.len() && first_diff.is_none();
    let mut sorted_single = single_ms.clone();
    sorted_single.sort_by(f64::total_cmp);
    let pct = |p: f64| sorted_single.get(((sorted_single.len() as f64 - 1.0) * p).round() as usize).copied();
    let result = json!({"key": "upserts", "ok": ok, "code": if ok { "OK" } else { "EXPORT_DIFFERS" }, "answer": {"spans": got.len(), "export_sha256": sha(&serde_json::to_vec(&got).unwrap())},
        "first_difference_at": first_diff});
    let v = json!({"schema": "g6-upserts/1", "variant": variant, "pieces": pieces, "traces": traces, "children": children, "stream_spans": stream,
        "span_versions_written": versions, "bulk_calls": calls,
        "seconds": {"total_open_to_close": total_ms / 1000.0, "bulk_upsert_calls": write_ms / 1000.0, "commits": commit_ms.iter().sum::<f64>() / 1000.0,
            "single_span_calls": single_ms.iter().sum::<f64>() / 1000.0, "close": close_ms / 1000.0},
        "single_span_call_ms": {"p50": pct(0.5), "p99": pct(0.99), "max": pct(1.0)}, "commits": commit_ms.len(),
        "writer_counts": counts, "results": [result]});
    finish(out, v)
}

fn super_counts(st: &Store) -> Value {
    let named = |names: &[&str], values: &[u64]| -> Value { names.iter().zip(values).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>().into() };
    json!({"pieces": named(&magpiedb::testing::PIECE_NAMES, &magpiedb::testing::piece_counts(st)),
        "rebuilds": named(&magpiedb::testing::REBUILD_NAMES, &magpiedb::testing::rebuild_counts(st))})
}

// ---------- reader states (row J) ----------

fn readers(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, callers) = (num(a, "--repeats", 7) as usize, num(a, "--callers", 4) as usize);
    let oracle = oracle_map(a);
    let (_, list) = load_cases(cases_p);
    // A few kinds only (one of each family): reader states, not the kind table.
    let pick: Vec<&(String, String, Filter)> = ["word", "phrase_short", "phrase_long", "phrase_trace", "contains_one", "prefix_long"].iter()
        .filter_map(|k| list.iter().find(|x| x.1 == *k)).collect();
    let mut results = Vec::new();
    let state = |name: &str, st: &Store, results: &mut Vec<Value>, check: bool| {
        for (id, kind, f) in &pick {
            let (times, ans, same) = timed2(1 + if name == "warm" { repeats } else { 0 }, || st.count(f), |r| r.map_or_else(err_answer, |n| json!({"count": n})));
            let o = if check { &oracle } else { &None };
            // the oracle's key is the call's (`<case>/count`, as g6-kinds writes it); the state goes in front after
            let mut r = record(format!("{id}/count"), kind, times, ans, same, o);
            r["key"] = format!("{name}/{id}/count").into();
            r["state"] = name.into();
            results.push(r);
        }
    };
    let t = Instant::now();
    let reader = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    state("fresh_open", &reader, &mut results, true);
    state("warm", &reader, &mut results, true);
    // The reader's caches evicted: the parts no search holds are dropped (`testing::state_budget` at 1 byte, then
    // back), then the first call of each case again. The bytes of the reader state before and after.
    let used_warm = magpiedb::testing::state_used(&reader);
    let was = magpiedb::testing::state_budget(&reader, 1);
    magpiedb::testing::state_budget(&reader, was);
    let used_evicted = magpiedb::testing::state_used(&reader);
    state("after_eviction", &reader, &mut results, true);
    let used_after = magpiedb::testing::state_used(&reader);
    // One caller and `callers` callers: the same calls (every picked case, `repeats` times each), per-call latency.
    let run_calls = |st: &Store| -> Vec<f64> {
        let mut v = Vec::new();
        for _ in 0..repeats {
            for (_, _, f) in &pick {
                let t = Instant::now();
                let _ = st.count(f);
                v.push(ms(t));
            }
        }
        v
    };
    let t = Instant::now();
    let one = run_calls(&reader);
    let one_wall = ms(t);
    let t = Instant::now();
    let many: Vec<Vec<f64>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..callers).map(|_| sc.spawn(|| run_calls(&reader))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let many_wall = ms(t);
    let med = |v: &[f64]| {
        let mut s = v.to_vec();
        s.sort_by(f64::total_cmp);
        s.get(s.len() / 2).copied()
    };
    let all_many: Vec<f64> = many.concat();
    // An old reader held across a commit, then the first call after its refresh. The writer is this process's; the
    // store folder is a copy that the runner made (it is changed here).
    let writer = Store::open(dir, Options { commit_interval: None, ..opts(variant, false) })?;
    let before: Vec<Value> = pick.iter().map(|(_, _, f)| reader.count(f).map_or_else(err_answer, |n| json!({"count": n}))).collect();
    let add: Vec<Span> = (0..100u32).map(|i| up_span(9_000_000, i, 0, false, "")).collect();
    writer.upsert(add)?;
    let t = Instant::now();
    writer.commit()?;
    let commit_ms = ms(t);
    let held: Vec<Value> = pick.iter().map(|(_, _, f)| reader.count(f).map_or_else(err_answer, |n| json!({"count": n}))).collect();
    results.push(json!({"key": "old_reader_held/answers_unchanged", "kind": "state", "ok": held == before, "code": if held == before { "OK" } else { "OLD_READER_CHANGED" }, "answer": {"same": held == before}}));
    reader.refresh()?;
    let mut after = Vec::new();
    state("first_after_refresh", &reader, &mut after, false);
    for r in &mut after {
        // The answer after the refresh is the writer's answer of the same call (the writer sees its commit).
        let f = &pick.iter().find(|p| r["key"].as_str().unwrap().contains(&format!("/{}/", p.0))).unwrap().2;
        let w = writer.count(f).map_or_else(err_answer, |n| json!({"count": n}));
        let ok = r["answer"] == w;
        r["ok"] = ok.into();
        r["code"] = if ok { "OK" } else { "REFRESH_MISMATCH" }.into();
        r["checked_against"] = "the writer of the same store after its commit".into();
    }
    results.extend(after);
    writer.close()?;
    finish(out, json!({"schema": "g6-readers/1", "variant": variant, "pieces": opts(variant, false).pieces, "repeats": repeats, "callers": callers,
        "open_ms": open_ms, "commit_of_100_spans_ms": commit_ms, "cases_sha256": file_sha(cases_p),
        "callers_one": {"calls": one.len(), "wall_ms": one_wall, "median_call_ms": med(&one), "calls_per_s": one.len() as f64 / (one_wall / 1000.0)},
        "callers_many": {"callers": callers, "calls": all_many.len(), "wall_ms": many_wall, "median_call_ms": med(&all_many), "calls_per_s": all_many.len() as f64 / (many_wall / 1000.0)},
        "reader_state_bytes": {"warm": used_warm, "after_eviction": used_evicted, "after_the_calls_after_eviction": used_after},
        "blocked": {"first_after_merge": "no public call forces a merge of a store: needs an integration hook (docs/gate6/acceptance.md J)"},
        "results": results}))
}
