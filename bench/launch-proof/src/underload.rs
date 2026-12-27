//! `under-load`: the times of the 8 checked benchmark queries (bench/SPEC.md Q1..Q8) over the HTTP query API, idle
//! and while OTLP ingest runs at fixed rates. Every answer is checked against `truth.json` (Q4: every value of every
//! span against `q4-ref.ndjson`, the rule of bench/fair.mjs `checkQ4Trace`); a wrong answer fails the run.
//!
//! magpie-proof under-load --server <magpie-server> --bench <magpie-bench> --data <data/<profile>> --work <new dir>
//!   --out <file.json> [--rates 0,2,12,120,1200] [--phase-secs 60] [--clients 8] [--span-bytes 1000]
//!   [--batch-traces 1] [--spans-per-trace 10] [--query-threads 1] [--server-args ""] [--proto http|http-json|grpc]
//!   [--must-sustain 0.9] [--seed 1] [--min-free-gb 5] [--plant none|wrong|lost] [--label TEXT]
//!
//! The base store is the data set loaded with the library (`magpie-bench ingest <data> <work>/store zstd9-b1048576`,
//! as bench/magpie/run.sh does); the server opens it with `--dir`. The background spans of each phase are generated
//! (`gen::Gen`) 20 days before `AGG_FROM`, with users `proof_user_*`, models `proof-model-*`, no errors and words of
//! the letters a..y: no answer of Q1..Q8 may change while they load, and the run proves it (the answers are checked in
//! every phase). At the end every background span is read back; the base spans are `foreign` and must be all there.

use crate::client::Http;
use crate::common::*;
use crate::gen::{Gen, Shape, MODELS};
use crate::load::{self, LoadCfg, Proto, Target};
use crate::readback::{read_back, wait_committed, Ledger, State};
use crate::server::{version, Server};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const QUERIES: [&str; 8] = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8"];
/// The 14 fields of the Q4 check (bench/fair.mjs `FIELDS`); the server calls `spanType` `kind`.
pub const Q4_FIELDS: [&str; 14] = ["traceId", "userId", "spanId", "parentSpanId", "name", "spanType", "model", "startedAt", "endedAt", "inputTokens", "outputTokens", "error", "input", "output"];
const Q4_NUM: [&str; 4] = ["startedAt", "endedAt", "inputTokens", "outputTokens"];
const DAY_MS: u64 = 86_400_000;

pub struct Q4Trace {
    pub id: String,
    pub spans: u64,
    pub bytes: u64,
}
/// The data lines of one Q4 trace (`q4-ref.ndjson`): their bytes (UTF-8 with '\n') and each span by its id.
#[derive(Default)]
pub struct Q4Ref {
    pub bytes: u64,
    pub spans: BTreeMap<String, Value>,
}

/// The truth of one data set: the parameters of the 8 queries and their answers.
pub struct Bench {
    pub rare: String,
    pub common: String,
    pub phrase: String,
    pub agg_from: u64,
    pub q5_user: String,
    pub q7_model: String,
    pub spans: u64,
    pub q1: u64,
    pub q2: Vec<String>,
    pub q3: u64,
    pub q4: Vec<Q4Trace>,
    pub q5: Vec<String>,
    pub q6: Map<String, Value>,
    pub q7_count: u64,
    pub q7: Vec<String>,
    pub q8: u64,
    pub refs: BTreeMap<String, Q4Ref>,
}

fn strs(v: &Value, k: &str) -> Res<Vec<String>> {
    v[k].as_array().ok_or_else(|| Stop::Setup(format!("truth.json: {k} is not a list")))?.iter().map(|x| x.as_str().map(String::from).ok_or_else(|| Stop::Setup(format!("truth.json: {k} holds a value that is not text")))).collect()
}
fn n(v: &Value, k: &str) -> Res<u64> {
    v[k].as_u64().ok_or_else(|| Stop::Setup(format!("truth.json: {k} is not a whole number")))
}
fn s(v: &Value, k: &str) -> Res<String> {
    v[k].as_str().map(String::from).ok_or_else(|| Stop::Setup(format!("truth.json: {k} is not text")))
}

impl Bench {
    /// Reads `<data>/truth.json` and `<data>/q4-ref.ndjson` (made by `node bench/q4-ref.mjs <profile>`), and checks
    /// the reference against the truth (span count and bytes of each Q4 trace), as bench/fair.mjs does.
    pub fn load(data: &Path) -> Res<Bench> {
        let truth: Value = serde_json::from_slice(&std::fs::read(data.join("truth.json")).map_err(|e| Stop::Setup(format!("{}/truth.json: {e}", data.display())))?)
            .map_err(|_| Stop::Setup("truth.json is not JSON".into()))?;
        let ne = &truth["needles"];
        let p = &truth["params"];
        let q4: Vec<Q4Trace> = truth["q4_traces"]
            .as_array()
            .ok_or_else(|| Stop::Setup("truth.json: q4_traces is not a list".into()))?
            .iter()
            .map(|t| Ok(Q4Trace { id: s(t, "traceId")?, spans: n(t, "spans")?, bytes: n(t, "bytes")? }))
            .collect::<Res<_>>()?;
        if q4.is_empty() {
            return setup("truth.json: q4_traces is empty: Q4 cannot be checked");
        }
        let ref_file = data.join("q4-ref.ndjson");
        let text = std::fs::read_to_string(&ref_file).map_err(|e| Stop::Setup(format!("{}: {e} (make it: node bench/q4-ref.mjs <profile>)", ref_file.display())))?;
        let refs = parse_q4_ref(&text)?;
        for t in &q4 {
            let ok = refs.get(&t.id).is_some_and(|r| r.spans.len() as u64 == t.spans && r.bytes == t.bytes);
            if !ok {
                return setup(format!("q4-ref.ndjson does not fit the truth for Q4 trace {} of {}: delete it and run node bench/q4-ref.mjs again", q4.iter().position(|x| x.id == t.id).unwrap_or(0) + 1, q4.len()));
            }
        }
        let q6 = truth["q6_tokens_by_model"].as_object().cloned().ok_or_else(|| Stop::Setup("truth.json: q6_tokens_by_model is not an object".into()))?;
        Ok(Bench {
            rare: s(ne, "RARE")?,
            common: s(ne, "COMMON")?,
            phrase: s(ne, "PHRASE")?,
            agg_from: n(p, "AGG_FROM")?,
            q5_user: s(p, "Q5_USER")?,
            q7_model: s(p, "Q7_MODEL")?,
            spans: n(&truth, "spans")?,
            q1: n(&truth, "q1_rare_spans")?,
            q2: strs(&truth, "q2_newest50")?,
            q3: n(&truth, "q3_phrase_spans")?,
            q4,
            q5: strs(&truth, "q5_newest50")?,
            q6,
            q7_count: n(&truth, "q7_traces")?,
            q7: strs(&truth, "q7_newest50")?,
            q8: n(&truth, "q8_spans")?,
            refs,
        })
    }
}

/// The lines of `q4-ref.ndjson`, by trace and span id. The bytes of a trace are its lines with '\n' (bench/q4-ref.mjs).
pub fn parse_q4_ref(text: &str) -> Res<BTreeMap<String, Q4Ref>> {
    let mut refs: BTreeMap<String, Q4Ref> = BTreeMap::new();
    for line in text.split('\n').filter(|l| !l.is_empty()) {
        let o: Value = serde_json::from_str(line).map_err(|_| Stop::Setup("q4-ref.ndjson: a line is not JSON".into()))?;
        let (Some(t), Some(sp)) = (o["traceId"].as_str(), o["spanId"].as_str()) else { return setup("q4-ref.ndjson: a line has no traceId or spanId") };
        let r = refs.entry(t.to_string()).or_default();
        r.bytes += line.len() as u64 + 1;
        r.spans.insert(sp.to_string(), o);
    }
    Ok(refs)
}

/// An integer value, exactly: a JSON integer, or a text of digits (bench/fair.mjs `intOf`). None for anything else
/// (a fraction, a boolean, '').
fn int_of(v: &Value) -> Option<i128> {
    match v {
        Value::Number(x) => x.as_i64().map(i128::from).or_else(|| x.as_u64().map(i128::from)),
        Value::String(t) => {
            let d = t.strip_prefix('-').unwrap_or(t);
            let ok = !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()) && (d == "0" || !d.starts_with('0'));
            if ok { t.parse().ok() } else { None }
        }
        _ => None,
    }
}

/// One value of the Q4 check (bench/fair.mjs `sameValue`): null and a missing field are the same; numbers as exact
/// integers; strings byte for byte.
pub fn same_value(field: &str, got: Option<&Value>, want: Option<&Value>) -> bool {
    let got = got.filter(|v| !v.is_null());
    let want = want.filter(|v| !v.is_null());
    match (got, want) {
        (None, None) => true,
        (None, _) | (_, None) => false,
        (Some(g), Some(w)) if Q4_NUM.contains(&field) => matches!((int_of(g), int_of(w)), (Some(a), Some(b)) if a == b),
        (Some(g), Some(w)) => g.is_string() && g == w,
    }
}

fn kind_of(v: Option<&Value>) -> &'static str {
    match v {
        None | Some(Value::Null) => "null",
        Some(Value::String(_)) => "text",
        Some(Value::Number(_)) => "number",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Array(_)) => "list",
        Some(Value::Object(_)) => "object",
    }
}
fn len_of(v: Option<&Value>) -> usize {
    match v {
        Some(Value::String(t)) => t.len(),
        Some(x) => x.to_string().len(),
        None => 0,
    }
}

/// The Q4 check of one trace (bench/fair.mjs `checkQ4Trace`): the rows of `GET /v1/traces/{id}` are exactly the spans
/// of the reference, each once, all 14 fields equal. The reason never holds text of the data (types and lengths only).
pub fn check_q4_trace(rows: &[Value], t: &Q4Trace, r: Option<&Q4Ref>) -> Result<(), String> {
    let Some(r) = r.filter(|r| r.spans.len() as u64 == t.spans && r.bytes == t.bytes) else {
        return Err("q4-ref.ndjson does not fit the truth".into());
    };
    if rows.len() as u64 != t.spans {
        return Err(format!("{} spans, truth {}", rows.len(), t.spans));
    }
    let mut seen = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let id = row["spanId"].as_str().unwrap_or("");
        let Some(want) = r.spans.get(id).filter(|_| seen.insert(id.to_string())) else {
            return Err(format!("row {i}: a span that is not in the trace, or comes twice"));
        };
        for f in Q4_FIELDS {
            let got = if f == "spanType" { row.get("kind") } else { row.get(f) };
            if !same_value(f, got, want.get(f)) {
                return Err(format!("row {i}: {f} differs ({} of length {}, data: {} of length {})", kind_of(got), len_of(got), kind_of(want.get(f)), len_of(want.get(f))));
            }
        }
    }
    Ok(())
}

/// Q6 (bench/fair.mjs `sameSums`): the rows `{key: sums[0]}` equal the truth exactly, one row per model.
pub fn check_q6(rows: &Value, want: &Map<String, Value>) -> Result<(), String> {
    let rows = rows.as_array().ok_or("no rows")?;
    let mut got: BTreeMap<String, &Value> = BTreeMap::new();
    for r in rows {
        let key = match &r["key"] {
            Value::Null => "(no model)".to_string(),
            Value::String(k) => k.clone(),
            other => other.to_string(),
        };
        got.insert(key, &r["sums"][0]);
    }
    if rows.len() != want.len() || got.len() != rows.len() {
        return Err(format!("{} rows ({} keys), truth {} models", rows.len(), got.len(), want.len()));
    }
    for (i, (k, v)) in want.iter().enumerate() {
        let ok = got.get(k).is_some_and(|g| matches!((int_of(g), int_of(v)), (Some(a), Some(b)) if a == b));
        if !ok {
            return Err(format!("the sum of model {} of {} (in key order) differs or is missing", i + 1, want.len()));
        }
    }
    Ok(())
}

/// A list of ids in an answer (`spans[].spanId`, `traces[].traceId`) against the truth's list, in order.
pub fn check_ids(list: &Value, key: &str, want: &[String]) -> Result<(), String> {
    let got: Vec<&str> = list.as_array().ok_or("no list")?.iter().map(|x| x[key].as_str().unwrap_or("")).collect();
    if got.len() != want.len() {
        return Err(format!("{} ids, truth {}", got.len(), want.len()));
    }
    match got.iter().zip(want).position(|(a, b)| *a != b.as_str()) {
        Some(i) => Err(format!("first difference at position {i} of {}", want.len())),
        None => Ok(()),
    }
}

fn check_count(v: &Value, want: u64) -> Result<(), String> {
    match v["count"].as_u64() {
        Some(c) if c == want => Ok(()),
        Some(c) => Err(format!("count {c}, truth {want}")),
        None => Err("no count in the answer".into()),
    }
}

/// What one run of a query gave.
pub enum Outcome {
    Ok,
    /// an answer that is not the truth
    Wrong(String),
    /// no answer, or an answer that is not 200
    Failed(String),
}

/// The answer of a route as (status, JSON): an outcome of `Failed` when it is no answer or not 200.
fn answer(r: Result<(u16, Value), String>) -> Result<Value, Outcome> {
    match r {
        Ok((200, v)) => Ok(v),
        Ok((st, v)) => Err(Outcome::Failed(format!("status {st} {}", crate::client::word(v["error"].as_str().unwrap_or(""))))),
        Err(e) => Err(Outcome::Failed(e)),
    }
}

fn judged(r: Result<(), String>) -> Outcome {
    match r {
        Ok(()) => Outcome::Ok,
        Err(e) => Outcome::Wrong(e),
    }
}

/// Runs query `q` (0..8) once (Q4: once per Q4 trace) and returns (ms, outcome) of each request. The clock covers the
/// request and the read of the answer; the check runs after it.
pub async fn run_query(http: &Http, b: &Bench, q: usize) -> Vec<(f64, Outcome)> {
    let t = Instant::now();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let one = |r: Result<(u16, Value), String>, ms: f64, check: &dyn Fn(&Value) -> Result<(), String>| match answer(r) {
        Ok(v) => vec![(ms, judged(check(&v)))],
        Err(o) => vec![(ms, o)],
    };
    match q {
        0 => {
            let r = http.post("/v1/count", &json!({"filter": {"text": {"words": b.rare}}})).await;
            one(r, ms(t), &|v| check_count(v, b.q1))
        }
        1 => {
            let r = http.post("/v1/search", &json!({"filter": {"text": {"words": b.common}}, "sort": "newest", "limit": 50})).await;
            one(r, ms(t), &|v| check_ids(&v["spans"], "spanId", &b.q2))
        }
        2 => {
            let r = http.post("/v1/count", &json!({"filter": {"text": {"phrase": b.phrase}}})).await;
            one(r, ms(t), &|v| check_count(v, b.q3))
        }
        3 => {
            let mut out = Vec::with_capacity(b.q4.len());
            for tr in &b.q4 {
                let t = Instant::now();
                let r = http.get(&format!("/v1/traces/{}", tr.id)).await;
                let ms = ms(t);
                out.extend(one(r, ms, &|v| match v["spans"].as_array() {
                    Some(rows) => check_q4_trace(rows, tr, b.refs.get(&tr.id)),
                    None => Err("no spans in the answer".into()),
                }));
            }
            out
        }
        4 => {
            let r = http.post("/v1/traces/find", &json!({"filter": {"userId": b.q5_user}, "limit": 50})).await;
            one(r, ms(t), &|v| check_ids(&v["traces"], "traceId", &b.q5))
        }
        5 => {
            let body = json!({"filter": {"kind": "model_generation", "from": b.agg_from}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]});
            let r = http.post("/v1/aggregate", &body).await;
            one(r, ms(t), &|v| check_q6(&v["rows"], &b.q6))
        }
        6 => {
            let body = json!({"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": b.q7_model}], "limit": 50});
            let r = http.post("/v1/traces/find", &body).await;
            one(r, ms(t), &|v| {
                check_count(v, b.q7_count).map_err(|e| format!("count: {e}"))?;
                check_ids(&v["traces"], "traceId", &b.q7)
            })
        }
        _ => {
            let r = http.post("/v1/count", &json!({"filter": {"text": {"words": b.common}, "kind": "tool_call", "from": b.agg_from}})).await;
            one(r, ms(t), &|v| check_count(v, b.q8))
        }
    }
}

/// The record of one query in one phase. Times are of checked, right answers only.
#[derive(Default)]
pub struct QAcc {
    pub ms: Vec<f64>,
    pub ok: u64,
    pub wrong: u64,
    pub failed: u64,
    pub first_problem: Option<String>,
}
impl QAcc {
    fn add(&mut self, ms: f64, o: Outcome) {
        match o {
            Outcome::Ok => {
                self.ok += 1;
                self.ms.push(ms);
            }
            Outcome::Wrong(e) => {
                self.wrong += 1;
                self.first_problem.get_or_insert(format!("wrong: {e}"));
            }
            Outcome::Failed(e) => {
                self.failed += 1;
                self.first_problem.get_or_insert(format!("failed: {e}"));
            }
        }
    }
    fn merge(&mut self, o: QAcc) {
        self.ms.extend(o.ms);
        self.ok += o.ok;
        self.wrong += o.wrong;
        self.failed += o.failed;
        if self.first_problem.is_none() {
            self.first_problem = o.first_problem;
        }
    }
}

/// One query loop until `deadline`: Q1..Q8 in turn, on its own runtime and connection. A query is not started after
/// the deadline.
fn query_loop(port: u16, b: Arc<Bench>, deadline: Instant, first: usize) -> Vec<QAcc> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let http = Http::new(port, Duration::from_secs(120));
    let mut acc: Vec<QAcc> = (0..8).map(|_| QAcc::default()).collect();
    let mut q = first % 8;
    while Instant::now() < deadline {
        for (ms, o) in rt.block_on(run_query(&http, &b, q)) {
            acc[q].add(ms, o);
        }
        q = (q + 1) % 8;
    }
    acc
}

/// Loads the data set into `store` with the library, as bench/magpie/run.sh does. Its output goes to `log`.
fn base_store(bench: &Path, data: &Path, store: &Path, log: &Path) -> Res<Value> {
    if !bench.is_file() {
        return setup(format!("{}: no magpie-bench binary (build it: cargo build --release -p magpie-bench)", bench.display()));
    }
    let f = std::fs::File::create(log)?;
    let t = Instant::now();
    let st = Command::new(bench)
        .args(["ingest".as_ref(), data.as_os_str(), store.as_os_str(), "zstd9-b1048576".as_ref()])
        // the defaults of bench/magpie/run.sh: no pieces, no mask, no write log (the harness commits)
        .env_remove("MAGPIE_BENCH_PIECES")
        .env_remove("MAGPIE_MASK")
        .env_remove("MAGPIE_DURABILITY")
        .stdin(Stdio::null())
        .stdout(f.try_clone()?)
        .stderr(f)
        .status()?;
    if !st.success() {
        return setup(format!("magpie-bench ingest failed ({st}); its log: {}", log.display()));
    }
    let stats: Value = std::fs::read(store.with_extension("ingest.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    Ok(json!({"command": "magpie-bench ingest <data> <work>/store zstd9-b1048576", "secs": t.elapsed().as_secs_f64(), "spans": stats["spans"], "disk_bytes": stats["disk_bytes"]}))
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let bench_bin = a.path("bench")?;
    let data = a.path("data")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let rates = a.list("rates", "0,2,12,120,1200")?;
    let phase_secs = a.f64("phase-secs", 60.0)?;
    let clients = a.u64("clients", 8)? as usize;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let batch_traces = a.u64("batch-traces", 1)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let query_threads = a.u64("query-threads", 1)? as usize;
    let server_args = crate::ingest::split_args(&a.str("server-args", ""))?;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let must_sustain = a.f64("must-sustain", 0.9)?;
    let seed = a.u64("seed", 1)?;
    let min_free = a.u64("min-free-gb", 5)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    a.finish()?;
    if rates.is_empty() || phase_secs <= 0.0 || clients == 0 || batch_traces == 0 || spt == 0 || query_threads == 0 {
        return usage("--rates must not be empty; --phase-secs, --clients, --batch-traces, --spans-per-trace and --query-threads must be above 0");
    }
    if plant == Plant::Refused {
        return usage("under-load plants: none, wrong (one expected answer changed) or lost (one trace never sent)");
    }
    let mut b = Bench::load(&data)?;
    if b.q5_user.starts_with("proof_user_") || MODELS.contains(&b.q7_model.as_str()) {
        return usage("the data set's Q5_USER or Q7_MODEL is one the background load makes: its answers would change");
    }
    if b.agg_from < 30 * DAY_MS {
        return usage("AGG_FROM is less than 30 days after 1970: no room for the background spans before it");
    }
    if plant == Plant::Wrong {
        b.q1 += 1; // planted: one expected answer changed, the Q1 check must fail
    }
    let b = Arc::new(b);
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let store = work.join("store");
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));
    head.insert("data".into(), json!({"dir_name": data.file_name().map(|f| f.to_string_lossy().to_string()), "spans": b.spans, "q4_traces": b.q4.len()}));
    // the needles: whether each word holds a letter the generator never writes (a..y only), for the record
    let needle_words: Vec<&str> = b.rare.split(' ').chain(b.common.split(' ')).chain(b.phrase.split(' ')).collect();
    head.insert("needles_outside_the_generator_alphabet".into(), json!(needle_words.iter().all(|w| w.bytes().any(|c| !(b'a'..=b'y').contains(&c)))));

    eprintln!("magpie-proof under-load: loading the base store with magpie-bench");
    let base = base_store(&bench_bin, &data, &store, &work.join("bench-ingest.log"))?;
    head.insert("base_store".into(), base.clone());
    head.insert("pieces".into(), json!("mixed: the base store was loaded with pieces off (as by a release up to 0.3.0), the server writes with pieces on"));
    checks.add("magpie-bench loaded every span of the data set", base["spans"].as_u64() == Some(b.spans), json!({"loaded": base["spans"], "truth": b.spans}));

    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    args.extend(server_args.iter().cloned());
    head.insert("server_args".into(), json!(args));
    let mut srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
    let http = Http::new(srv.http, Duration::from_secs(600));
    let opened = rt.block_on(http.get("/v1/storage")).ok().and_then(|(_, v)| v["spans"].as_u64());
    checks.add("the server opened the base store with every span of the truth", opened == Some(b.spans), json!({"storage_spans": opened, "truth": b.spans}));

    // the background spans: 20 days before AGG_FROM (a check at the end proves they stayed 10 days before it)
    let base_ms = b.agg_from - 20 * DAY_MS;
    let g = Gen::new(seed, span_bytes, spt, base_ms, Shape::Plain);
    let next = Arc::new(AtomicU64::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let target = Target { http: Http::new(srv.http, Duration::from_secs(300)), grpc_port: srv.grpc };
    let mut phases = Vec::new();
    let mut crashed = false;
    for (i, &rate) in rates.iter().enumerate() {
        let load1_before = load1();
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs_f64(phase_secs);
        let threads: Vec<_> = (0..query_threads)
            .map(|k| {
                let (b, port) = (b.clone(), srv.http);
                std::thread::spawn(move || query_loop(port, b, deadline, k))
            })
            .collect();
        let background = if rate > 0 {
            let cfg = LoadCfg { proto, clients, batch_traces, secs: phase_secs, rate: Some(rate as f64), retries: 5, tenant: None };
            Some(rt.block_on(load::run(&target, &g, next.clone(), ledger.clone(), &cfg, Arc::new(AtomicBool::new(false)), Some(srv.pid))))
        } else {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            None
        };
        let mut acc: Vec<QAcc> = (0..8).map(|_| QAcc::default()).collect();
        for t in threads {
            let r = t.join().map_err(|_| Stop::Setup("a query thread panicked".into()))?;
            for (x, y) in acc.iter_mut().zip(r) {
                x.merge(y);
            }
        }
        let wall = t0.elapsed().as_secs_f64();
        let alive = srv.alive();
        let name = format!("phase {} ({rate} spans/s)", i + 1);
        let mut queries = Map::new();
        for (q, x) in acc.into_iter().enumerate() {
            checks.add(
                &format!("{name}: {} answered and equal to the truth every time", QUERIES[q]),
                x.ok > 0 && x.wrong == 0 && x.failed == 0,
                json!({"right": x.ok, "wrong": x.wrong, "failed": x.failed, "first_problem": x.first_problem}),
            );
            let mut rec = summary(x.ms);
            rec["right"] = json!(x.ok);
            rec["wrong"] = json!(x.wrong);
            rec["failed"] = json!(x.failed);
            queries.insert(QUERIES[q].into(), rec);
        }
        if let Some(bg) = &background {
            let asked = rate as f64 * phase_secs;
            let accepted = bg["accepted_spans"].as_f64().unwrap_or(0.0);
            let all_ok = bg["requests"].as_u64().unwrap_or(0) > 0 && bg["ok_requests"] == bg["requests"] && bg["traces_unknown"] == json!(0);
            // a target, not an answer: a server that cannot hold the rate while it answers is a measured LOSS
            checks.add_target(
                &format!("{name}: the background load was accepted, every request, at --must-sustain of the asked rate"),
                all_ok && accepted >= must_sustain * asked,
                json!({"asked_spans": asked, "accepted_spans": accepted, "answers": bg["answers"], "traces_unknown": bg["traces_unknown"]}),
            );
        }
        checks.add(&format!("{name}: the server is alive"), alive, json!({}));
        eprintln!(
            "magpie-proof under-load: {name}: {} query runs; background {}",
            queries.values().map(|q| q["n"].as_u64().unwrap_or(0)).sum::<u64>(),
            background.as_ref().map(|r| format!("{} accepted spans", r["accepted_spans"])).unwrap_or_else(|| "none".into())
        );
        // load::run lets a client sleep up to one gap (spans per request x clients / rate) past the phase before it
        // sees the end: its `accepted_spans_per_s` is over that longer wall. The rate over the phase itself:
        let per_phase_s = background.as_ref().map(|r| r["accepted_spans"].as_f64().unwrap_or(0.0) / phase_secs);
        phases.push(json!({
            "rate_asked": rate, "phase_secs": phase_secs, "wall_s": wall, "query_threads": query_threads,
            "queries_ms": queries, "background": background, "background_accepted_spans_per_phase_s": per_phase_s,
            "server_footprint_mb": srv.footprint().map(|(now, peak)| json!({"now": now as f64 / 1048576.0, "peak_since_start": peak as f64 / 1048576.0})),
            "load1_before": load1_before, "load1_after": load1(),
        }));
        if !alive {
            crashed = true;
            break;
        }
    }
    checks.add("the server never stopped", !crashed, json!({"phases_run": phases.len(), "phases_asked": rates.len()}));
    if crashed {
        srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    }
    let http = Http::new(srv.http, Duration::from_secs(3600));

    // the background spans stayed far before AGG_FROM: the newest end is at most base + 7 x last trace + spans + 3 s
    let traces = next.load(Ordering::Relaxed);
    let newest_end = base_ms + traces.saturating_sub(1) * 7 + spt as u64 + 3001;
    checks.add("every background span is at least 10 days before AGG_FROM", newest_end + 10 * DAY_MS <= b.agg_from, json!({"traces": traces, "days_before_agg_from": (b.agg_from as f64 - newest_end as f64) / DAY_MS as f64}));

    if plant == Plant::Lost {
        // planted: one trace counted as accepted that was never sent
        let n = next.fetch_add(1, Ordering::Relaxed);
        ledger.lock().unwrap().set(n, 1, spt, State::Acked);
    }
    let l = ledger.lock().unwrap();
    let (_, acked_spans) = l.count(State::Acked);
    let (committed, wait_ms) = rt.block_on(wait_committed(&http, b.spans + acked_spans, Duration::from_secs(300)));
    let expect = |t: u64, s: u32| g.expected(&g.span(t, s));
    let rb = rt.block_on(read_back(&http, &g, &l, &expect, false));
    checks.add("every accepted background span read back whole and once", rb["ok"] == json!(true), rb.clone());
    checks.add("every base span is still there (the foreign spans of the read-back)", rb["foreign_spans"].as_u64() == Some(b.spans), json!({"foreign": rb["foreign_spans"], "truth": b.spans}));
    let exported = rb["export"].as_u64();
    checks.add("the store's span count equals the spans exported", exported.is_some() && committed == exported, json!({"storage_spans": committed, "exported": exported, "wait_ms": wait_ms}));
    drop(l);
    let stop = srv.stop(Duration::from_secs(300));
    checks.add("the server stops cleanly (exit 0)", stop["clean"] == json!(true), stop.clone());

    let measured = json!({
        "phases": phases,
        "read_back": rb,
        "stop": stop,
        "store_bytes_after": crate::server::dir_bytes(&store),
    });
    finish(&out, "under-load", &a, &label, head, &checks, measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs_of(lines: &[Value]) -> BTreeMap<String, Q4Ref> {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        parse_q4_ref(&text).unwrap()
    }
    fn line(span: &str, input: &str, started: i64, error: Value) -> Value {
        json!({"traceId": "t1", "userId": "u", "spanId": span, "parentSpanId": null, "name": "n", "spanType": "tool_call", "model": null,
            "startedAt": started, "endedAt": started + 5, "inputTokens": 0, "outputTokens": 0, "error": error, "input": input, "output": "o"})
    }
    /// The server's form of a data line: `kind` for `spanType`, null fields left out, more fields.
    fn served(l: &Value) -> Value {
        let mut o = Map::new();
        for (k, v) in l.as_object().unwrap() {
            if v.is_null() {
                continue;
            }
            o.insert(if k == "spanType" { "kind".into() } else { k.clone() }, v.clone());
        }
        o.insert("status".into(), json!("unset"));
        Value::Object(o)
    }

    #[test]
    fn q4_check_takes_the_servers_form_and_refuses_any_change() {
        let lines = vec![line("s1", "hello world", 10, Value::Null), line("s2", "two", 20, json!("boom"))];
        let refs = refs_of(&lines);
        let bytes: u64 = lines.iter().map(|l| l.to_string().len() as u64 + 1).sum();
        let t = Q4Trace { id: "t1".into(), spans: 2, bytes };
        let rows: Vec<Value> = lines.iter().map(served).collect();
        assert_eq!(check_q4_trace(&rows, &t, refs.get("t1")), Ok(()));
        // the other order is the same trace
        let rev: Vec<Value> = rows.iter().rev().cloned().collect();
        assert_eq!(check_q4_trace(&rev, &t, refs.get("t1")), Ok(()));
        // one letter changed, same length
        let mut bad = rows.clone();
        bad[0]["input"] = json!("hello worle");
        assert!(check_q4_trace(&bad, &t, refs.get("t1")).unwrap_err().contains("input differs"));
        // a number as a fraction, a number as text of another value
        let mut bad = rows.clone();
        bad[0]["startedAt"] = json!(10.5);
        assert!(check_q4_trace(&bad, &t, refs.get("t1")).is_err());
        let mut ok = rows.clone();
        ok[0]["startedAt"] = json!("10");
        assert_eq!(check_q4_trace(&ok, &t, refs.get("t1")), Ok(()));
        // the error left out, a span twice, a span missing, the kind changed
        let mut bad = rows.clone();
        bad[1].as_object_mut().unwrap().remove("error");
        assert!(check_q4_trace(&bad, &t, refs.get("t1")).unwrap_err().contains("error differs"));
        assert!(check_q4_trace(&[rows[0].clone(), rows[0].clone()], &t, refs.get("t1")).is_err());
        assert!(check_q4_trace(&rows[..1], &t, refs.get("t1")).is_err());
        let mut bad = rows.clone();
        bad[1]["kind"] = json!("agent_run");
        assert!(check_q4_trace(&bad, &t, refs.get("t1")).unwrap_err().contains("spanType"));
        // a reference that does not fit the truth
        let t2 = Q4Trace { id: "t1".into(), spans: 2, bytes: bytes + 1 };
        assert!(check_q4_trace(&rows, &t2, refs.get("t1")).is_err());
        // the reason never quotes the data
        let mut bad = rows.clone();
        bad[0]["input"] = json!("secret text");
        assert!(!check_q4_trace(&bad, &t, refs.get("t1")).unwrap_err().contains("secret"));
    }

    #[test]
    fn q6_rows_must_equal_the_truth_one_row_per_model() {
        let want = json!({"m1": 100, "m2": 7}).as_object().unwrap().clone();
        let rows = json!([{"key": "m1", "count": 3, "sums": [100]}, {"key": "m2", "count": 1, "sums": [7]}]);
        assert_eq!(check_q6(&rows, &want), Ok(()));
        assert!(check_q6(&json!([{"key": "m1", "sums": [100]}, {"key": "m2", "sums": [8]}]), &want).is_err());
        assert!(check_q6(&json!([{"key": "m1", "sums": [100]}]), &want).is_err());
        assert!(check_q6(&json!([{"key": "m1", "sums": [100]}, {"key": "m2", "sums": [7]}, {"key": null, "sums": [0]}]), &want).is_err());
        assert!(check_q6(&json!([{"key": "m1", "sums": [100]}, {"key": "m1", "sums": [100]}]), &want).is_err());
        assert!(check_q6(&json!([{"key": "m1", "sums": [100.0]}, {"key": "m2", "sums": [7]}]), &want).is_err());
        let with_null = json!({"(no model)": 5}).as_object().unwrap().clone();
        assert_eq!(check_q6(&json!([{"key": null, "sums": [5]}]), &with_null), Ok(()));
    }

    #[test]
    fn id_lists_compare_in_order() {
        let want = vec!["a".to_string(), "b".to_string()];
        assert_eq!(check_ids(&json!([{"id": "a"}, {"id": "b"}]), "id", &want), Ok(()));
        assert!(check_ids(&json!([{"id": "b"}, {"id": "a"}]), "id", &want).is_err());
        assert!(check_ids(&json!([{"id": "a"}]), "id", &want).is_err());
        assert!(check_ids(&json!(null), "id", &want).is_err());
        assert_eq!(check_ids(&json!([]), "id", &[]), Ok(()));
    }

    #[test]
    fn integers_are_exact() {
        assert_eq!(int_of(&json!(5)), Some(5));
        assert_eq!(int_of(&json!("5")), Some(5));
        assert_eq!(int_of(&json!("05")), None);
        assert_eq!(int_of(&json!("")), None);
        assert_eq!(int_of(&json!(5.0)), None);
        assert_eq!(int_of(&json!(true)), None);
        assert!(same_value("model", None, Some(&Value::Null)));
        assert!(!same_value("model", Some(&json!("")), None));
    }
}
