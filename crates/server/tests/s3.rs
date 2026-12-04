//! `magpie-server --s3` against a local MinIO (ANU-67, docs/S3.md, README "S3"). The tests start the MinIO and the
//! servers as processes, one test after another, and talk to them over HTTP as a client does.
//!
//! ```sh
//! MINIO_BIN=<path to the minio binary> cargo test --release -p magpie-server --test s3 [-- <part of a test name>]
//! ```
//!
//! Without a MinIO binary (`MINIO_BIN`, or `minio` on the PATH) every test prints SKIPPED: that is not a pass.
//! `S3_TESTS=require` makes that an error. How to get the binary: README "S3", "The tests".
//!
//! `S3_CRASH_KILLS=<n>` (default 20): how often `crash_loop` kills the writer. `S3_CRASH_RESULT=<file>`: where it
//! writes its counts; `S3_COLD_RESULT=<file>`: where `cold_queries_count_requests` writes its counts (the files in
//! `results/` are made this way).
//!
//! MinIO on localhost says nothing about real S3: these tests check the rules of the code, not a real bucket.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use magpie_s3::Bucket;
use serde_json::{json, Value};

/// Fixed test values, clearly not real keys. The MinIO of the tests is on 127.0.0.1 and lives for one run.
const USER: &str = "magpie-test-user";
const PASS: &str = "magpie-test-not-a-secret";
const BUCKET: &str = "magpie-test";
const T0: u64 = 1_764_000_000_000_000_000;

type Res<T> = Result<T, String>;

macro_rules! ensure {
    ($cond:expr, $($msg:tt)+) => {
        if !$cond {
            return Err(format!($($msg)+));
        }
    };
}

// ---------- processes ----------

/// The port in MinIO's line "API: http://127.0.0.1:PORT" (MinIO RELEASE.2025-10-15 with `--address 127.0.0.1:0`
/// names the port it bound there).
fn minio_port(line: &str) -> Option<u16> {
    let url = line.split_once("API: ")?.1.split_whitespace().next()?;
    url.strip_prefix("http://")?.parse::<std::net::SocketAddr>().ok().map(|a| a.port()).filter(|&p| p != 0)
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> Res<bool>) -> Res<()> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if ok()? {
            return Ok(());
        }
        ensure!(Instant::now() < end, "waited {secs} s for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Env {
    endpoint: String,
    work: PathBuf,
    minio: Child,
    /// A bug planted in the servers (`tests/s3-planted.sh`, a build with the feature `planted-bugs`). The servers
    /// get it; this process, which reads the bucket to check them, does not.
    planted: Option<String>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.minio.kill();
        let _ = self.minio.wait();
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

fn find_minio() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MINIO_BIN") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join("minio")).find(|p| p.is_file()))
}

impl Env {
    fn start(minio: &Path, planted: Option<String>) -> Res<Env> {
        let work = std::env::temp_dir().join(format!("magpie-s3-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        // A folder in the data folder is a bucket: no request needed to make one.
        std::fs::create_dir_all(work.join("minio").join(BUCKET)).map_err(|e| e.to_string())?;
        let log = std::fs::File::create(work.join("minio.log")).map_err(|e| e.to_string())?;
        // MinIO chooses its port and names it in its log: no port chosen here can be taken first (`common`).
        let child = Command::new(minio)
            .args(["server", "--address", "127.0.0.1:0"])
            .arg(work.join("minio"))
            .envs([("MINIO_ROOT_USER", USER), ("MINIO_ROOT_PASSWORD", PASS), ("MINIO_BROWSER", "off")])
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", minio.display()))?;
        let mut env = Env { endpoint: String::new(), work, minio: child, planted };
        let mut port = 0;
        wait_for("MinIO to name its port", 30, || {
            let log = std::fs::read_to_string(env.work.join("minio.log")).unwrap_or_default();
            if let Some(p) = log.lines().find_map(minio_port) {
                port = p;
                return Ok(true);
            }
            match env.minio.try_wait() {
                Ok(Some(status)) => Err(format!("MinIO ended ({status}): {log}")),
                _ => Ok(false),
            }
        })
        .map_err(|e| format!("{e}: {}", std::fs::read_to_string(env.work.join("minio.log")).unwrap_or_default()))?;
        env.endpoint = format!("http://127.0.0.1:{port}");
        wait_for("MinIO to be ready", 30, || Ok(http(port, "GET", "/minio/health/ready", None).is_ok_and(|r| r.0 == 200)))?;
        // The health check can say ready before requests work: wait for a real one.
        let probe = env.bucket("probe")?;
        wait_for("MinIO to answer a list", 30, || Ok(probe.manifests().is_ok()))?;
        Ok(env)
    }

    fn url(&self, prefix: &str) -> String {
        format!("s3://{BUCKET}/{prefix}")
    }

    /// The test's own view of a store in the bucket.
    fn bucket(&self, prefix: &str) -> Res<Arc<Bucket>> {
        // The keys of this process: set once, before any thread of a test runs.
        Bucket::open(&self.url(prefix), Some(&self.endpoint)).map_err(|e| e.to_string())
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }
}

/// A `magpie-server` process.
struct Srv {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Srv {
    /// Starts a server with `--s3 <prefix>` and `args`, and waits until it serves. Err: it ended; its output.
    fn start(env: &Env, name: &str, prefix: &str, args: &[&str]) -> Res<Srv> {
        let log = env.dir(&format!("{name}.log"));
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let child = Command::new(env!("CARGO_BIN_EXE_magpie-server"))
            .args(["--s3", &env.url(prefix), "--s3-endpoint", &env.endpoint])
            .args(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]) // its own ports: `common`
            .args(args)
            .envs([("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")])
            .envs(env.planted.as_ref().map(|bug| ("MAGPIE_S3_PLANT", bug)))
            .stdout(Stdio::null())
            .stderr(out)
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut srv = Srv { child, port: 0, log };
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            // The start line names the ports the server bound.
            if let Some((port, _)) = srv.output().lines().find_map(common::ports) {
                srv.port = port;
                return Ok(srv);
            }
            if let Some(status) = srv.child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("{name} ended ({status}): {}", srv.output()));
            }
            ensure!(Instant::now() < end, "{name} did not start in 60 s: {}", srv.output());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A writer on `dir`: the write log goes to the OS only (the tests kill processes, not the machine).
    fn writer(env: &Env, name: &str, prefix: &str, dir: &Path, args: &[&str]) -> Res<Srv> {
        let dir = dir.to_string_lossy().into_owned();
        Srv::start(env, name, prefix, &[&["--dir", &dir, "--durability", "os"], args].concat())
    }

    fn reader(env: &Env, name: &str, prefix: &str, cache: &Path, args: &[&str]) -> Res<Srv> {
        let cache = cache.to_string_lossy().into_owned();
        Srv::start(env, name, prefix, &[&["--read-only", "--cache-dir", &cache], args].concat())
    }

    fn output(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// SIGKILL: the process ends at once, with no last commit and no last upload.
    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// SIGTERM: the server closes its store and uploads the last commit. Returns its output; Err if it failed.
    fn stop(mut self) -> Res<String> {
        Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().map_err(|e| e.to_string())?;
        let status = self.child.wait().map_err(|e| e.to_string())?;
        let out = self.output();
        ensure!(status.success(), "the server ended with {status}: {out}");
        Ok(out)
    }

    fn get(&self, path: &str) -> Res<Value> {
        let (code, v) = http(self.port, "GET", path, None)?;
        ensure!(code == 200, "GET {path}: {code} {v}");
        Ok(v)
    }

    fn post(&self, path: &str, body: &Value) -> Res<Value> {
        let (code, v) = http(self.port, "POST", path, Some(body))?;
        ensure!(code == 200, "POST {path}: {code} {v}");
        Ok(v)
    }

    fn storage(&self) -> Res<Value> {
        self.get("/v1/storage")
    }

    /// Waits until the writer's newest manifest holds write `seq`.
    fn uploaded(&self, seq: u64) -> Res<()> {
        wait_for(&format!("the upload of write {seq}"), 60, || Ok(self.storage()?["walSeq"].as_u64() >= Some(seq)))
    }
}

/// One HTTP/1.1 request on a new connection. The body of the answer as JSON (`null` if it is not JSON).
fn http(port: u16, method: &str, path: &str, body: Option<&Value>) -> Res<(u16, Value)> {
    let e = |e: std::io::Error| format!("{method} {path} on port {port}: {e}");
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_secs(120))).map_err(e)?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(s, "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).map_err(e)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(e)?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| format!("{method} {path}: no answer"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let code: u16 = head.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| format!("{method} {path}: bad status line"))?;
    let mut rest = &raw[split + 4..];
    let mut out = Vec::new();
    if head.contains("transfer-encoding: chunked") {
        while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
            let n = usize::from_str_radix(String::from_utf8_lossy(&rest[..end]).trim(), 16).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&rest[end + 2..end + 2 + n]);
            rest = &rest[end + 4 + n..];
        }
    } else {
        out.extend_from_slice(rest);
    }
    Ok((code, serde_json::from_slice(&out).unwrap_or(Value::Null)))
}

// ---------- the reference: what the store must hold ----------

/// One accepted write. Each is one request, and one record of the store's write log: write `k` of a store that
/// started empty is record `k`. (The tests check this where no process is killed: `writer_and_reader_agree`.)
#[derive(Clone, Debug)]
enum Op {
    /// New spans of a trace, or new versions of its spans (the server upserts).
    Put { trace: u64, spans: Vec<(u64, String)> },
    Delete { trace: u64 },
    Score { trace: u64, name: String, value: f64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Trace {
    /// Span number -> its input text.
    spans: BTreeMap<u64, String>,
    /// Score name -> value.
    scores: BTreeMap<String, f64>,
}

type State = BTreeMap<u64, Trace>;

fn state(ops: &[Op]) -> State {
    let mut st = State::new();
    for op in ops {
        match op {
            Op::Put { trace, spans } => st.entry(*trace).or_default().spans.extend(spans.iter().cloned()),
            Op::Delete { trace } => drop(st.remove(trace)),
            Op::Score { trace, name, value } => drop(st.entry(*trace).or_default().scores.insert(name.clone(), *value)),
        }
    }
    st
}

fn trace_id(t: u64) -> String {
    format!("{:032x}", t + 1)
}

fn span_id(s: u64) -> String {
    format!("{:016x}", s + 1)
}

fn send(port: u16, op: &Op) -> Res<()> {
    let (path, body) = match op {
        Op::Put { trace, spans } => {
            let spans: Vec<Value> = spans
                .iter()
                .map(|(s, text)| {
                    let at = T0 + (trace * 1000 + s) * 1_000_000;
                    json!({
                        "traceId": trace_id(*trace), "spanId": span_id(*s), "name": format!("step {s}"),
                        "parentSpanId": if *s == 0 { String::new() } else { span_id(0) },
                        "startTimeUnixNano": at.to_string(), "endTimeUnixNano": (at + 5_000_000).to_string(),
                        "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": text}}],
                    })
                })
                .collect();
            ("/v1/traces", json!({"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}))
        }
        Op::Delete { trace } => ("/v1/traces/delete", json!({"traceIds": [trace_id(*trace)]})),
        Op::Score { trace, name, value } => ("/v1/scores", json!({"scores": [{"traceId": trace_id(*trace), "name": name, "value": value, "at": 1}]})),
    };
    let (code, v) = http(port, "POST", path, Some(&body))?;
    ensure!(code == 200, "POST {path}: {code} {v}");
    ensure!(v.get("partialSuccess").is_none(), "POST {path}: spans refused: {v}");
    Ok(())
}

/// A small random number generator: the same writes in every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    /// `bytes` of random words: they do not compress much, so a store has about the size of its text.
    fn text(&mut self, bytes: usize) -> String {
        let mut s = String::with_capacity(bytes + 12);
        while s.len() < bytes {
            for _ in 0..3 + self.below(7) {
                s.push((b'a' + self.below(26) as u8) as char);
            }
            s.push(' ');
        }
        s.pop(); // no space at the end: the server keeps a text as it comes, but the test compares whole texts
        s
    }
}

/// The word that only version `v` of span `s` of trace `t` holds.
fn needle(t: u64, s: u64, v: u64) -> String {
    format!("nd{t}x{s}v{v}")
}

/// Makes the writes of a test. Traces are new, written again (some spans replaced, one added: the old versions
/// become deleted documents in the store), scored, or deleted.
struct Writes {
    rng: Rng,
    next_trace: u64,
    version: u64,
    text_bytes: usize,
    /// The traces that exist, with their span count.
    live: BTreeMap<u64, u64>,
}

impl Writes {
    fn new(seed: u64, text_bytes: usize) -> Writes {
        Writes { rng: Rng(seed | 1), next_trace: 0, version: 0, text_bytes, live: BTreeMap::new() }
    }

    fn put(&mut self, trace: u64, spans: impl Iterator<Item = u64>) -> Op {
        self.version += 1;
        let v = self.version;
        let spans = spans.map(|s| (s, format!("{} {}", needle(trace, s, v), self.rng.text(self.text_bytes)))).collect();
        Op::Put { trace, spans }
    }

    fn new_trace(&mut self) -> Op {
        let (t, n) = (self.next_trace, 2 + self.rng.below(4));
        self.next_trace += 1;
        self.live.insert(t, n);
        self.put(t, 0..n)
    }

    fn any_live(&mut self) -> Option<u64> {
        let i = self.rng.below(self.live.len() as u64) as usize;
        self.live.keys().nth(i).copied()
    }

    fn next(&mut self) -> Op {
        let roll = self.rng.below(100);
        match self.any_live() {
            Some(t) if roll < 25 => {
                // Span 1 again with a new text, and one more span.
                let n = self.live[&t];
                self.live.insert(t, n + 1);
                self.put(t, [1, n].into_iter())
            }
            Some(t) if roll < 33 => {
                self.live.remove(&t);
                Op::Delete { trace: t }
            }
            Some(t) if roll < 43 => {
                self.version += 1;
                Op::Score { trace: t, name: format!("q{}", self.version), value: self.rng.below(100) as f64 / 100.0 }
            }
            _ => self.new_trace(),
        }
    }

    /// After a crash: the traces that exist are those of the writes that survived.
    fn reset(&mut self, st: &State) {
        self.live = st.iter().filter(|(_, t)| !t.spans.is_empty()).map(|(k, t)| (*k, t.spans.keys().max().map_or(0, |m| m + 1))).collect();
    }
}

fn count_of(srv: &Srv, filter: Value) -> Res<u64> {
    srv.post("/v1/count", &json!({"filter": filter}))?["count"].as_u64().ok_or_else(|| "count: no number".into())
}

/// The whole store of `srv` against the reference: both indexes and the saved sums give one span count (so they
/// are at one commit), every trace is there with its span count, no other trace is, and up to `deep` traces are
/// read whole: every span with its text (a replaced version must not come back), every score.
fn check(srv: &Srv, st: &State, deep: usize, what: &str) -> Res<Value> {
    let fail = |m: String| format!("{what}: {m}");
    let want_spans: u64 = st.values().map(|t| t.spans.len() as u64).sum();
    let with_spans: BTreeMap<String, u64> = st.iter().filter(|(_, t)| !t.spans.is_empty()).map(|(k, t)| (trace_id(*k), t.spans.len() as u64)).collect();
    let spans = count_of(srv, json!({})).map_err(fail)?;
    ensure!(spans == want_spans, "{what}: the span index has {spans} spans, the reference has {want_spans}");
    let found = srv.post("/v1/traces/find", &json!({"limit": 10000})).map_err(fail)?;
    let got: BTreeMap<String, u64> =
        found["traces"].as_array().into_iter().flatten().map(|t| (t["traceId"].as_str().unwrap_or("").to_string(), t["spanCount"].as_u64().unwrap_or(0))).collect();
    ensure!(found["count"].as_u64() == Some(with_spans.len() as u64), "{what}: the traces index has {} traces, the reference has {}", found["count"], with_spans.len());
    ensure!(got == with_spans, "{what}: the trace list differs from the reference: {} traces differ", got.iter().filter(|(k, v)| with_spans.get(*k) != Some(v)).count() + with_spans.keys().filter(|k| !got.contains_key(*k)).count());
    let sums = srv.post("/v1/aggregate", &json!({"groupBy": "all", "metrics": ["durationMs"]})).map_err(fail)?;
    let (rows, ms) = sums["rows"].as_array().map_or((0, 0), |r| (r.iter().map(|r| r["count"].as_u64().unwrap_or(0)).sum::<u64>(), r.iter().map(|r| r["sums"][0].as_u64().unwrap_or(0)).sum::<u64>()));
    ensure!(rows == want_spans && ms == 5 * want_spans, "{what}: the saved sums count {rows} spans and {ms} ms, the reference has {want_spans} spans of 5 ms each");
    // Whole traces: all of them, or `deep` of them spread over the store (the newest are always in).
    let step = (st.len() / deep.max(1)).max(1);
    let mut read = 0;
    for (i, (t, want)) in st.iter().enumerate() {
        if i % step != 0 && i + deep / 4 < st.len() {
            continue;
        }
        read += 1;
        let id = trace_id(*t);
        let (code, v) = http(srv.port, "GET", &format!("/v1/traces/{id}"), None).map_err(fail)?;
        let got: BTreeMap<u64, String> = v["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| (u64::from_str_radix(s["spanId"].as_str().unwrap_or("0"), 16).unwrap_or(0).wrapping_sub(1), s["input"].as_str().unwrap_or("").to_string()))
            .collect();
        ensure!(code == if want.spans.is_empty() { 404 } else { 200 }, "{what}: trace {id}: status {code}");
        ensure!(got == want.spans, "{what}: trace {id} has spans {:?}, the reference has {:?} (texts may differ)", got.keys().collect::<Vec<_>>(), want.spans.keys().collect::<Vec<_>>());
        let scores = srv.get(&format!("/v1/traces/{id}/scores")).map_err(fail)?;
        let got: BTreeMap<String, f64> = scores["scores"].as_array().into_iter().flatten().map(|s| (s["name"].as_str().unwrap_or("").to_string(), s["value"].as_f64().unwrap_or(-1.0))).collect();
        ensure!(got == want.scores, "{what}: trace {id} has scores {got:?}, the reference has {:?}", want.scores);
    }
    Ok(json!({"spans": spans, "traces": with_spans.len(), "tracesReadWhole": read}))
}

/// Answers of the query API that a reader and its writer must give alike: counts, a search, the trace list, sums,
/// one whole trace, its scores. `t`: a trace that exists; `gone`: one that was deleted.
fn answers(srv: &Srv, t: u64, gone: u64, word: &str) -> Res<Value> {
    let (code, missing) = http(srv.port, "GET", &format!("/v1/traces/{}", trace_id(gone)), None)?;
    Ok(json!({
        "count": srv.post("/v1/count", &json!({}))?,
        "countWord": srv.post("/v1/count", &json!({"filter": {"text": {"words": word}}}))?,
        "search": srv.post("/v1/search", &json!({"filter": {"text": {"words": word}}, "limit": 10}))?,
        "newest": srv.post("/v1/search", &json!({"limit": 20}))?,
        "findTraces": srv.post("/v1/traces/find", &json!({"limit": 50}))?,
        "aggregate": srv.post("/v1/aggregate", &json!({"groupBy": {"field": "name"}, "metrics": ["inputTokens", "durationMs"]}))?,
        "aggregateAll": srv.post("/v1/aggregate", &json!({"groupBy": "all", "metrics": ["totalTokens"]}))?,
        "trace": srv.get(&format!("/v1/traces/{}", trace_id(t)))?,
        "scores": srv.get(&format!("/v1/traces/{}/scores", trace_id(t)))?,
        "spanList": srv.get(&format!("/v1/traces/{}/spans", trace_id(t)))?,
        "deletedTrace": [json!(code), missing],
    }))
}

/// Every object that the manifests in the bucket name is there, with its size. Returns (manifests, objects named,
/// objects that are delete files).
fn bucket_is_whole(b: &Bucket, only_newest: bool) -> Res<(u64, u64, u64)> {
    let e = |e: Box<dyn std::error::Error + Send + Sync>| e.to_string();
    let manifests = b.manifests().map_err(e)?;
    let have: BTreeMap<String, u64> = b.list("seg").map_err(e)?.into_iter().map(|o| (o.key, o.size)).collect();
    let (mut named, mut dels) = (BTreeSet::new(), 0);
    let from = if only_newest { manifests.len().saturating_sub(1) } else { 0 };
    for (n, _) in &manifests[from..] {
        for (name, at) in b.manifest(*n).map_err(e)?.files {
            ensure!(have.get(&at.key) == Some(&at.size), "manifest {n} names {name} at {} with {} bytes; the bucket has {:?}", at.key, at.size, have.get(&at.key));
            if named.insert(at.key) && name.ends_with(".del") {
                dels += 1;
            }
        }
    }
    Ok((manifests.len() as u64, named.len() as u64, dels))
}

fn dir_bytes(p: &Path) -> u64 {
    std::fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

// ---------- the tests ----------

/// A writer server and a read-only server on its bucket: after a refresh, the read-only server gives the same
/// answers. The cleanup runs often with a grace time of one hour: it must delete nothing. The reader never meets
/// a missing object: a manifest never names an object that is not in the bucket yet.
fn writer_and_reader_agree(env: &Env) -> Res<Value> {
    let p = "agree";
    let w = Srv::writer(env, "agree-w", p, &env.dir("agree-w"), &["--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "1h", "--s3-gc-interval", "200ms"])?;
    let r = Srv::reader(env, "agree-r", p, &env.dir("agree-cache"), &["--s3-refresh", "50ms"])?;
    let bucket = env.bucket(p)?;
    // While the writes run: every manifest that shows up names only objects that are there already.
    let (stop, seen) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let audit = {
        let (bucket, stop, seen) = (bucket.clone(), stop.clone(), seen.clone());
        std::thread::spawn(move || -> Res<()> {
            let mut last = 0;
            while !stop.load(Relaxed) {
                let Some(&(n, _)) = bucket.manifests().map_err(|e| e.to_string())?.last() else { continue };
                if n > last {
                    last = n;
                    let m = bucket.manifest(n).map_err(|e| e.to_string())?;
                    let have: BTreeMap<String, u64> = bucket.list("seg").map_err(|e| e.to_string())?.into_iter().map(|o| (o.key, o.size)).collect();
                    for (name, at) in &m.files {
                        ensure!(have.get(&at.key) == Some(&at.size), "manifest {n} was in the bucket before its file {name} ({})", at.key);
                    }
                    seen.fetch_add(1, Relaxed);
                }
            }
            Ok(())
        })
    };
    let mut writes = Writes::new(11, 300);
    let mut ops = Vec::new();
    let mut reader_states = BTreeSet::new();
    for i in 0..400 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
        if i % 20 == 19 {
            // What the reader shows while the writer goes on is some commit of the writer, whole: both indexes
            // and the saved sums give one span count.
            let spans = count_of(&r, json!({}))?;
            let found = r.post("/v1/traces/find", &json!({"limit": 10000}))?;
            let in_summaries: u64 = found["traces"].as_array().into_iter().flatten().map(|t| t["spanCount"].as_u64().unwrap_or(0)).sum();
            let again = count_of(&r, json!({}))?;
            if spans == again {
                ensure!(in_summaries == spans, "the reader shows {spans} spans, and its trace summaries count {in_summaries}: two commits at once");
                reader_states.insert(spans);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    let st = state(&ops);
    w.uploaded(ops.len() as u64)?;
    // Write k is log record k: the newest manifest holds exactly the writes sent.
    ensure!(w.storage()?["walSeq"] == json!(ops.len()), "{} writes were sent, the manifest holds write {}", ops.len(), w.storage()?["walSeq"]);
    wait_for("the reader to show the newest manifest", 30, || Ok(r.storage()?["walSeq"] == json!(ops.len())))?;
    stop.store(true, Relaxed);
    audit.join().map_err(|_| "the audit thread panicked")??;
    let checked = check(&w, &st, usize::MAX, "writer")?;
    check(&r, &st, usize::MAX, "read-only server")?;
    let live = *st.iter().find(|(_, t)| t.spans.len() > 2 && !t.scores.is_empty()).ok_or("no trace with a score")?.0;
    let gone = ops.iter().find_map(|o| if let Op::Delete { trace } = o { Some(*trace) } else { None }).ok_or("no delete was made")?;
    // A word of the first span of that trace: its needle.
    let word = st[&live].spans[&0].split(' ').next().unwrap_or("").to_string();
    let (a, b) = (answers(&w, live, gone, &word)?, answers(&r, live, gone, &word)?);
    ensure!(a == b, "the read-only server answers differ from the writer's:\nwriter: {a}\nreader: {b}");
    ensure!(a["countWord"]["count"] == json!(1) && a["deletedTrace"][0] == json!(404), "the answers are not what the test expects: {a}");
    // A list goes on from its cursor after the reader moved to a newer manifest: page 2 with the cursor of page 1
    // is the same before and after, because the new traces are all newer than the cursor. (A cursor is a place
    // in the order, not a copy of the data.)
    let mut pages = Vec::new();
    for (path, rows) in [("/v1/search", "spans"), ("/v1/traces/find", "traces")] {
        let page1 = r.post(path, &json!({"limit": 10}))?;
        let cursor = page1["nextCursor"].as_str().ok_or_else(|| format!("{path}: page 1 has no cursor"))?.to_string();
        let page2 = r.post(path, &json!({"limit": 10, "cursor": cursor}))?;
        ensure!(page2[rows].as_array().is_some_and(|a| a.len() == 10), "{path}: page 2 is not 10 rows");
        pages.push((path, rows, page1, cursor, page2));
    }
    let before = r.storage()?["manifest"].as_u64().unwrap_or(0);
    for _ in 0..25 {
        let op = writes.new_trace();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(ops.len() as u64)?;
    wait_for("the reader to show the newest manifest", 30, || Ok(r.storage()?["walSeq"] == json!(ops.len())))?;
    ensure!(r.storage()?["manifest"].as_u64() > Some(before), "the reader did not move to a newer manifest");
    for (path, rows, page1, cursor, page2) in &pages {
        let q = json!({"limit": 10, "cursor": cursor});
        let (again, at_writer) = (r.post(path, &q)?, w.post(path, &q)?);
        ensure!(again[*rows] == page2[*rows] && again["nextCursor"] == page2["nextCursor"], "{path}: page 2 changed after the reader moved to a newer manifest:\nbefore: {}\nafter: {}", page2[*rows], again[*rows]);
        ensure!(again == at_writer, "{path}: page 2 of the reader differs from the writer's");
        ensure!(again[*rows].as_array().into_iter().flatten().all(|row| !page1[*rows].as_array().is_some_and(|p| p.contains(row))), "{path}: a row of page 1 is on page 2");
        // Page 1 itself is new: the 25 new traces are in front.
        let (now, now_w) = (r.post(path, &json!({"limit": 10}))?, w.post(path, &json!({"limit": 10}))?);
        ensure!(now == now_w, "{path}: page 1 of the reader differs from the writer's after the refresh:\nreader: {}\nwriter: {}", now[*rows], now_w[*rows]);
        ensure!(now[*rows] != page1[*rows], "{path}: page 1 did not change after 25 new traces: {}", now[*rows]);
    }
    let st = state(&ops);
    check(&r, &st, usize::MAX, "read-only server after more writes")?;
    // Writes to the read-only server: refused, with the reason.
    for (path, body) in [("/v1/traces", json!({"resourceSpans": []})), ("/v1/scores", json!({"scores": []})), ("/v1/traces/delete", json!({"traceIds": ["x"]})), ("/v1/purge", json!({}))] {
        let (code, v) = http(r.port, "POST", path, Some(&body))?;
        ensure!(code == 405 && v.to_string().contains("read-only"), "the read-only server answered POST {path} with {code} {v}");
    }
    let (ws, rs) = (w.storage()?, r.storage()?);
    ensure!(rs["notFound"] == json!(0), "the reader met {} missing objects, and no object was deleted", rs["notFound"]);
    ensure!(ws["gc"]["runs"].as_u64() > Some(3) && ws["gc"]["deletedFiles"] == json!(0) && ws["gc"]["deletedManifests"] == json!(0), "the cleanup ran with a grace time of 1 h and must delete nothing: {}", ws["gc"]);
    let (manifests, objects, dels) = bucket_is_whole(&bucket, false)?;
    ensure!(manifests == ws["manifest"].as_u64().unwrap_or(0), "{manifests} manifests in the bucket, the writer made {}", ws["manifest"]);
    ensure!(dels > 0, "no manifest named a delete file: the test did not cover them");
    ensure!(seen.load(Relaxed) > 5 && reader_states.len() > 3, "the test saw too little: {} manifests, {} states of the reader", seen.load(Relaxed), reader_states.len());
    let out = w.stop()?;
    ensure!(out.contains("the last commit is in the bucket"), "the writer did not say that its last commit is in the bucket: {out}");
    Ok(json!({"writes": ops.len(), "cursorPagesChecked": pages.len(), "store": checked, "manifests": manifests, "objectsNamed": objects, "deleteFiles": dels, "manifestsAudited": seen.load(Relaxed), "readerStatesSeen": reader_states.len(), "uploads": ws["uploads"], "gcRuns": ws["gc"]["runs"]}))
}

/// The writer is killed (SIGKILL). A new writer on an empty folder has every write that was uploaded. The writes
/// that may be lost are exactly those after the last manifest: the store is the first S writes, where S is the
/// write number in the newest manifest, and S is at least the number the writer had reported as uploaded.
fn killed_writer_restarts_from_bucket(env: &Env) -> Res<Value> {
    let p = "killed";
    let w = Srv::writer(env, "killed-w1", p, &env.dir("killed-1"), &["--s3-upload-interval", "300ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(23, 200);
    let mut ops = Vec::new();
    for _ in 0..150 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(150)?;
    // More writes, accepted (HTTP 200), then the kill before the next upload has them all.
    for _ in 0..40 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    let reported = w.storage()?["walSeq"].as_u64().unwrap_or(0);
    w.kill();
    // Without --s3-take-over the lease of the dead writer still holds.
    let refused = Srv::writer(env, "killed-w2", p, &env.dir("killed-2"), &["--s3-lease", "4s"]).err().ok_or("a new writer started while the lease was fresh")?;
    ensure!(refused.contains("another writer may hold"), "the refusal does not say why: {refused}");
    let w2 = Srv::writer(env, "killed-w2", p, &env.dir("killed-2"), &["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "4s"])?;
    ensure!(w2.output().contains("was empty: the store is downloaded"), "the new writer did not say that it downloaded the store: {}", w2.output());
    // S: the write number of the manifest that the new writer started from. (Not read from the bucket right after
    // the kill: a PUT that the dead writer had sent can still arrive in MinIO a moment later.)
    let s = w2.storage()?["walSeq"].as_u64().ok_or("no walSeq")? as usize;
    ensure!(s >= 150 && s as u64 >= reported && s <= ops.len(), "the new writer starts at write {s}; {reported} was reported as uploaded, {} were accepted", ops.len());
    ensure!(s < ops.len(), "every write was uploaded before the kill: the test lost nothing, so it shows nothing. Make the kill earlier.");
    let bucket = env.bucket(p)?;
    // Exactly the first S writes: nothing after them, nothing less.
    let checked = check(&w2, &state(&ops[..s]), usize::MAX, "the new writer")?;
    // It goes on as the writer: new writes are uploaded.
    ops.truncate(s);
    writes.reset(&state(&ops));
    for _ in 0..30 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.uploaded(ops.len() as u64)?;
    check(&w2, &state(&ops), usize::MAX, "the new writer after more writes")?;
    bucket_is_whole(&bucket, true)?;
    w2.stop()?;
    Ok(json!({"accepted": 190, "reportedUploadedBeforeKill": reported, "inNewestManifest": s, "lost": 190 - s, "store": checked}))
}

/// One writer at a time. A second writer is refused while the first holds the lease, also when the first is
/// idle (it renews the lease). With `--s3-take-over` the second starts, and the first is fenced: it answers
/// writes with 503 and says why, and its reads still work.
fn second_writer_is_refused_then_takes_over(env: &Env) -> Res<Value> {
    let p = "two";
    let lease = ["--s3-upload-interval", "200ms", "--s3-lease", "3s"];
    let w1 = Srv::writer(env, "two-w1", p, &env.dir("two-1"), &lease)?;
    let mut writes = Writes::new(31, 200);
    let mut ops = Vec::new();
    for _ in 0..60 {
        let op = writes.next();
        send(w1.port, &op)?;
        ops.push(op);
    }
    w1.uploaded(60)?;
    let refused = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &lease).err().ok_or("a second writer started on the prefix of a live writer")?;
    ensure!(refused.contains("another writer may hold") && refused.contains("--s3-take-over"), "the refusal does not say why: {refused}");
    // Idle for longer than the lease: the first writer keeps its lease fresh.
    std::thread::sleep(Duration::from_millis(4500));
    let renewals = w1.storage()?["leaseRenewals"].as_u64().unwrap_or(0);
    let refused = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &lease).err().ok_or("a second writer started when the first was idle for longer than the lease")?;
    ensure!(refused.contains("another writer may hold"), "the refusal does not say why: {refused}");
    ensure!(renewals >= 2, "the idle writer renewed its lease {renewals} times in 4.5 s (lease 3 s)");
    ensure!(!env.dir("two-2").join("meta.json").exists(), "the refused writer left a store in its folder");
    // Take over.
    let w2 = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &[&lease[..], &["--s3-take-over"]].concat())?;
    let (e1, e2) = (w1.storage()?["writerEpoch"].as_u64().unwrap_or(0), w2.storage()?["writerEpoch"].as_u64().unwrap_or(0));
    ensure!(e2 == e1 + 1, "writer epochs: the first has {e1}, the one that took over has {e2}");
    check(&w2, &state(&ops), usize::MAX, "the writer that took over")?;
    wait_for("the first writer to see that it is fenced", 20, || Ok(w1.storage()?["fenced"].is_string()))?;
    let why = w1.storage()?["fenced"].as_str().unwrap_or("").to_string();
    ensure!(why.contains("fenced") && why.contains(&format!("epoch {e2}")), "the fenced writer does not say who took the store: {why}");
    for (path, body) in [
        ("/v1/traces", json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": trace_id(900_000), "spanId": span_id(0), "name": "x", "startTimeUnixNano": T0.to_string(), "endTimeUnixNano": T0.to_string()}]}]}]})),
        ("/v1/scores", json!({"scores": [{"traceId": "x", "name": "q", "value": 1.0, "at": 1}]})),
        ("/v1/traces/delete", json!({"traceIds": [trace_id(0)]})),
        ("/v1/purge", json!({})),
    ] {
        let (code, v) = http(w1.port, "POST", path, Some(&body))?;
        ensure!(code == 503 && v.to_string().contains("fenced"), "the fenced writer answered POST {path} with {code} {v}");
    }
    check(&w1, &state(&ops), 50, "reads of the fenced writer")?;
    // The new writer writes; the bucket follows it, not the fenced one.
    for _ in 0..40 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.uploaded(ops.len() as u64)?;
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    ensure!(m.writer_epoch == e2 && m.wal_seq == ops.len() as u64, "the newest manifest is of epoch {} with write {}; expected epoch {e2} and write {}", m.writer_epoch, m.wal_seq, ops.len());
    let manifest_of_fenced = w1.storage()?["manifest"].as_u64().unwrap_or(0);
    std::thread::sleep(Duration::from_millis(2000));
    ensure!(w1.storage()?["manifest"].as_u64() == Some(manifest_of_fenced), "the fenced writer made another manifest");
    bucket_is_whole(&bucket, true)?;
    // The fenced writer's folder: it may not come back as the writer (its store and the bucket differ now).
    let fenced_out = w1.stop().err().unwrap_or_default();
    ensure!(fenced_out.contains("fenced"), "the fenced writer ended without saying that its last commit is not in the bucket: {fenced_out}");
    let again = Srv::writer(env, "two-w1-again", p, &env.dir("two-1"), &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("the folder of the fenced writer became the writer again")?;
    ensure!(again.contains("another writer") && again.contains("empty --dir"), "the refusal does not say what to do: {again}");
    w2.stop()?;
    Ok(json!({"leaseRenewalsWhileIdle": renewals, "epochs": [e1, e2], "writes": ops.len()}))
}

/// `traces` new traces. With long texts: a store that a reader with a small cache cannot hold. Returns the writes.
fn fill(w: &Srv, writes: &mut Writes, traces: usize) -> Res<Vec<Op>> {
    let mut ops = Vec::new();
    for _ in 0..traces {
        let op = writes.new_trace();
        send(w.port, &op)?;
        ops.push(op);
    }
    Ok(ops)
}

/// The cleanup and a slow reader. The reader holds an old manifest for longer than the grace time (it never
/// refreshes on its own here), and the writer's cleanup deletes the files of that manifest. The reader's next
/// queries then meet missing objects. Each answer must be right: the answer of the old manifest (when the cache
/// had all it needed) or the answer of the newest one (after the retry). Never an error, never another answer.
fn gc_and_a_slow_reader(env: &Env) -> Res<Value> {
    let p = "slow";
    let w = Srv::writer(env, "slow-w", p, &env.dir("slow-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "2s", "--s3-gc-grace", "2s", "--s3-gc-interval", "300ms"])?;
    let mut writes = Writes::new(41, 2000);
    let mut ops = fill(&w, &mut writes, 500)?;
    w.uploaded(ops.len() as u64)?;
    let old = state(&ops);
    // A cache of 1 MB and blocks of 16 KB: the reader cannot keep the store, so later queries must fetch.
    let r = Srv::reader(env, "slow-r", p, &env.dir("slow-cache"), &["--s3-refresh", "1d", "--cache-mb", "1", "--cache-block-kb", "16"])?;
    let held = r.storage()?["manifest"].as_u64().ok_or("the reader shows no manifest")?;
    let bucket = env.bucket(p)?;
    let held_keys: BTreeSet<String> = bucket.manifest(held).map_err(|e| e.to_string())?.files.into_values().map(|at| at.key).collect();
    // The queries, and their answers on the old manifest.
    let probes: Vec<u64> = (0..500).step_by(7).collect();
    let word = |st: &State, t: u64| st.get(&t).and_then(|tr| tr.spans.get(&0)).map(|s| s.split(' ').nth(3).unwrap_or("").to_string());
    let words: Vec<String> = probes.iter().filter_map(|t| word(&old, *t)).collect();
    let ask = |srv: &Srv, w: &str| -> Res<Value> { Ok(json!([srv.post("/v1/count", &json!({"filter": {"text": {"words": w}}}))?, srv.post("/v1/search", &json!({"filter": {"text": {"words": w}}, "limit": 5}))?])) };
    let before: Vec<Value> = words.iter().map(|x| ask(&w, x)).collect::<Res<_>>()?;
    ensure!(r.storage()?["cache"]["evicted"].as_u64() > Some(0) || r.storage()?["cache"]["bytes"].as_u64() < Some(4 << 20), "the reader's cache is not small");
    // The writer moves on: every old trace is deleted, new ones come, and the bytes of the deleted ones go.
    for t in old.keys() {
        let op = Op::Delete { trace: *t };
        send(w.port, &op)?;
        ops.push(op);
    }
    writes.live.clear();
    ops.extend(fill(&w, &mut writes, 150)?);
    w.post("/v1/purge", &json!({}))?;
    w.uploaded(ops.len() as u64)?;
    let new = state(&ops);
    // Longer than the grace time: the cleanup deletes what only the old manifests name.
    wait_for("the cleanup to delete the files of the reader's manifest", 60, || {
        let have: BTreeSet<String> = bucket.list("seg").map_err(|e| e.to_string())?.into_iter().map(|o| o.key).collect();
        Ok(held_keys.iter().all(|k| !have.contains(k)))
    })?;
    ensure!(bucket.manifests().map_err(|e| e.to_string())?.iter().all(|m| m.0 != held), "the cleanup left manifest {held}, older than the grace time");
    let (manifests, _, _) = bucket_is_whole(&bucket, false)?; // what is left is whole
    let s = r.storage()?;
    ensure!(s["manifest"].as_u64() == Some(held) && s["refreshes"] == json!(0), "the reader moved on by itself: the test needs it on manifest {held}: {s}");
    let after: Vec<Value> = words.iter().map(|x| ask(&w, x)).collect::<Res<_>>()?;
    let (mut stale, mut fresh) = (0, 0);
    for (i, x) in words.iter().enumerate() {
        let got = ask(&r, x).map_err(|e| format!("the slow reader failed a query after the cleanup: {e}"))?;
        if got == after[i] {
            fresh += 1;
        } else if got == before[i] && r.storage()?["manifest"].as_u64() == Some(held) {
            stale += 1; // the cache had every block of this query: the answer of the manifest it holds
        } else {
            return Err(format!("the slow reader gave a wrong answer for {x:?}: {got}\nold manifest: {}\nnewest: {}", before[i], after[i]));
        }
    }
    let s = r.storage()?;
    ensure!(s["notFound"].as_u64() > Some(0) && s["retries"].as_u64() > Some(0), "no query of the reader met a deleted object: the test did not test the retry: {s}");
    ensure!(s["manifest"].as_u64() > Some(held), "the reader is still on manifest {held} after its retry");
    // From now on it is on the newest manifest: the whole store is right.
    check(&r, &new, 100, "the slow reader after its retry")?;
    let ws = w.storage()?;
    w.stop()?;
    Ok(json!({"heldManifest": held, "filesOfHeldManifest": held_keys.len(), "queries": words.len(), "answersOfHeldManifest": stale, "answersOfNewestManifest": fresh,
        "readerNotFound": s["notFound"], "readerRetries": s["retries"], "gcDeletedFiles": ws["gc"]["deletedFiles"], "gcDeletedManifests": ws["gc"]["deletedManifests"], "manifestsLeft": manifests}))
}

/// The cache dir of a read-only server stays under its limit (plus one block) while queries run, and the answers
/// stay right.
fn cache_stays_under_its_limit(env: &Env) -> Res<Value> {
    let p = "cache";
    let w = Srv::writer(env, "cache-w", p, &env.dir("cache-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(53, 2000);
    let ops = fill(&w, &mut writes, 600)?;
    w.uploaded(ops.len() as u64)?;
    let st = state(&ops);
    let (limit, block) = (1u64 << 20, 16u64 << 10);
    let cache = env.dir("cache-cache");
    let r = Srv::reader(env, "cache-r", p, &cache, &["--cache-mb", "1", "--cache-block-kb", "16", "--s3-refresh", "200ms"])?;
    // Looks at the folder all the time while the queries run.
    let (stop, max) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let watch = {
        let (stop, max, cache) = (stop.clone(), max.clone(), cache.clone());
        std::thread::spawn(move || {
            let mut looks = 0u64;
            while !stop.load(Relaxed) {
                max.fetch_max(dir_bytes(&cache), Relaxed);
                looks += 1;
            }
            looks
        })
    };
    let checked = check(&r, &st, usize::MAX, "the reader with a small cache");
    let mut same = 0;
    for t in (0..600).step_by(5) {
        let word = st[&t].spans[&0].split(' ').nth(2).unwrap_or("").to_string();
        let q = json!({"filter": {"text": {"words": word}}, "limit": 5});
        ensure!(r.post("/v1/search", &q)? == w.post("/v1/search", &q)?, "the reader with a small cache gave another answer for {word:?}");
        same += 1;
    }
    stop.store(true, Relaxed);
    let looks = watch.join().map_err(|_| "the watch thread panicked")?;
    let checked = checked?;
    let s = r.storage()?;
    let note = std::fs::metadata(cache.join("cache.json")).map_or(0, |m| m.len());
    let max = max.load(Relaxed);
    ensure!(s["fetchedBytes"].as_u64() > Some(3 * limit) && s["cache"]["evicted"].as_u64() > Some(0), "the queries fetched too little to fill a cache of {limit} bytes: {s}");
    ensure!(max <= limit + block + note, "the cache dir held {max} bytes; the limit is {limit}, a block is {block}");
    ensure!(looks > 100, "the folder was looked at only {looks} times");
    w.stop()?;
    Ok(json!({"limitBytes": limit, "blockBytes": block, "mostBytesInCacheDir": max, "fetchedBytes": s["fetchedBytes"], "evictedBlocks": s["cache"]["evicted"], "searchesCompared": same, "store": checked, "looksAtTheFolder": looks}))
}

/// What a cold query costs in requests: a new read-only server with an empty cache dir. For each query, the GETs
/// and the bytes it fetched the first time, and the second time (which must fetch nothing: the blocks are in the
/// cache). Counts only. The store is small (a few MB): a block of 256 KB is a large share of each file here, so
/// these counts say little about a large store. `S3_COLD_RESULT=<file>` writes them to a file.
fn cold_queries_count_requests(env: &Env) -> Res<Value> {
    let p = "cold";
    let w = Srv::writer(env, "cold-w", p, &env.dir("cold-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(97, 2000);
    let ops = fill(&w, &mut writes, 600)?;
    w.uploaded(ops.len() as u64)?;
    let st = state(&ops);
    w.stop()?; // the last commit and its merges are in the bucket: the store does not change under the counts
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    let w = Srv::writer(env, "cold-w2", p, &env.dir("cold-w"), &["--s3-lease", "30s"])?; // the answers to compare with
    // No refresh by the timer (a refresh is a LIST request), and the default blocks and limit.
    let r = Srv::reader(env, "cold-r", p, &env.dir("cold-cache"), &["--s3-refresh", "1d"])?;
    let counts = |s: &Value| (s["requests"].as_u64().unwrap_or(0), s["fetchedBytes"].as_u64().unwrap_or(0), s["cache"]["hits"].as_u64().unwrap_or(0), s["cache"]["misses"].as_u64().unwrap_or(0));
    let open = counts(&r.storage()?);
    let t = *st.keys().nth(300).ok_or("no trace")?;
    let word = st[&t].spans[&0].split(' ').nth(4).unwrap_or("").to_string();
    let phrase = st[&t].spans[&1].split(' ').skip(5).take(3).collect::<Vec<_>>().join(" ");
    let queries: Vec<(&str, &str, String, Value)> = vec![
        ("count of all spans", "POST", "/v1/count".into(), json!({})),
        ("count of the spans with one word", "POST", "/v1/count".into(), json!({"filter": {"text": {"words": word}}})),
        ("count of the spans with a phrase of 3 words", "POST", "/v1/count".into(), json!({"filter": {"text": {"phrase": phrase}}})),
        ("the 10 newest spans with one word", "POST", "/v1/search".into(), json!({"filter": {"text": {"words": word}}, "limit": 10})),
        ("the 20 newest spans", "POST", "/v1/search".into(), json!({"limit": 20})),
        ("the 50 newest traces", "POST", "/v1/traces/find".into(), json!({"limit": 50})),
        ("sums of all spans (the saved sums)", "POST", "/v1/aggregate".into(), json!({"groupBy": "all", "metrics": ["totalTokens", "durationMs"]})),
        ("sums by span name (reads columns of every span)", "POST", "/v1/aggregate".into(), json!({"groupBy": {"field": "name"}, "metrics": ["durationMs"]})),
        ("one trace, every span with its text", "GET", format!("/v1/traces/{}", trace_id(t)), Value::Null),
        ("the span list of one trace, no text", "GET", format!("/v1/traces/{}/spans", trace_id(t)), Value::Null),
    ];
    let ask = |srv: &Srv, method: &str, path: &str, body: &Value| if method == "GET" { srv.get(path) } else { srv.post(path, body) };
    let mut rows = Vec::new();
    for (what, method, path, body) in &queries {
        let c0 = counts(&r.storage()?);
        let first = ask(&r, method, path, body)?;
        let c1 = counts(&r.storage()?);
        let second = ask(&r, method, path, body)?;
        let c2 = counts(&r.storage()?);
        let want = ask(&w, method, path, body)?;
        ensure!(first == want && second == want, "{what}: the read-only server's answer differs from the writer's");
        ensure!(c2.0 == c1.0 && c2.1 == c1.1, "{what}: the second run sent {} requests; its blocks are in the cache", c2.0 - c1.0);
        rows.push(json!({"query": what, "first": {"requests": c1.0 - c0.0, "bytes": c1.1 - c0.1, "blocksFromCache": c1.2 - c0.2, "blocksFetched": c1.3 - c0.3},
            "second": {"requests": c2.0 - c1.0, "bytes": c2.1 - c1.1, "blocksFromCache": c2.2 - c1.2}}));
    }
    ensure!(rows[1]["first"]["requests"].as_u64() > Some(0), "the first word query fetched nothing: the store is too small for this test");
    let s = r.storage()?;
    let out = json!({
        "test": "cold_queries_count_requests", "what": "a new read-only magpie-server on a bucket, empty cache dir; requests (GET and LIST) and bytes per query, first and second run. Counts, no times",
        "minio": "localhost; says nothing about real S3", "limits": "one small store: with 256 KB blocks the open fetches a large share of it",
        "store": {"spans": st.values().map(|t| t.spans.len()).sum::<usize>(), "traces": st.len(), "files": m.files.len(), "bytes": m.bytes()},
        "blockBytes": s["cache"]["blockBytes"], "open": {"requests": open.0, "bytes": open.1},
        "queries": rows, "atTheEnd": {"requests": s["requests"], "fetchedBytes": s["fetchedBytes"], "cacheBytes": s["cache"]["bytes"], "cacheBlocks": s["cache"]["blocks"]},
    });
    if let Some(path) = std::env::var_os("S3_COLD_RESULT") {
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
    }
    w.stop()?;
    Ok(json!({"open": out["open"], "storeBytes": m.bytes(), "queries": rows.len(), "requestsOfAllFirstRuns": rows.iter().map(|q| q["first"]["requests"].as_u64().unwrap_or(0)).sum::<u64>(), "fetchedBytesAtTheEnd": s["fetchedBytes"]}))
}

/// The rules for a folder that has a store already (README "S3": "The folder and the bucket").
fn a_folder_and_its_bucket(env: &Env) -> Res<Value> {
    let p = "folder";
    let lease = ["--s3-upload-interval", "200ms", "--s3-lease", "30s"];
    let d1 = env.dir("folder-1");
    let w = Srv::writer(env, "folder-w", p, &d1, &lease)?;
    let mut writes = Writes::new(67, 200);
    let mut ops = Vec::new();
    for _ in 0..80 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(40)?;
    w.kill();
    // The same folder again, at once, with no take-over: it owns the lease. Nothing is lost: the write log is
    // on the disk, and what was not uploaded is uploaded now.
    let w = Srv::writer(env, "folder-w-again", p, &d1, &lease)?;
    check(&w, &state(&ops), usize::MAX, "the same folder after a kill")?;
    w.uploaded(80)?;
    // A second process on the same folder is refused, and does not fence the first.
    let second = Srv::writer(env, "folder-w-twice", p, &d1, &lease).err().ok_or("two servers ran on one folder")?;
    ensure!(second.contains("another process"), "the refusal does not say why: {second}");
    for _ in 0..10 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    ensure!(w.storage()?["fenced"].is_null(), "the writer was fenced by a second process on its own folder");
    let out = w.stop()?;
    ensure!(out.contains("the last commit is in the bucket"), "no last upload at the stop: {out}");
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    ensure!(m.wal_seq == 90, "the newest manifest holds write {} after a clean stop; 90 were accepted", m.wal_seq);
    // A folder with a store that never was in this bucket: refused.
    let other = env.dir("folder-other");
    let o = Srv::writer(env, "folder-other", "folder-other-prefix", &other, &lease)?;
    send(o.port, &Op::Put { trace: 1, spans: vec![(0, "another store".into())] })?;
    o.stop()?;
    let refused = Srv::writer(env, "folder-other-2", p, &other, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder with another store became the writer of the prefix")?;
    ensure!(refused.contains("was not uploaded to") && refused.contains("empty --dir"), "the refusal does not say what to do: {refused}");
    // The disk is put back to an older state: a copy of the folder, made while the writer runs and is idle; the
    // same writer then writes more. On the copy, the newest manifest is by the folder's own writer, but newer.
    let w = Srv::writer(env, "folder-w-3", p, &d1, &lease)?;
    w.uploaded(90)?;
    std::thread::sleep(Duration::from_millis(700)); // the commit timer and merges are quiet
    let backup = env.dir("folder-1-backup");
    ensure!(Command::new("cp").arg("-R").arg(&d1).arg(&backup).status().is_ok_and(|s| s.success()), "cp failed");
    for _ in 0..20 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.stop()?;
    let old = Srv::writer(env, "folder-backup", p, &backup, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder that is older than the bucket became the writer")?;
    ensure!(old.contains("is older than") && old.contains("empty --dir"), "the refusal does not say what to do: {old}");
    // Another folder takes the store (empty folder: from the bucket) and writes. The first folder is then refused.
    let d2 = env.dir("folder-2");
    let w2 = Srv::writer(env, "folder-w2", p, &d2, &[&lease[..], &["--s3-take-over"]].concat())?;
    check(&w2, &state(&ops), usize::MAX, "an empty folder, from the bucket")?;
    for _ in 0..10 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.stop()?;
    let refused = Srv::writer(env, "folder-w-4", p, &d1, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder became the writer again after another folder wrote")?;
    ensure!(refused.contains("another writer") && refused.contains("empty --dir"), "the refusal does not say what to do: {refused}");
    // A download that did not finish (the marker is left): the next start downloads again.
    let d3 = env.dir("folder-3");
    std::fs::create_dir_all(&d3).map_err(|e| e.to_string())?;
    std::fs::write(d3.join("s3-restoring"), b"").map_err(|e| e.to_string())?;
    std::fs::write(d3.join("meta.json"), b"half").map_err(|e| e.to_string())?;
    let w3 = Srv::writer(env, "folder-w3", p, &d3, &[&lease[..], &["--s3-take-over"]].concat())?;
    let checked = check(&w3, &state(&ops), usize::MAX, "a folder with a download that did not finish")?;
    w3.stop()?;
    Ok(json!({"writes": ops.len(), "store": checked}))
}

/// Kills the writer at a random moment while it takes writes and uploads, again and again. After each kill a new
/// writer starts on an empty folder, from the bucket. Its store must be exactly the first S writes, where S is the
/// write number in the newest manifest: both indexes at that one commit, every trace whole. And S is at least
/// what the dead writer had reported as uploaded, and at most what was sent.
fn crash_loop(env: &Env) -> Res<Value> {
    let p = "crash";
    let kills: usize = std::env::var("S3_CRASH_KILLS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let bucket = env.bucket(p)?;
    let args = ["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "3s", "--s3-gc-interval", "500ms"];
    let mut writes = Writes::new(79, 400);
    let mut ops: Vec<Op> = Vec::new();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut rounds = Vec::new();
    let (mut lost_total, mut in_flight_kept, mut moved) = (0usize, 0, 0);
    // What the last kill left open: the writes accepted since the round's start, the write with no answer, and
    // the write number that the dead writer had reported as uploaded.
    let mut open: Option<(Vec<Op>, Option<Op>, u64)> = None;
    for round in 0..=kills {
        let dir = env.dir(&format!("crash-{round}"));
        let w = Srv::writer(env, &format!("crash-w{round}"), p, &dir, &args).map_err(|e| format!("round {round}: the writer did not start from the bucket: {e}"))?;
        // S: the write number of the manifest that this writer started from. (Not read from the bucket right after
        // the kill: a PUT that the dead writer had sent can still arrive in MinIO a moment later.)
        let s = w.storage()?["walSeq"].as_u64().ok_or("no walSeq")? as usize;
        if let Some((accepted, sent, reported)) = open.take() {
            let before = ops.len();
            ops.extend(accepted);
            ensure!(s as u64 >= reported, "round {round}: the dead writer reported write {reported} as uploaded, the new writer starts at write {s}");
            // A write that was sent and has no answer may be in the store or not.
            ensure!(s <= ops.len() + usize::from(sent.is_some()), "round {round}: the new writer starts at write {s}, but only {} were sent", ops.len() + usize::from(sent.is_some()));
            if s > ops.len() {
                ops.extend(sent);
                in_flight_kept += 1;
            }
            let lost = ops.len() - s;
            ops.truncate(s);
            lost_total += lost;
            moved += usize::from(s > before);
            rounds.push(json!({"kill": round, "acceptedBeforeTheKill": s + lost - before, "inTheStoreAfter": s, "reportedUploaded": reported, "acceptedButNotUploaded": lost}));
        }
        ensure!(s == ops.len(), "round {round}: the store starts at write {s}, the reference has {}", ops.len());
        let st = state(&ops);
        let checked = check(&w, &st, 300, &format!("round {round}, after {round} kills"))?;
        if let Some(last) = rounds.last_mut() {
            last["store"] = checked.clone();
        }
        if round == kills {
            bucket_is_whole(&bucket, true)?;
            w.stop()?;
            break;
        }
        writes.reset(&st);
        // One thread sends writes, one after another. `sent` is the write that has no answer yet.
        let acked: Arc<Mutex<(Vec<Op>, Option<Op>)>> = Arc::new(Mutex::new((Vec::new(), None)));
        let stop = Arc::new(AtomicBool::new(false));
        let sender = {
            let (acked, stop, port) = (acked.clone(), stop.clone(), w.port);
            let mut local = std::mem::replace(&mut writes, Writes::new(1, 1));
            std::thread::spawn(move || {
                while !stop.load(Relaxed) {
                    let op = local.next();
                    acked.lock().unwrap().1 = Some(op.clone());
                    if send(port, &op).is_err() {
                        break; // the server is dead: this write has no answer
                    }
                    let mut a = acked.lock().unwrap();
                    a.0.push(op);
                    a.1 = None;
                }
                local
            })
        };
        // The kill comes at a random time; until then, note what the writer says it has uploaded.
        // Not before some writes are accepted (10 to 70), however slow the machine is; not later than 10 s.
        let (life, at_least) = (Duration::from_millis(150 + rng.below(1400)), 10 + rng.below(60) as usize);
        let (born, mut reported) = (Instant::now(), ops.len() as u64);
        while (born.elapsed() < life || acked.lock().unwrap().0.len() < at_least) && born.elapsed() < Duration::from_secs(10) {
            if let Ok(s) = w.storage() {
                reported = reported.max(s["walSeq"].as_u64().unwrap_or(0));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        w.kill();
        stop.store(true, Relaxed);
        writes = sender.join().map_err(|_| "the sender thread panicked")?;
        let (accepted, sent) = std::mem::take(&mut *acked.lock().unwrap());
        open = Some((accepted, sent, reported));
    }
    ensure!(moved >= kills / 2, "the store grew in only {moved} of {kills} rounds: the kills came too early to test uploads");
    let out = json!({
        "test": "crash_loop", "what": "kill -9 of the writer server at a random moment, then a new writer on an empty folder from the bucket; its store is compared with the first S accepted writes (S: the write number of the manifest it started from)",
        "minio": "localhost; says nothing about real S3", "kills": kills, "writesInTheStoreAtTheEnd": ops.len(),
        "acceptedWritesLostWithTheDisk": lost_total, "roundsWhereTheStoreGrew": moved, "writesWithNoAnswerThatWereInTheStore": in_flight_kept,
        "wrongStores": 0, "kills_detail": rounds,
    });
    if let Some(path) = std::env::var_os("S3_CRASH_RESULT") {
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
    }
    Ok(json!({"kills": kills, "writesInTheStoreAtTheEnd": ops.len(), "acceptedWritesLostWithTheDisk": lost_total, "roundsWhereTheStoreGrew": moved}))
}

type Test = fn(&Env) -> Res<Value>;

/// A download from the bucket (`magpie_s3::restore`, the function that a start on an empty folder uses) into a
/// folder that a store has open as a writer is refused and changes nothing. It once ran: it put the `meta.json` of
/// the manifest over the one of the live store, and a commit of that store was gone after a crash.
fn a_download_needs_the_folder(env: &Env) -> Res<Value> {
    let p = "download";
    let d = env.dir("download-1");
    let w = Srv::writer(env, "download-w", p, &d, &["--s3-upload-interval", "200ms", "--s3-lease", "30s"])?;
    let mut writes = Writes::new(71, 50);
    for _ in 0..20 {
        send(w.port, &writes.next())?;
    }
    w.uploaded(20)?;
    w.stop()?;
    let b = env.bucket(p)?;
    let (m, _) = b.newest().map_err(|e| e.to_string())?.ok_or("the writer left no manifest")?;
    // The folder as a plain store (no bucket), open as a writer, with one more commit.
    let opts = magpiedb::Options { commit_interval: None, durability: magpiedb::Durability::Os, ..Default::default() };
    let st = magpiedb::Store::open(&d, opts.clone()).map_err(|e| e.to_string())?;
    st.write(vec![magpiedb::Span::new("plain-trace", "s", "k", 1)]).map_err(|e| e.to_string())?;
    st.commit().map_err(|e| e.to_string())?;
    let metas = |d: &Path| [std::fs::read(d.join("meta.json")), std::fs::read(d.join("traces").join("meta.json"))].map(|r| r.unwrap_or_default());
    let before = metas(&d);
    let refused = magpie_s3::restore(&b, &d, &m).err().ok_or("a download ran into a folder that a store has open as a writer")?.to_string();
    ensure!(refused.contains("another writer"), "the refusal does not say why: {refused}");
    ensure!(metas(&d) == before && !d.join("s3-restoring").exists(), "a refused download changed the folder"); // no commit runs: no merge saves a meta.json in between
    ensure!(st.get_trace("plain-trace").map_err(|e| e.to_string())?.len() == 1, "the live store lost its commit");
    st.close().map_err(|e| e.to_string())?;
    // With no store open, the same call downloads into a new folder, and the folder opens as the store of the manifest.
    let d2 = env.dir("download-2");
    magpie_s3::restore(&b, &d2, &m).map_err(|e| e.to_string())?;
    // A folder that is a store is never written over, also when no store is open on it: the look at the folder and
    // the download are one step under the lock.
    let again = magpie_s3::restore(&b, &d, &m).err().ok_or("a download ran over a store")?.to_string();
    ensure!(again.contains("is not empty") && metas(&d) == before, "a download into a store: {again}");
    // A folder with a download that did not finish (its mark is there) is not a store: a plain open is refused,
    // so nothing can be committed into it that the next try of the download would write over. The download runs
    // again on it and ends it.
    std::fs::write(d2.join("s3-restoring"), b"").map_err(|e| e.to_string())?;
    let unfinished = magpiedb::Store::open(&d2, opts.clone()).err().ok_or("a store opened on a download that did not finish")?.to_string();
    ensure!(unfinished.contains("did not finish"), "the refusal does not say why: {unfinished}");
    magpie_s3::restore(&b, &d2, &m).map_err(|e| e.to_string())?;
    ensure!(!d2.join("s3-restoring").exists(), "the download that ran again left its mark");
    let copy = magpiedb::Store::open(&d2, opts).map_err(|e| e.to_string())?;
    let spans = copy.span_count();
    ensure!(spans > 0 && copy.get_trace("plain-trace").map_err(|e| e.to_string())?.is_empty(), "the download is not the store of the manifest: {spans} spans");
    copy.close().map_err(|e| e.to_string())?;
    Ok(json!({"spans_in_the_download": spans}))
}

// ---------- the door (gate D, docs/DESIGN-UPGRADE.md A3) ----------

fn s(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Every file and folder under `d`: the bytes of a file, None for a folder. Empty when `d` is not there.
fn tree(d: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&p) else { continue };
        for e in list.flatten() {
            let rel = e.path().strip_prefix(d).unwrap().to_path_buf();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(e.path());
                out.insert(rel, None);
            } else if let Ok(b) = std::fs::read(e.path()) {
                out.insert(rel, Some(b));
            }
        }
    }
    out
}

/// What differs between two looks at a folder, but for the empty lock files that an open may make (A-I3).
fn changes(before: &BTreeMap<PathBuf, Option<Vec<u8>>>, after: &BTreeMap<PathBuf, Option<Vec<u8>>>) -> Vec<String> {
    let lock = |p: &PathBuf, v: &Option<Vec<u8>>| [".magpie-writer.lock", "s3-writer.lock"].iter().any(|l| p == Path::new(l)) && v.as_ref().is_some_and(|b| b.is_empty());
    let mut out: Vec<String> = before
        .iter()
        .filter_map(|(p, v)| match after.get(p) {
            None => Some(format!("{} is gone", p.display())),
            Some(w) if w != v => Some(format!("{} changed", p.display())),
            _ => None,
        })
        .collect();
    out.extend(after.iter().filter(|(p, v)| !before.contains_key(*p) && !lock(p, v)).map(|(p, _)| format!("{} is new", p.display())));
    out
}

/// The compatibility number in the payload of a `meta.json`.
fn number_of(meta: &str) -> u64 {
    let m: Value = serde_json::from_str(meta).unwrap();
    serde_json::from_str::<Value>(m["payload"].as_str().unwrap()).unwrap()["schema_version"].as_u64().unwrap()
}

/// The same `meta.json` with `n` as the number in its payload.
fn with_number(meta: &str, n: u64) -> String {
    let mut m: Value = serde_json::from_str(meta).unwrap();
    let mut p: Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["schema_version"] = n.into();
    m["payload"] = p.to_string().into();
    m.to_string()
}

fn store_opts() -> magpiedb::Options {
    magpiedb::Options { commit_interval: None, durability: magpiedb::Durability::Os, ..Default::default() }
}

/// A store of three traces in the bucket under `prefix`, written and uploaded by a writer of this process on `dir`.
fn bucket_store(env: &Env, prefix: &str, dir: &Path) -> Res<magpie_s3::Manifest> {
    let b = env.bucket(prefix)?;
    let p = magpie_s3::prepare(&b, dir, magpie_s3::WriterOptions { take_over: true, ..Default::default() }).map_err(s)?;
    let st = magpiedb::Store::open(dir, store_opts()).map_err(s)?;
    let up = p.attach(&st).map_err(s)?;
    st.write((1..=3).map(|i| magpiedb::Span::new(&format!("door-{i}"), "r", "agent_run", i))).map_err(s)?;
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    Ok(b.newest().map_err(s)?.ok_or("no manifest")?.0)
}

/// The manifest after `m` as a later build would make it: the same files, and the number `n` in both payloads.
fn later_manifest(b: &Bucket, m: &magpie_s3::Manifest, n: u64) -> Res<magpie_s3::Manifest> {
    let later = magpie_s3::Manifest {
        n: m.n + 1,
        writer_epoch: m.writer_epoch + 1,
        writer_id: "a-later-build".into(),
        spans_meta: with_number(&m.spans_meta, n),
        traces_meta: with_number(&m.traces_meta, n),
        ..m.clone()
    };
    ensure!(b.put_manifest(&later).map_err(s)?, "manifest {} is there already", later.n);
    Ok(later)
}

fn names_both(e: &str, later: u64, r: u64) -> bool {
    e.contains(&format!("format version {later}")) && e.contains(&format!("format version {r}"))
}

/// `prepare`, the start of the S3 writer, changes nothing for a store it refuses (finding 5 of the review of the
/// upgrade design): (a) a folder with a store of a later build: no note, no claim (the local door is its first
/// step); (b) an empty folder and a manifest of a later build: no download, no claim (the door on the manifest);
/// (c) the manifest of its SECOND round is of a later build: no claim either (the door in every round).
fn prepare_changes_nothing_for_a_store_it_refuses(env: &Env) -> Res<Value> {
    // (a) The folder made the store of the bucket; then a later build changed it (its record says so).
    let d = env.dir("door-a");
    let m = bucket_store(env, "door-a", &d)?;
    let r = number_of(&m.spans_meta);
    std::fs::write(d.join("store.json"), format!(r#"{{"format":"magpie-store","compat":{}}}"#, r + 1)).map_err(s)?;
    std::fs::create_dir_all(d.join("spool")).map_err(s)?;
    std::fs::write(d.join("spool").join("00000000000000000099.log"), b"spans of the run before").map_err(s)?;
    let b = env.bucket("door-a")?;
    let (before, listed) = (tree(&d), b.manifests().map_err(s)?);
    let e = Srv::writer(env, "door-a", "door-a", &d, &[]).err().ok_or("a writer started on a store of a later build")?;
    ensure!(names_both(&e, r + 1, r), "(a) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a) the refused writer changed the folder: {changed:?}");
    ensure!(b.manifests().map_err(s)? == listed, "(a) the refused writer made a manifest");
    // The same folder and a prefix with no store: no note, no manifest.
    let b2 = env.bucket("door-a2")?;
    let e = magpie_s3::prepare(&b2, &d, magpie_s3::WriterOptions::default()).err().ok_or("(a2) prepare took a store of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "(a2) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a2) prepare changed the folder: {changed:?}");
    ensure!(b2.manifests().map_err(s)?.is_empty(), "(a2) prepare made a manifest");
    // (a3) The release fixture of a later build (testdata/stores/v13-newer, D255), on a prefix with no store.
    let d = env.dir("door-a3");
    ensure!(Command::new("cp").arg("-R").arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores/v13-newer")).arg(&d).status().is_ok_and(|x| x.success()), "cp failed");
    let before = tree(&d);
    let b3 = env.bucket("door-a3")?;
    let e = magpie_s3::prepare(&b3, &d, magpie_s3::WriterOptions::default()).err().ok_or("(a3) prepare took the newer fixture")?.to_string();
    ensure!(names_both(&e, u64::from(u32::MAX), r), "(a3) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a3) prepare changed the newer fixture: {changed:?}");
    ensure!(b3.manifests().map_err(s)?.is_empty(), "(a3) prepare made a manifest");
    // (b) An empty folder, and the newest manifest is of a later build.
    let m = bucket_store(env, "door-b", &env.dir("door-b0"))?;
    let b = env.bucket("door-b")?;
    later_manifest(&b, &m, r + 1)?;
    let listed = b.manifests().map_err(s)?;
    let d = env.dir("door-b");
    let e = Srv::writer(env, "door-b", "door-b", &d, &["--s3-take-over"]).err().ok_or("a writer took a store of a later build")?;
    ensure!(names_both(&e, r + 1, r), "(b) the error does not name both versions: {e}");
    let changed = changes(&BTreeMap::new(), &tree(&d));
    ensure!(changed.is_empty(), "(b) the refused writer changed the empty folder: {changed:?}");
    ensure!(b.manifests().map_err(s)? == listed, "(b) the refused writer made a manifest");
    // (c) The first round sees this build's manifest; a later build makes the next number before the claim.
    let m = bucket_store(env, "door-c", &env.dir("door-c0"))?;
    let b = env.bucket("door-c")?;
    let d = env.dir("door-c");
    {
        let (b, m) = (b.clone(), m.clone());
        *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = Some(Box::new(move || {
            let _ = later_manifest(&b, &m, r + 1);
        }));
    }
    let res = magpie_s3::prepare(&b, &d, magpie_s3::WriterOptions { take_over: true, ..Default::default() });
    *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = None;
    let e = res.err().ok_or("(c) prepare took the store after a later build made the next manifest")?.to_string();
    ensure!(names_both(&e, r + 1, r), "(c) the error does not name both versions: {e}");
    let numbers: Vec<u64> = b.manifests().map_err(s)?.iter().map(|x| x.0).collect();
    ensure!(numbers.last() == Some(&(m.n + 1)), "(c) a claim was made after the manifest of a later build: {numbers:?}");
    let opened = magpiedb::Store::open(&d, store_opts()).err().map(|e| e.to_string());
    ensure!(opened.as_ref().is_some_and(|e| e.contains("did not finish")), "(c) the download of the first round opened as a store: {opened:?}");
    Ok(json!({"refused": 5}))
}

/// `magpie_s3::restore` on a manifest of a later build refuses before the first byte: the folder is not even made.
fn restore_refuses_before_the_first_byte(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-d", &env.dir("door-d0"))?;
    let r = number_of(&m.spans_meta);
    let b = env.bucket("door-d")?;
    let later = later_manifest(&b, &m, r + 1)?;
    let d = env.dir("door-d");
    let e = magpie_s3::restore(&b, &d, &later).err().ok_or("a restore ran on a manifest of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error does not name both versions: {e}");
    let changed = changes(&BTreeMap::new(), &tree(&d));
    ensure!(changed.is_empty() && !d.exists(), "the refused restore changed the folder: {changed:?}");
    Ok(json!({}))
}

/// A reader that finds a manifest of a later build keeps the manifest it shows, answers from it, and its status
/// says why. A new reader of that bucket is refused, and makes no cache dir.
fn a_reader_keeps_its_manifest_and_says_why(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-r", &env.dir("door-r0"))?;
    let r = number_of(&m.spans_meta);
    let b = env.bucket("door-r")?;
    let reader = magpie_s3::Reader::open(&b, &env.dir("door-r-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let store = reader.store().map_err(s)?;
    let spans = store.span_count();
    later_manifest(&b, &m, r + 1)?;
    let e = reader.refresh(&store).err().ok_or("the reader moved to a manifest of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error does not name both versions: {e}");
    ensure!(reader.manifest() == m.n, "the reader shows manifest {}, not {}", reader.manifest(), m.n);
    let status = reader.json();
    ensure!(status["refused"].as_str().is_some_and(|why| names_both(why, r + 1, r)), "the status does not say why: {status}");
    ensure!(store.span_count() == spans && spans == 3, "the store has {} spans, not {spans}", store.span_count());
    let cache = env.dir("door-r-cache2");
    let e = magpie_s3::Reader::open(&b, &cache, magpie_s3::ReaderOptions::default()).err().ok_or("a new reader opened a store of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error of the new reader does not name both versions: {e}");
    ensure!(!cache.exists(), "the refused reader made its cache dir");
    Ok(json!({"spans": spans}))
}

/// The flush order of a restore (DESIGN-UPGRADE B9, built in gate D): the mark and its flush come before the first
/// download; `traces/` and the store folder are flushed before the record; the mark goes only after the record. A
/// download that fails in the middle leaves the mark and no record: every open refuses the folder, and a second
/// run finishes it. (The steps are noted by a hook: no power cut is made.)
fn a_restore_keeps_its_mark_until_the_store_is_whole(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-m", &env.dir("door-m0"))?;
    let b = env.bucket("door-m")?;
    let d = env.dir("door-m");
    *magpie_s3::testing::STEPS.lock().unwrap() = Some(Vec::new());
    let res = magpie_s3::restore(&b, &d, &m);
    let steps = magpie_s3::testing::STEPS.lock().unwrap().take().unwrap_or_default();
    res.map_err(s)?;
    let want = [
        "make mark",
        "flush mark",
        "flush folder",
        "download files",
        "write traces/meta.json",
        "write meta.json",
        "flush traces/",
        "flush folder",
        "write record",
        "remove mark",
        "flush folder",
    ];
    ensure!(steps == want, "the steps of a restore: {steps:?}");
    let st = magpiedb::Store::open(&d, store_opts()).map_err(s)?;
    ensure!(st.span_count() == 3, "the restored store has {} spans", st.span_count());
    st.close().map_err(s)?;
    // A download that fails in the middle: one file of the manifest is not in the bucket.
    let mut broken = m.clone();
    let (_, at) = broken.files.iter_mut().find(|(n, _)| !n.ends_with(".del")).ok_or("no file")?;
    at.key = "seg/no-such-writer/no-such-file".into();
    let d = env.dir("door-m2");
    ensure!(magpie_s3::restore(&b, &d, &broken).is_err(), "a download of a missing object did not fail");
    ensure!(d.join("s3-restoring").exists() && !d.join("store.json").exists(), "a failed download: mark {}, record {}", d.join("s3-restoring").exists(), d.join("store.json").exists());
    for read_only in [false, true] {
        let e = magpiedb::Store::open(&d, magpiedb::Options { read_only, ..store_opts() }).err().map(|e| e.to_string());
        ensure!(e.as_ref().is_some_and(|e| e.contains("did not finish")), "read_only {read_only}: a failed download opened: {e:?}");
    }
    magpie_s3::restore(&b, &d, &m).map_err(s)?;
    ensure!(!d.join("s3-restoring").exists() && d.join("store.json").exists(), "the second run did not finish the download");
    let st = magpiedb::Store::open(&d, store_opts()).map_err(s)?;
    ensure!(st.span_count() == 3, "the finished download has {} spans", st.span_count());
    st.close().map_err(s)?;
    Ok(json!({"steps": steps.len()}))
}

const TESTS: &[(&str, Test)] = &[
    ("prepare_changes_nothing_for_a_store_it_refuses", prepare_changes_nothing_for_a_store_it_refuses),
    ("restore_refuses_before_the_first_byte", restore_refuses_before_the_first_byte),
    ("a_reader_keeps_its_manifest_and_says_why", a_reader_keeps_its_manifest_and_says_why),
    ("a_restore_keeps_its_mark_until_the_store_is_whole", a_restore_keeps_its_mark_until_the_store_is_whole),
    ("a_download_needs_the_folder", a_download_needs_the_folder),
    ("writer_and_reader_agree", writer_and_reader_agree),
    ("killed_writer_restarts_from_bucket", killed_writer_restarts_from_bucket),
    ("second_writer_is_refused_then_takes_over", second_writer_is_refused_then_takes_over),
    ("a_folder_and_its_bucket", a_folder_and_its_bucket),
    ("gc_and_a_slow_reader", gc_and_a_slow_reader),
    ("cache_stays_under_its_limit", cache_stays_under_its_limit),
    ("cold_queries_count_requests", cold_queries_count_requests),
    ("crash_loop", crash_loop),
];

fn main() {
    let filter = std::env::args().skip(1).find(|a| !a.starts_with('-')).unwrap_or_default();
    let tests: Vec<&(&str, Test)> = TESTS.iter().filter(|(name, _)| name.contains(&filter)).collect();
    println!("\nrunning {} tests (magpie-server --s3 against a local MinIO)", tests.len());
    let Some(minio) = find_minio() else {
        for (name, _) in &tests {
            println!("test {name} ... SKIPPED");
        }
        println!("\ntest result: SKIPPED. 0 passed; 0 failed; {} skipped: no MinIO binary. Set MINIO_BIN=<path> (how to get it: crates/server/README.md, \"S3\").\n", tests.len());
        std::process::exit(i32::from(std::env::var("S3_TESTS").is_ok_and(|v| v == "require")));
    };
    // For the test's own view of the bucket. No thread runs yet.
    let planted = std::env::var("MAGPIE_S3_PLANT").ok().filter(|b| !b.is_empty());
    // SAFETY: before any other thread of this process starts.
    unsafe {
        std::env::remove_var("MAGPIE_S3_PLANT");
        for (k, v) in [("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")] {
            std::env::set_var(k, v);
        }
    }
    if let Some(bug) = &planted {
        println!("PLANTED BUG in the servers: {bug}. The tests must fail.");
    }
    let env = match Env::start(&minio, planted) {
        Ok(e) => e,
        Err(e) => {
            println!("cannot start MinIO ({}): {e}", minio.display());
            std::process::exit(1);
        }
    };
    let mut failed = Vec::new();
    for (name, test) in &tests {
        match test(&env) {
            Ok(counts) => println!("test {name} ... ok {counts}"),
            Err(e) => {
                println!("test {name} ... FAILED\n---- {name} ----\n{e}\n");
                failed.push(*name);
            }
        }
    }
    drop(env);
    println!("\ntest result: {}. {} passed; {} failed{}\n", if failed.is_empty() { "ok" } else { "FAILED" }, tests.len() - failed.len(), failed.len(), if failed.is_empty() { String::new() } else { format!(": {}", failed.join(", ")) });
    std::process::exit(i32::from(!failed.is_empty()));
}
