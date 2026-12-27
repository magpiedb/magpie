//! `s3`: S3 mode at scale on a local MinIO. A writer (`--dir` with `--s3`) takes the load and uploads; a read-only
//! server on the bucket answers; every accepted span is read back from the READER; the S3 requests are counted per
//! hour and per GB (the cost table of the campaign reads `measured.s3`).
//!
//! magpie-proof s3 --server <magpie-server> --minio <minio binary> --work <new dir> --out <file.json> [--secs 600]
//!   [--rate 120 (spans/s of all clients; 0: as fast as the server answers)] [--clients 8] [--span-bytes 1000]
//!   [--batch-traces 5] [--spans-per-trace 10] [--proto http|grpc] [--writer-args ""] [--reader-args ""]
//!   [--queries 100] [--retries 5] [--seed 1] [--min-free-gb 5] [--plant none|lost|wrong] [--label TEXT]
//!
//! MinIO is started by this run (`--address 127.0.0.1:0`, its port from its log), with keys made for this run only
//! (random); the servers get only these keys (every other `AWS_*` variable of this process is taken out of their
//! environment). MinIO is stopped by its pid at the end. On a PASS the store, the caches and MinIO's data folder are
//! deleted; the logs and the result stay. On a FAIL they stay for a look.

use crate::client::Http;
use crate::common::*;
use crate::gen::{hex, Gen, Shape, MODELS};
use crate::load::{self, LoadCfg, Proto, Target};
use crate::readback::{read_back, wait_committed, Ledger, State};
use crate::server::{dir_bytes, ports, version, Server};
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const BUCKET: &str = "magpie-proof";
const PREFIX: &str = "proof";
/// The counters of `wire` (crates/s3/src/wire.rs): every request to the S3 service, by the kinds of the price list.
const WIRE: [&str; 10] = ["get", "head", "list", "put", "multipartParts", "multipartCalls", "deleteBatches", "delete", "other", "failed"];

/// The port in MinIO's line "API: http://127.0.0.1:PORT" (RELEASE.2025-10-15 with `--address 127.0.0.1:0`; the
/// same parse as crates/server/tests/s3.rs `minio_port`).
pub fn minio_port(line: &str) -> Option<u16> {
    let url = line.split_once("API: ")?.1.split_whitespace().next()?;
    url.strip_prefix("http://")?.parse::<std::net::SocketAddr>().ok().map(|a| a.port()).filter(|&p| p != 0)
}

fn random_hex(n: usize) -> Res<String> {
    use std::io::Read;
    let mut b = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(hex(&b))
}

/// The MinIO of this run. Stopped by its pid (SIGTERM, then SIGKILL after 15 s).
struct Minio {
    child: Child,
    pid: i32,
    port: u16,
    stopped: Option<Value>,
}

impl Minio {
    fn start(bin: &Path, data: &Path, log: &Path, user: &str, pass: &str) -> Res<Minio> {
        if !bin.is_file() {
            return setup(format!("{}: no MinIO binary", bin.display()));
        }
        // a folder in the data folder is a bucket: no request needed to make one
        std::fs::create_dir_all(data.join(BUCKET))?;
        let f = std::fs::File::create(log)?;
        let child = Command::new(bin)
            .args(["server", "--address", "127.0.0.1:0"])
            .arg(data)
            .envs([("MINIO_ROOT_USER", user), ("MINIO_ROOT_PASSWORD", pass), ("MINIO_BROWSER", "off")])
            .stdin(Stdio::null())
            .stdout(f.try_clone()?)
            .stderr(f)
            .spawn()?;
        let pid = child.id() as i32;
        let mut m = Minio { child, pid, port: 0, stopped: None };
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(60) {
            if let Some(p) = std::fs::read_to_string(log).unwrap_or_default().lines().find_map(minio_port) {
                m.port = p;
                return Ok(m);
            }
            if let Ok(Some(st)) = m.child.try_wait() {
                return setup(format!("MinIO ended at its start ({st}); its log: {}", log.display()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        setup(format!("MinIO did not name its port within 60 s; its log: {}", log.display()))
    }

    fn stop(&mut self) -> Value {
        if let Some(v) = &self.stopped {
            return v.clone();
        }
        let t = Instant::now();
        let v = if let Ok(Some(st)) = self.child.try_wait() {
            json!({"how": "had already exited", "code": st.code()})
        } else {
            unsafe { libc::kill(self.pid, libc::SIGTERM) };
            let mut r = None;
            while t.elapsed() < Duration::from_secs(15) {
                if let Ok(Some(st)) = self.child.try_wait() {
                    r = Some(json!({"how": "SIGTERM", "code": st.code(), "ms": t.elapsed().as_millis() as u64}));
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            r.unwrap_or_else(|| {
                unsafe { libc::kill(self.pid, libc::SIGKILL) };
                let _ = self.child.wait();
                json!({"how": "SIGTERM then SIGKILL after 15 s"})
            })
        };
        self.stopped = Some(v.clone());
        v
    }
}

impl Drop for Minio {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `server::Server::start` with the environment of the child set: every `AWS_*` variable of this process is taken
/// out, then `env` is set. (The shared `Server::start` cannot set the environment of the server: it inherits this
/// process's, so the keys of the caller would reach it.)
fn start_env(bin: &Path, args: &[String], env: &[(&str, String)], log: &Path, wait: Duration) -> Res<Server> {
    if !bin.is_file() {
        return setup(format!("{}: no server binary", bin.display()));
    }
    let mut all = args.to_vec();
    all.extend(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--no-ui"].map(String::from));
    let mut cmd = Command::new(bin);
    cmd.args(&all).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("AWS_") {
            cmd.env_remove(&k);
        }
    }
    cmd.envs(env.iter().map(|(k, v)| (*k, v.as_str())));
    let mut child = cmd.spawn()?;
    let pid = child.id() as i32;
    let err = child.stderr.take().expect("stderr");
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        // All lines up to the one with the ports: the start message has its span count in an earlier row.
        let mut text = Some(String::new());
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let _ = writeln!(file, "{line}");
            if let Some(t) = &mut text {
                *t += &format!("{line}\n");
                if ports(&line).is_some() {
                    let _ = tx.send(text.take().expect("some"));
                }
            }
        }
    });
    let started = Instant::now();
    match rx.recv_timeout(wait) {
        Ok(line) => {
            let (http, grpc) = line.lines().find_map(ports).expect("ports");
            Ok(Server { child, pid, http, grpc, start_line: line, started, args: all, log: log.to_path_buf() })
        }
        Err(_) => {
            let status = child.try_wait().ok().flatten();
            if status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            setup(format!("the server did not start within {wait:?} (exit {status:?}); its log: {}", log.display()))
        }
    }
}

async fn status(http: &Http) -> Option<Value> {
    http.get("/v1/storage").await.ok().filter(|(s, _)| *s == 200).map(|(_, v)| v)
}

fn wire_of(v: &Value) -> Map<String, Value> {
    WIRE.iter().map(|k| (k.to_string(), json!(v["wire"][*k].as_u64().unwrap_or(0)))).collect()
}

/// `after - before` for each counter of `wire`.
fn wire_delta(before: &Value, after: &Value) -> Map<String, Value> {
    WIRE.iter().map(|k| (k.to_string(), json!(after["wire"][*k].as_u64().unwrap_or(0).saturating_sub(before["wire"][*k].as_u64().unwrap_or(0))))).collect()
}

/// Each counter times `f` (None when `f` is not a finite number: per GB of 0 GB).
pub fn scaled(m: &Map<String, Value>, f: f64) -> Value {
    if !f.is_finite() {
        return Value::Null;
    }
    Value::Object(m.iter().map(|(k, v)| (k.clone(), json!(v.as_u64().unwrap_or(0) as f64 * f))).collect())
}

/// What the generator says of each span of the run, for the expected answers of the queries.
struct Row {
    state: State,
    kind: u8,
    model: Option<u8>,
    user: u64,
    start: u64,
}

pub const KINDS: [&str; 3] = ["agent_run", "model_generation", "tool_call"];

fn rows(g: &Gen, l: &Ledger) -> Vec<Row> {
    let mut v = Vec::new();
    for t in 0..l.len() {
        let st = l.state(t);
        if !matches!(st, State::Acked | State::Unknown) {
            continue;
        }
        for s in 0..l.spans_of[t as usize] {
            // the fields without the text: span_sized with 0 bytes has no text to make
            let x = g.span_sized(t, s, 0);
            v.push(Row {
                state: st,
                kind: KINDS.iter().position(|k| *k == x.kind).unwrap_or(0) as u8,
                model: x.model.and_then(|m| MODELS.iter().position(|y| *y == m)).map(|i| i as u8),
                user: t % g.users,
                start: x.start_ms,
            });
        }
    }
    v
}

#[derive(Clone, Debug)]
pub enum Q {
    /// a phrase of the input of one accepted span: the search must give that span
    Phrase { t: u64, s: u32, phrase: String },
    CountAll,
    Kind(u8),
    Model(u8),
    User(u64),
    Range { from: u64, to: u64 },
}

impl Q {
    fn name(&self) -> &'static str {
        match self {
            Q::Phrase { .. } => "search_phrase",
            Q::CountAll => "count_all",
            Q::Kind(_) => "count_kind",
            Q::Model(_) => "count_model",
            Q::User(_) => "count_user",
            Q::Range { .. } => "count_time_range",
        }
    }
    fn body(&self) -> (&'static str, Value) {
        match self {
            Q::Phrase { phrase, .. } => ("/v1/search", json!({"filter": {"text": {"phrase": phrase}}, "limit": PHRASE_LIMIT})),
            Q::CountAll => ("/v1/count", json!({"filter": {}})),
            Q::Kind(k) => ("/v1/count", json!({"filter": {"kind": KINDS[*k as usize]}})),
            Q::Model(m) => ("/v1/count", json!({"filter": {"model": MODELS[*m as usize]}})),
            Q::User(u) => ("/v1/count", json!({"filter": {"userId": format!("proof_user_{u}")}})),
            Q::Range { from, to } => ("/v1/count", json!({"filter": {"from": from, "to": to}})),
        }
    }
    /// The count must be in [lo, hi]: lo counts the accepted spans, hi also those of requests with no answer.
    fn bounds(&self, rows: &[Row]) -> Option<(u64, u64)> {
        let m = |r: &Row| match self {
            Q::Phrase { .. } => false,
            Q::CountAll => true,
            Q::Kind(k) => r.kind == *k,
            Q::Model(x) => r.model == Some(*x),
            Q::User(u) => r.user == *u,
            Q::Range { from, to } => *from <= r.start && r.start < *to,
        };
        if matches!(self, Q::Phrase { .. }) {
            return None;
        }
        let lo = rows.iter().filter(|r| r.state == State::Acked && m(r)).count() as u64;
        let hi = rows.iter().filter(|r| m(r)).count() as u64;
        Some((lo, hi))
    }
}

/// `k` words of `text` from word `at` on (fewer when the text is shorter).
pub fn phrase_of(text: &str, at: u64, k: usize) -> String {
    let w: Vec<&str> = text.split(' ').filter(|x| !x.is_empty()).collect();
    if w.len() <= k {
        return w.join(" ");
    }
    let i = (at % (w.len() - k + 1) as u64) as usize;
    w[i..i + k].join(" ")
}

/// The queries of the run: the kinds in turn, the values chosen by `seed` from the accepted traces.
fn queries(g: &Gen, l: &Ledger, n: u64, seed: u64) -> Vec<Q> {
    let acked: Vec<u64> = (0..l.len()).filter(|t| l.state(*t) == State::Acked).collect();
    let mut rng = Rng(mix(seed ^ 0x5157_0000));
    let mut out = Vec::new();
    if acked.is_empty() {
        return out;
    }
    for i in 0..n {
        let t = acked[rng.below(acked.len() as u64) as usize];
        out.push(match i % 6 {
            0 => {
                let s = rng.below(l.spans_of[t as usize] as u64) as u32;
                let phrase = phrase_of(&g.stored_input(&g.span(t, s)), rng.next(), 5);
                Q::Phrase { t, s, phrase }
            }
            1 => Q::CountAll,
            2 => Q::Kind(rng.below(3) as u8),
            3 => Q::Model(rng.below(MODELS.len() as u64) as u8),
            4 => Q::User(t % g.users),
            _ => {
                let a = rng.below(l.len());
                let b = a + 1 + rng.below(l.len() - a);
                Q::Range { from: g.base_ms + a * 7, to: g.base_ms + b * 7 }
            }
        });
    }
    out
}

/// The hits of a phrase search for the target span `(trace hex, span hex)`.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Found,
    /// a full page (`limit` hits) without the target: the phrase matched more spans than one page holds
    AtLimit,
    Wrong(String),
}

/// The rule of a phrase answer. `accepted(trace hex, span hex)`: the hit is an accepted (or unknown) span of this run.
/// `in_trace`: the search was scoped to the target's trace.
/// (Before 2026-12-06 a full page without the target was a wrong answer: on S3-minio of quiet-19575736, 216,000 spans
/// of 50 KB of generator text, 21 of 34 phrases filled the page of 1,000 hits; the target was on a later page.)
pub fn phrase_verdict(hits: &[Value], target: (&str, &str), limit: usize, in_trace: Option<&str>, accepted: &dyn Fn(&str, &str) -> bool) -> Verdict {
    for h in hits {
        let (t, s) = (h["traceId"].as_str().unwrap_or(""), h["spanId"].as_str().unwrap_or(""));
        if !accepted(t, s) {
            return Verdict::Wrong("a hit that is not an accepted span of this run".into());
        }
        if in_trace.is_some_and(|x| x != t) {
            return Verdict::Wrong("a hit of another trace in a search scoped to one trace".into());
        }
    }
    if hits.iter().any(|h| h["traceId"] == json!(target.0) && h["spanId"] == json!(target.1)) {
        return Verdict::Found;
    }
    if in_trace.is_none() && hits.len() >= limit {
        return Verdict::AtLimit;
    }
    Verdict::Wrong(format!("the span is not in the {} hits", hits.len()))
}

/// The hits of one page of a phrase search.
pub const PHRASE_LIMIT: usize = 1000;

/// Runs one query; Ok((ms, false)) when its answer is right, Err(why) when not (a class, never the server's text).
/// Ok((ms, true)): a phrase search filled its page without the target, every hit right; `confirm` must then find the
/// target (it runs after the measured queries, so their request counts are those of the search alone).
async fn ask(http: &Http, g: &Gen, l: &Ledger, rows: &[Row], q: &Q) -> Result<(f64, bool), String> {
    let (path, body) = q.body();
    let t = Instant::now();
    let (st, v) = http.post(path, &body).await?;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    if st != 200 {
        return Err(format!("status {st}"));
    }
    match q {
        Q::Phrase { t, s, .. } => {
            let hits = v["spans"].as_array().ok_or("no spans list")?;
            let (ti, si) = (hex(&g.trace_id(*t)), hex(&g.span_id(*t, *s)));
            match phrase_verdict(hits, (&ti, &si), PHRASE_LIMIT, None, &|a, b| accepted(g, l, a, b)) {
                Verdict::Found => {}
                Verdict::AtLimit => return Ok((ms, true)),
                Verdict::Wrong(why) => return Err(why),
            }
        }
        _ => {
            let (lo, hi) = q.bounds(rows).expect("a count");
            let n = v["count"].as_u64().ok_or("no count")?;
            if n < lo || n > hi {
                return Err(format!("count {n}, expected {lo}..={hi}"));
            }
        }
    }
    Ok((ms, false))
}

/// A span of this run that was not refused.
fn accepted(g: &Gen, l: &Ledger, trace_hex: &str, span_hex: &str) -> bool {
    matches!(g.decode(trace_hex, span_hex), Some((t, _)) if matches!(l.state(t), State::Acked | State::Unknown))
}

/// The same phrase, scoped to the target's trace (`traceId`): the target must be a hit, and every hit a span of this
/// run in that trace. For a phrase search whose page was full without the target (`ask` gave `true`).
async fn confirm(http: &Http, g: &Gen, l: &Ledger, q: &Q) -> Result<(), String> {
    let Q::Phrase { t, s, phrase } = q else { return Ok(()) };
    let (ti, si) = (hex(&g.trace_id(*t)), hex(&g.span_id(*t, *s)));
    let body = json!({"filter": {"text": {"phrase": phrase}, "traceId": ti}, "limit": PHRASE_LIMIT});
    let (st, v) = http.post("/v1/search", &body).await?;
    if st != 200 {
        return Err(format!("status {st} (scoped to the trace)"));
    }
    let hits = v["spans"].as_array().ok_or("no spans list (scoped to the trace)")?;
    match phrase_verdict(hits, (&ti, &si), PHRASE_LIMIT, Some(&ti), &|a, b| accepted(g, l, a, b)) {
        Verdict::Found => Ok(()),
        Verdict::AtLimit => Err("a full page in one trace (scoped to the trace)".into()),
        Verdict::Wrong(why) => Err(format!("{why} (scoped to the trace)")),
    }
}

/// Polls `GET /v1/storage` until `done(status)` or `max`. Returns the last status and the wait.
async fn wait_status(http: &Http, max: Duration, done: impl Fn(&Value) -> bool) -> (Option<Value>, bool, u64) {
    let t = Instant::now();
    loop {
        let s = status(http).await;
        if s.as_ref().is_some_and(&done) {
            return (s, true, t.elapsed().as_millis() as u64);
        }
        if t.elapsed() > max {
            return (s, false, t.elapsed().as_millis() as u64);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let minio_bin = a.path("minio")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let secs = a.f64("secs", 600.0)?;
    let rate = a.f64("rate", 120.0)?;
    let clients = a.u64("clients", 8)?;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let batch_traces = a.u64("batch-traces", 5)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let writer_args = crate::ingest::split_args(&a.str("writer-args", ""))?;
    let reader_args = crate::ingest::split_args(&a.str("reader-args", ""))?;
    let nq = a.u64("queries", 100)?;
    let retries = a.u64("retries", 5)? as u32;
    let seed = a.u64("seed", 1)?;
    let min_free = a.u64("min-free-gb", 5)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    a.finish()?;
    if plant == Plant::Refused {
        return usage("--plant refused is not a fault of s3: none, lost or wrong");
    }
    if clients == 0 || batch_traces == 0 || spt == 0 || secs <= 0.0 || rate < 0.0 || nq == 0 {
        return usage("--clients, --batch-traces, --spans-per-trace, --secs and --queries must be above 0; --rate 0 or more");
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let (user, pass) = (format!("proof{}", random_hex(6)?), random_hex(20)?);
    let data = work.join("minio");
    let mut minio = Minio::start(&minio_bin, &data, &work.join("minio.log"), &user, &pass)?;
    let endpoint = format!("http://127.0.0.1:{}", minio.port);
    let url = format!("s3://{BUCKET}/{PREFIX}");
    let env = [("AWS_ACCESS_KEY_ID", user.clone()), ("AWS_SECRET_ACCESS_KEY", pass.clone()), ("AWS_REGION", "us-east-1".to_string()), ("AWS_ALLOW_HTTP", "true".to_string())];
    let store = work.join("store");
    let mut wargs = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into(), "--s3".into(), url.clone(), "--s3-endpoint".into(), endpoint.clone()];
    wargs.extend(writer_args.iter().cloned());
    let cache = work.join("cache");
    let cache_cold = work.join("cache-cold");
    let rargs = |c: &Path| {
        let mut v = vec!["--s3".to_string(), url.clone(), "--read-only".into(), "--cache-dir".into(), c.display().to_string(), "--s3-endpoint".into(), endpoint.clone()];
        v.extend(reader_args.iter().cloned());
        v
    };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    // MinIO ready: its health route, then an answer of its S3 layer (an unsigned list is refused with 403)
    let ready = rt.block_on(async {
        let c = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().expect("client");
        let t = Instant::now();
        let mut health = false;
        while t.elapsed() < Duration::from_secs(60) {
            if !health {
                health = c.get(format!("{endpoint}/minio/health/ready")).send().await.is_ok_and(|r| r.status().as_u16() == 200);
            } else if c.get(format!("{endpoint}/{BUCKET}?list-type=2")).send().await.is_ok_and(|r| matches!(r.status().as_u16(), 200 | 403)) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    });
    if !ready {
        return setup("MinIO did not get ready within 60 s");
    }
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("minio_version".into(), json!(Command::new(&minio_bin).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string()).unwrap_or_default()));
    head.insert("writer_args".into(), json!(wargs));
    head.insert("reader_args".into(), json!(rargs(&cache)));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));
    head.insert("keys".into(), json!("made for this run only (random); not in this file"));

    let g = Gen::new(seed, span_bytes, spt, 1_700_000_000_000, Shape::Plain);
    let next = Arc::new(AtomicU64::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let mut checks = Checks::default();
    let mut writer = start_env(&bin, &wargs, &env, &work.join("writer.log"), Duration::from_secs(120))?;
    let whttp = Http::new(writer.http, Duration::from_secs(3600));

    // 1. the load, and the upload lag every second
    let target = Target { http: Http::new(writer.http, Duration::from_secs(300)), grpc_port: writer.grpc };
    let cfg = LoadCfg { proto, clients: clients as usize, batch_traces, secs, rate: (rate > 0.0).then_some(rate), retries, tenant: None };
    let done = AtomicBool::new(false);
    let (w_before_load, (load_rec, lag)) = rt.block_on(async {
        let before = status(&whttp).await;
        let l = async {
            let r = load::run(&target, &g, next.clone(), ledger.clone(), &cfg, Arc::new(AtomicBool::new(false)), Some(writer.pid)).await;
            done.store(true, Ordering::Relaxed);
            r
        };
        let s = async {
            let (mut behind, mut age) = (Vec::new(), Vec::new());
            while !done.load(Ordering::Relaxed) {
                if let Some(v) = status(&whttp).await {
                    let (w, lw) = (v["walSeq"].as_u64().unwrap_or(0), v["localWalSeq"].as_u64().unwrap_or(0));
                    behind.push(lw.saturating_sub(w) as f64);
                    age.push(v["notUploadedForMs"].as_f64().unwrap_or(0.0));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            json!({"samples_every_ms": 1000, "writes_not_in_bucket": summary(behind), "not_uploaded_for_ms": summary(age)})
        };
        (before, tokio::join!(l, s))
    });
    let w_after_load = rt.block_on(status(&whttp));
    let alive = writer.alive();
    checks.add("the writer never stopped under load", alive, json!({}));
    let unclear: std::collections::BTreeMap<String, u64> = load_rec["answers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != "OK" && !crate::ingest::CLEAR.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0)))
        .collect();
    checks.add("every refusal is a clear, documented one", unclear.is_empty(), json!({"other_answers": unclear}));
    eprintln!("magpie-proof s3: load {} answers, {} accepted spans", load_rec["requests"], load_rec["accepted_spans"]);

    let (acked_spans, unknown_traces) = {
        let l = ledger.lock().unwrap();
        (l.count(State::Acked).1, l.count(State::Unknown).0)
    };

    // 2. everything in the bucket: committed, then walSeq == localWalSeq
    let (committed, commit_ms) = rt.block_on(wait_committed(&whttp, acked_spans, Duration::from_secs(300)));
    let (wst, drained, drain_ms) = rt.block_on(wait_status(&whttp, Duration::from_secs(300), |v| v["walSeq"].as_u64().is_some() && v["walSeq"] == v["localWalSeq"] && v["notUploadedForMs"].is_null()));
    let wst = wst.unwrap_or(Value::Null);
    let writer_secs = writer.started.elapsed().as_secs_f64();
    checks.add(
        "the bucket has every commit after the load (walSeq equals localWalSeq)",
        drained && committed.is_some(),
        json!({"walSeq": wst["walSeq"], "localWalSeq": wst["localWalSeq"], "drain_ms": drain_ms, "committed_spans": committed, "commit_wait_ms": commit_ms}),
    );
    let w_wal = wst["walSeq"].as_u64().unwrap_or(0);
    let w_spans = wst["spans"].as_u64();
    let uploaded = wst["uploadedBytes"].as_u64().unwrap_or(0);
    let bucket_bytes = dir_bytes(&data.join(BUCKET));

    // 3. the reader: the writer's last walSeq, then every accepted span read back from it
    if plant == Plant::Lost {
        // planted (after the drain, which waits for the accepted spans): one trace counted as accepted that was
        // never sent
        let n = next.fetch_add(1, Ordering::Relaxed);
        ledger.lock().unwrap().set(n, 1, spt, State::Acked);
    }
    let l = ledger.lock().unwrap();
    let mut stops = Vec::new();
    let (reader_block, cold_block) = match start_env(&bin, &rargs(&cache), &env, &work.join("reader.log"), Duration::from_secs(120)) {
        Err(e) => {
            checks.add("the reader starts and shows the writer's last manifest", false, json!({"why": match e { Stop::Setup(m) | Stop::Usage(m) => m }}));
            (Value::Null, Value::Null)
        }
        Ok(mut reader) => {
            let rhttp = Http::new(reader.http, Duration::from_secs(3600));
            let (rst, shown, show_ms) = rt.block_on(wait_status(&rhttp, Duration::from_secs(120), |v| v["walSeq"].as_u64().is_some_and(|x| x >= w_wal)));
            let rst = rst.unwrap_or(Value::Null);
            checks.add("the reader starts and shows the writer's last manifest", shown, json!({"reader_walSeq": rst["walSeq"], "writer_walSeq": w_wal, "wait_ms": show_ms}));
            let expect = |t: u64, s: u32| g.expected(&g.span(t, s));
            let rb = rt.block_on(read_back(&rhttp, &g, &l, &expect, plant == Plant::Wrong));
            checks.add("every accepted span read back whole and once from the reader", rb["ok"] == json!(true), rb.clone());
            let r_spans = rt.block_on(status(&rhttp)).and_then(|v| v["spans"].as_u64());
            checks.add("the reader has the writer's span count", r_spans.is_some() && r_spans == w_spans, json!({"reader": r_spans, "writer": w_spans}));

            // 4. queries on the reader (after the read-back: its cache holds what the export read)
            let rows = rows(&g, &l);
            let qs = queries(&g, &l, nq, seed);
            let before = rt.block_on(status(&rhttp)).unwrap_or(Value::Null);
            let t = Instant::now();
            let mut wrong: Vec<Value> = Vec::new();
            let mut at_limit: Vec<usize> = Vec::new();
            let mut ms: std::collections::BTreeMap<&str, Vec<f64>> = Default::default();
            for (i, q) in qs.iter().enumerate() {
                match rt.block_on(ask(&rhttp, &g, &l, &rows, q)) {
                    Ok((x, full)) => {
                        ms.entry(q.name()).or_default().push(x);
                        if full {
                            at_limit.push(i);
                        }
                    }
                    Err(why) => wrong.push(json!({"query": i, "kind": q.name(), "why": why})),
                }
            }
            let q_wall = t.elapsed().as_secs_f64();
            let after = rt.block_on(status(&rhttp)).unwrap_or(Value::Null);
            // after the measured queries: the phrase searches whose page was full without their span, scoped to its trace
            let mut found_scoped = 0;
            for &i in &at_limit {
                match rt.block_on(confirm(&rhttp, &g, &l, &qs[i])) {
                    Ok(()) => found_scoped += 1,
                    Err(why) => wrong.push(json!({"query": i, "kind": qs[i].name(), "why": why})),
                }
            }
            checks.add("every query answer on the reader is right", wrong.is_empty() && qs.len() as u64 == nq,
                       json!({"queries": qs.len(), "wrong": wrong.iter().take(20).collect::<Vec<_>>(), "wrong_count": wrong.len(),
                              "phrase_pages_full_without_the_span": at_limit.len(), "found_when_scoped_to_the_trace": found_scoped}));
            let n = qs.len().max(1) as f64;
            let d = |k: &str| after[k].as_u64().unwrap_or(0).saturating_sub(before[k].as_u64().unwrap_or(0));
            let dc = |k: &str| after["cache"][k].as_u64().unwrap_or(0).saturating_sub(before["cache"][k].as_u64().unwrap_or(0));
            let req = wire_delta(&before, &after);
            let fetched = d("fetchedBytes");
            let reader_block = json!({
                "queries": qs.len(), "requests": req, "requests_per_query": scaled(&req, 1.0 / n),
                "fetched_bytes": fetched, "fetched_bytes_per_query": fetched as f64 / n,
                "status_counters": {"requests": d("requests"), "fetchedBytes": fetched, "cache_hits": dc("hits"), "cache_misses": dc("misses"), "refreshes": d("refreshes")},
                "cache_before_queries": before["cache"], "queries_wall_s": q_wall,
                "ms_by_kind": ms.into_iter().map(|(k, v)| (k.to_string(), summary(v))).collect::<Map<String, Value>>(),
                "note": "the queries ran after the read-back of every span from this reader: its cache held what that export read",
                "read_back": rb, "show_wait_ms": show_ms,
            });
            stops.push(("reader", reader.stop(Duration::from_secs(120))));

            // 5. a new reader with an EMPTY cache: the first query, cold
            let cold = match start_env(&bin, &rargs(&cache_cold), &env, &work.join("reader-cold.log"), Duration::from_secs(120)) {
                Err(e) => {
                    checks.add("the cold reader's first query answer is right", false, json!({"why": match e { Stop::Setup(m) | Stop::Usage(m) => m }}));
                    json!({"started": false})
                }
                Ok(mut cr) => {
                    let ch = Http::new(cr.http, Duration::from_secs(3600));
                    let (s0, shown2, _) = rt.block_on(wait_status(&ch, Duration::from_secs(120), |v| v["walSeq"].as_u64().is_some_and(|x| x >= w_wal)));
                    let s0 = s0.unwrap_or(Value::Null);
                    let first = qs.first().cloned().unwrap_or(Q::CountAll);
                    let r = rt.block_on(ask(&ch, &g, &l, &rows, &first));
                    let s1 = rt.block_on(status(&ch)).unwrap_or(Value::Null);
                    // a full page without the span: the scoped search after the measured one (its requests not counted)
                    let r = match r {
                        Ok((x, true)) => rt.block_on(confirm(&ch, &g, &l, &first)).map(|()| (x, true)),
                        other => other,
                    };
                    checks.add("the cold reader's first query answer is right", shown2 && r.is_ok(), json!({"kind": first.name(), "answer": r.as_ref().map(|_| "right").unwrap_or_else(|e| e.as_str()), "shown": shown2,
                        "page_full_without_the_span": r.as_ref().is_ok_and(|x| x.1)}));
                    let v = json!({
                        "kind": first.name(), "ms": r.as_ref().ok().map(|x| x.0), "cache_dir_empty_at_start": true,
                        "requests_at_start": wire_of(&s0), "requests_of_the_query": wire_delta(&s0, &s1),
                        "fetched_bytes_at_start": s0["fetchedBytes"], "fetched_bytes_of_the_query": s1["fetchedBytes"].as_u64().unwrap_or(0).saturating_sub(s0["fetchedBytes"].as_u64().unwrap_or(0)),
                    });
                    stops.push(("reader-cold", cr.stop(Duration::from_secs(120))));
                    v
                }
            };
            (reader_block, cold)
        }
    };
    drop(l);

    // 6. kill -9 the writer; it starts again on its own folder and bucket with the same spans
    let before_kill = rt.block_on(status(&whttp)).and_then(|v| v["spans"].as_u64());
    writer.kill9();
    let restart = match start_env(&bin, &wargs, &env, &work.join("writer.log"), Duration::from_secs(300)) {
        Err(e) => json!({"started": false, "why": match e { Stop::Setup(m) | Stop::Usage(m) => m }}),
        Ok(mut w2) => {
            let h2 = Http::new(w2.http, Duration::from_secs(600));
            let s = rt.block_on(status(&h2)).unwrap_or(Value::Null);
            stops.push(("writer-after-kill", w2.stop(Duration::from_secs(300))));
            json!({"started": true, "spans": s["spans"], "mode": s["mode"], "fenced": s["fenced"], "writerEpoch": s["writerEpoch"]})
        }
    };
    let after = restart["spans"].as_u64();
    checks.add(
        "after kill -9 the writer starts again on its own folder and bucket with the same spans",
        restart["started"] == json!(true) && restart["mode"] == json!("s3-writer") && restart["fenced"].is_null() && after.is_some() && after == before_kill,
        json!({"before_kill": before_kill, "restart": restart}),
    );
    let unclean: Vec<&str> = stops.iter().filter(|(_, v)| v["clean"] != json!(true)).map(|(n, _)| *n).collect();
    checks.add("every server stops cleanly (exit 0): the readers and the writer after its restart", unclean.is_empty(), json!({"not_clean": unclean}));
    let minio_stop = minio.stop();

    let ugb = uploaded as f64 / 1e9;
    let wreq = wire_of(&wst);
    let measured = json!({
        "s3": {
            "writer": {
                "secs": writer_secs, "bucket_bytes": bucket_bytes, "uploaded_gb": ugb, "uploaded_bytes": uploaded,
                "requests": wreq, "requests_per_hour": scaled(&wreq, 3600.0 / writer_secs), "requests_per_gb_uploaded": scaled(&wreq, 1.0 / ugb),
                "during_load": w_before_load.as_ref().zip(w_after_load.as_ref()).map(|(b, a)| { let d = wire_delta(b, a); json!({"secs": load_rec["wall_s"], "requests": d, "requests_per_hour": scaled(&d, 3600.0 / load_rec["wall_s"].as_f64().unwrap_or(f64::NAN))}) }),
                "uploads": wst["uploads"], "leaseRenewals": wst["leaseRenewals"], "uploadedFiles": wst["uploadedFiles"], "gc": wst["gc"],
                "note": "secs: from the writer's start to the moment the bucket had every commit; the requests are of that time (the start-up check, the load, the drain). bucket_bytes: the size of MinIO's data folder for the bucket, and MinIO's on-disk format adds its own metadata (xl.meta per object): not the bytes of the objects alone (those are uploaded_bytes)",
            },
            "reader": {
                "queries": reader_block["queries"], "requests": reader_block["requests"], "requests_per_query": reader_block["requests_per_query"],
                "fetched_bytes": reader_block["fetched_bytes"], "fetched_bytes_per_query": reader_block["fetched_bytes_per_query"],
                "cold_first_query_ms": cold_block["ms"],
            },
        },
        "load": load_rec,
        "upload_lag": lag,
        "store_bytes": dir_bytes(&store),
        "accepted_spans": acked_spans, "unknown_traces": unknown_traces,
        "reader_detail": reader_block,
        "cold_reader": cold_block,
        "stops": stops.iter().map(|(n, v)| (n.to_string(), v.clone())).collect::<Map<String, Value>>(),
        "minio_stop": minio_stop,
    });
    let pass = finish(&out, "s3", &a, &label, head, &checks, measured)?;
    if pass {
        for d in [&store, &cache, &cache_cold, &data] {
            let _ = std::fs::remove_dir_all(d);
        }
    } else {
        eprintln!("magpie-proof s3: the store, the caches and MinIO's data stay in {} for a look", work.display());
    }
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_of_minio() {
        assert_eq!(minio_port("API: http://127.0.0.1:53999  http://192.168.1.2:53999"), Some(53999));
        assert_eq!(minio_port("API: http://127.0.0.1:0"), None);
        assert_eq!(minio_port("WebUI: http://127.0.0.1:1"), None);
    }

    #[test]
    fn phrases_are_words_of_the_text() {
        let t = "aa bb cc dd ee ff gg";
        for at in 0..20 {
            let p = phrase_of(t, at, 5);
            assert_eq!(p.split(' ').count(), 5);
            assert!(t.contains(&p), "{p}");
        }
        assert_eq!(phrase_of("aa bb", 3, 5), "aa bb");
    }

    #[test]
    fn counts_have_bounds_from_the_ledger() {
        let g = Gen::new(1, 100, 10, 1_700_000_000_000, Shape::Plain);
        let mut l = Ledger::default();
        l.set(0, 2, 10, State::Acked);
        l.set(2, 1, 10, State::Unknown);
        l.set(3, 1, 10, State::Refused);
        let r = rows(&g, &l);
        assert_eq!(r.len(), 30);
        assert_eq!(Q::CountAll.bounds(&r), Some((20, 30)));
        // per trace: 1 agent run, 5 model calls, 4 tool calls
        assert_eq!(Q::Kind(1).bounds(&r), Some((10, 15)));
        assert_eq!(Q::Kind(0).bounds(&r), Some((2, 3)));
        assert_eq!(Q::User(1).bounds(&r), Some((10, 10)));
        assert_eq!(Q::Range { from: g.base_ms, to: g.base_ms + 7 }.bounds(&r), Some((7, 7)));
        let qs = queries(&g, &l, 12, 3);
        assert_eq!(qs.len(), 12);
        assert!(qs.iter().all(|q| match q {
            Q::Phrase { t, .. } => *t < 2,
            _ => true,
        }));
    }

    #[test]
    fn a_full_page_without_the_span_is_not_a_wrong_answer() {
        let hit = |t: &str, s: &str| json!({"traceId": t, "spanId": s});
        let others: Vec<Value> = (0..1000).map(|i| hit("aa", &format!("{i:016x}"))).collect();
        let ok = |_: &str, _: &str| true;
        // the run of 2026-12-06: 1,000 hits (the limit), all accepted, the target not among them
        assert_eq!(phrase_verdict(&others, ("bb", "01"), 1000, None, &ok), Verdict::AtLimit);
        // fewer hits than the limit and no target: a wrong answer
        assert!(matches!(phrase_verdict(&others[..999], ("bb", "01"), 1000, None, &ok), Verdict::Wrong(_)));
        let mut with = others[..10].to_vec();
        with.push(hit("bb", "01"));
        assert_eq!(phrase_verdict(&with, ("bb", "01"), 1000, None, &ok), Verdict::Found);
        // a hit that is not an accepted span of this run: wrong, on a full page too
        let five = format!("{:016x}", 5);
        let not_five = |_: &str, s: &str| s != five;
        assert!(matches!(phrase_verdict(&others, ("bb", "01"), 1000, None, &not_five), Verdict::Wrong(_)));
        // scoped to the trace: a hit of another trace is wrong, and so is a full page
        assert!(matches!(phrase_verdict(&with, ("bb", "01"), 1000, Some("bb"), &ok), Verdict::Wrong(_)));
        assert_eq!(phrase_verdict(&[hit("bb", "01")], ("bb", "01"), 1000, Some("bb"), &ok), Verdict::Found);
        let full: Vec<Value> = (0..1000).map(|i| hit("bb", &format!("{i:016x}"))).collect();
        assert!(matches!(phrase_verdict(&full, ("bb", "01"), 1000, Some("bb"), &ok), Verdict::Wrong(_)));
    }

    /// The words of `phrase` one after the other in `text` (generator text: lower-case words, one space between).
    fn has_phrase(text: &str, phrase: &str) -> bool {
        text.match_indices(phrase).any(|(i, _)| {
            let end = i + phrase.len();
            (i == 0 || text.as_bytes()[i - 1] == b' ') && (end == text.len() || text.as_bytes()[end] == b' ')
        })
    }

    /// The proof that S3-minio of quiet-19575736 (2026-12-06) failed by its rule, not by a wrong answer: the same
    /// queries again (its ledger: 21,600 traces of 10 spans, every one acked; seed 1; 50,000 bytes a span; 200
    /// queries), and for each phrase the spans of the run that hold it in their input or output. Every phrase the run
    /// reported as "the span is not in the 1000 hits" is in 1,000 spans or more. Slow (about 10 GB of text):
    /// `cargo test --release -p magpie-proof --bin magpie-proof -- --ignored --nocapture the_failed_phrases_of`.
    #[test]
    #[ignore]
    fn the_failed_phrases_of_2026_12_06_match_more_spans_than_a_page() {
        let g = Gen::new(1, 50_000, 10, 1_700_000_000_000, Shape::Plain);
        let mut l = Ledger::default();
        l.set(0, 21_600, 10, State::Acked);
        let qs = queries(&g, &l, 200, 1);
        let failed = [0usize, 6, 18, 30, 42, 54, 66, 72, 78, 84, 102, 108, 114, 120, 132, 138, 144, 150, 174, 186];
        let phrases: Vec<(usize, String, u64, u32)> = qs.iter().enumerate()
            .filter_map(|(i, q)| match q { Q::Phrase { t, s, phrase } => Some((i, phrase.clone(), *t, *s)), _ => None })
            .collect();
        assert_eq!(phrases.len(), 34);
        let mut count = vec![0u64; phrases.len()];
        for t in 0..21_600u64 {
            for s in 0..10u32 {
                let v = g.span(t, s);
                let (a, b) = (g.stored_input(&v), g.stored_output(&v));
                for (k, (_, p, _, _)) in phrases.iter().enumerate() {
                    if has_phrase(&a, p) || has_phrase(&b, p) {
                        count[k] += 1;
                    }
                }
            }
        }
        for (k, (i, _, t, s)) in phrases.iter().enumerate() {
            let v = g.span(*t, *s);
            assert!(has_phrase(&g.stored_input(&v), &phrases[k].1), "query {i}: the target holds its phrase");
            println!("query {i}: {} spans hold the phrase; reported failed: {}", count[k], failed.contains(i));
        }
        for (k, (i, ..)) in phrases.iter().enumerate() {
            if failed.contains(i) {
                assert!(count[k] >= 1000, "query {i}: {} spans", count[k]);
            }
        }
    }

    #[test]
    fn scaled_counters() {
        let m: Map<String, Value> = [("get".to_string(), json!(10)), ("put".to_string(), json!(4))].into_iter().collect();
        assert_eq!(scaled(&m, 0.5), json!({"get": 5.0, "put": 2.0}));
        assert_eq!(scaled(&m, f64::INFINITY), Value::Null);
    }
}
