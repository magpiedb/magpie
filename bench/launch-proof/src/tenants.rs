//! `tenants`: how many tenants one server takes (one store per tenant, `--tenants-dir`), and where it slows, refuses
//! or breaks. Each step makes new tenants (one write each: a new store), then writes once more to a random sample of
//! the old ones (a store that the open-store limit may have closed must open again). At the end every tenant's store
//! is read back in full: each accepted span there, equal, once, and no span of another tenant.
//!
//! magpie-proof tenants --server <magpie-server> --work <new dir> --out <file.json> [--steps 10,100,300,1000,3000]
//!   [--max-open 100] [--idle-secs 300] [--old-sample 100] [--traces-per-tenant 1] [--spans-per-trace 10]
//!   [--span-bytes 1000] [--clients 16] [--proto http|http-json|grpc] [--server-args ""] [--stop-share 0.5]
//!   [--retries 5] [--seed 1] [--plant none|lost|wrong] [--plant-cross 0|1] [--label TEXT] [--min-free-gb 20]
//!   [--burst 0]
//!   `--burst N`: after the steps, N reads (`GET /v1/storage`) at once of the N tenants used longest ago. Every answer
//!   must be OK or a clear refusal with Retry-After, and every refused tenant must answer at a later try. When N is
//!   over the server's thread room (its start line "About M stores can be open at once"), a `503 THREADS` is a
//!   TARGET: the server closes idle stores first, and a request holds its store only while it runs, so on macOS
//!   (room ~267 stores) 300 reads at once all got 200 (2026-12-05, dry).
//!   `--plant-cross 1`: one request of tenant 1's spans is sent with tenant 0's header and counted nowhere: the check
//!   that no tenant's store holds a span of another tenant must fail.
//!
//! The server runs with `--tenants-dir <work>/tenants --auth trusted-header --max-open-tenants <max-open>
//! --tenant-idle-secs <idle-secs>`; every request names its tenant in `x-magpie-tenant` (gRPC: the metadata key).

use crate::client::{word, Answer, Http};
use crate::common::*;
use crate::gen::{to_json, to_proto, Gen, Shape};
use crate::ingest::split_args;
use crate::load::Proto;
use crate::readback::{read_back, Ledger, State};
use crate::server::{self, version, Server};
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use prost::Message;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The refusals a server with many tenants may give: the open-store limit (`503`, gRPC `UNAVAILABLE`, "N tenant
/// stores are open and all in use; try again": its class is `tenant`, see `client::word`), the thread room (`503
/// THREADS`, D342..D346, ANU-88: no store can open now because the process is at its limit of threads), the write
/// places (`429 BUSY`) and the documented deadlines. Anything else (`cannot open the store`, a 500, no answer, an HTTP
/// 429 or 503 without `Retry-After`) is not a clear refusal.
pub const CLEAR: [&str; 10] = ["503 tenant", "Unavailable tenant", "503 THREADS", "Unavailable THREADS", "429 BUSY", "Unavailable BUSY",
    "503 BODY_TIMEOUT", "DeadlineExceeded TIMEOUT", "503 server", "Unavailable server"];

/// Tenant ids: lower case, 1 to 64 characters (README "Tenants").
pub fn tenant_id(i: usize) -> String {
    format!("t{i:06}")
}

/// The generator of tenant `i`: the run's generator with a tag of its own. Each tenant's trace numbers start at 0, and
/// a span of another tenant is `foreign` in this tenant's read-back: a span in the wrong store.
pub fn tenant_gen(g: &Gen, i: usize) -> Gen {
    let mut t = g.clone();
    t.tag = mix(g.tag ^ mix(i as u64 + 1)) | 1;
    t
}

/// `k` distinct numbers of `0..n`, in random order (a partial Fisher-Yates shuffle).
pub fn sample(rng: &mut Rng, n: usize, k: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let k = k.min(n);
    for i in 0..k {
        let j = i + rng.below((n - i) as u64) as usize;
        v.swap(i, j);
    }
    v.truncate(k);
    v
}

/// How a step that stopped the run failed: the answers that were not OK, by class.
pub fn failure_mode(alive: bool, not_ok: &BTreeMap<String, u64>) -> &'static str {
    if !alive {
        return "crashed: the server process ended";
    }
    let no_answer: u64 = not_ok.iter().filter(|(k, _)| is_no_answer(k)).map(|(_, v)| v).sum();
    let all: u64 = not_ok.values().sum();
    if no_answer * 2 > all {
        "slowed: most answers that were not OK are no answer within the client's time limit"
    } else if not_ok.keys().all(|k| CLEAR.contains(&k.as_str()) || is_no_answer(k)) {
        "refused with a clear error"
    } else {
        "refused with an unclear error"
    }
}

fn is_no_answer(class: &str) -> bool {
    // DeadlineExceeded TIMEOUT is the server's own --body-timeout (a clear refusal); another one is the client's limit
    matches!(class, "NO_ANSWER" | "NO_CONNECTION") || class.ends_with(" transport") || (class.starts_with("DeadlineExceeded") && !class.ends_with("TIMEOUT"))
}

#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

/// `POST /v1/traces` of one tenant, as `client::Http::otlp`, with the class from `client::word`.
async fn send_http(http: &Http, tenant: &str, body: Vec<u8>, json: bool) -> Answer {
    let t = Instant::now();
    let ct = if json { "application/json" } else { "application/x-protobuf" };
    let r = http.c.post(format!("{}/v1/traces", http.base)).header("x-magpie-tenant", tenant).header("content-type", ct).body(body).send().await;
    let ms = || t.elapsed().as_secs_f64() * 1000.0;
    match r {
        Err(_) => Answer { ok: false, class: "NO_ANSWER".into(), refused: false, retry: true, unknown: true, ms: ms() },
        Ok(resp) => {
            let st = resp.status().as_u16();
            // a 429 or 503 tells the client when to send again (the OTLP spec; the server's `retry_after`)
            let no_retry_after = matches!(st, 429 | 503) && resp.headers().get("retry-after").is_none();
            let b = resp.bytes().await.unwrap_or_default();
            let ms = ms();
            if (200..300).contains(&st) {
                return Answer { ok: true, class: "OK".into(), refused: false, retry: false, unknown: false, ms };
            }
            let msg = if json {
                serde_json::from_slice::<Value>(&b).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or_default()
            } else {
                RpcStatus::decode(b.as_ref()).map(|s| s.message).unwrap_or_default()
            };
            let class = format!("{st} {}{}", word(&msg), if no_retry_after { " no-Retry-After" } else { "" });
            Answer { ok: false, class, refused: true, retry: matches!(st, 429 | 502 | 503 | 504), unknown: false, ms }
        }
    }
}

type GrpcClient = TraceServiceClient<tonic::transport::Channel>;

async fn grpc_connect(port: u16) -> Option<GrpcClient> {
    let ch = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}")).ok()?.timeout(Duration::from_secs(300)).connect().await.ok()?;
    Some(TraceServiceClient::new(ch).max_encoding_message_size(usize::MAX).max_decoding_message_size(64 << 20))
}

/// One gRPC export of one tenant (the tenant in the metadata of each request), as `client::Grpc::export`.
async fn send_grpc(c: &mut GrpcClient, tenant: &str, req: ExportTraceServiceRequest) -> Answer {
    let t = Instant::now();
    let mut r = tonic::Request::new(req);
    r.metadata_mut().insert("x-magpie-tenant", tenant.parse().expect("tenant id"));
    let res = c.export(r).await;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    match res {
        Ok(_) => Answer { ok: true, class: "OK".into(), refused: false, retry: false, unknown: false, ms },
        Err(st) => {
            use tonic::Code::*;
            let code = st.code();
            let transport = st.metadata().is_empty() && matches!(code, Unknown | Unavailable | Cancelled) && st.message().contains("transport");
            Answer {
                ok: false,
                class: format!("{code:?} {}", if transport { "transport".into() } else { word(st.message()) }),
                refused: !transport && !matches!(code, DeadlineExceeded | Cancelled | Unknown),
                retry: matches!(code, Cancelled | DeadlineExceeded | Aborted | OutOfRange | Unavailable | DataLoss),
                unknown: transport || matches!(code, DeadlineExceeded | Cancelled | Unknown),
                ms,
            }
        }
    }
}

struct Ctx {
    proto: Proto,
    http: Http,
    grpc_port: u16,
    g: Gen,
    traces: u64,
    retries: u32,
    clients: usize,
    ledgers: Arc<Mutex<Vec<Ledger>>>,
}

#[derive(Clone, Copy)]
struct Job {
    tenant: usize,
    first: u64,
    new: bool,
}

/// One round of writes. Index 0 of each pair: writes to new tenants (a store is made), 1: to old tenants.
#[derive(Default)]
struct Acc {
    requests: u64,
    tries_again: u64,
    classes: BTreeMap<String, u64>,
    /// the try that was accepted, ms
    lat: [Vec<f64>; 2],
    /// from the first try to the accepted answer (with the waits of the tries again), ms
    whole: [Vec<f64>; 2],
    writes: [u64; 2],
    acked: [u64; 2],
    refused: [u64; 2],
    unknown: [u64; 2],
}

/// Writes one request (`traces` new traces) for each job, with `clients` requests at a time. A refused request is sent
/// again as an OTLP SDK does (1 s apart, `retries` times), as `load::run` does.
async fn round(ctx: Arc<Ctx>, jobs: Arc<Vec<Job>>, acc: Arc<Mutex<Acc>>) {
    let idx = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..ctx.clients.min(jobs.len()) {
        let (ctx, jobs, acc, idx) = (ctx.clone(), jobs.clone(), acc.clone(), idx.clone());
        tasks.push(tokio::spawn(async move {
            let mut grpc = None;
            while let Some(job) = jobs.get(idx.fetch_add(1, Ordering::Relaxed)) {
                one(&ctx, &mut grpc, *job, &acc).await;
            }
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
}

async fn one(ctx: &Ctx, grpc: &mut Option<GrpcClient>, job: Job, acc: &Mutex<Acc>) {
    let g = tenant_gen(&ctx.g, job.tenant);
    let id = tenant_id(job.tenant);
    let k = usize::from(!job.new);
    let spans = g.traces(job.first, ctx.traces);
    let (proto_body, json_body) = match ctx.proto {
        Proto::HttpJson => (None, Some(to_json(&g, &spans).into_bytes())),
        _ => (Some(to_proto(&g, &spans)), None),
    };
    drop(spans);
    ctx.ledgers.lock().unwrap()[job.tenant].set(job.first, ctx.traces, g.spans_per_trace, State::Unknown);
    let t0 = Instant::now();
    let mut seen_unknown = false;
    let mut last: Option<Answer> = None;
    for try_no in 0..=ctx.retries {
        if try_no > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let a = match ctx.proto {
            Proto::Http => send_http(&ctx.http, &id, proto_body.as_ref().unwrap().encode_to_vec(), false).await,
            Proto::HttpJson => send_http(&ctx.http, &id, json_body.clone().unwrap(), true).await,
            Proto::Grpc => {
                if grpc.is_none() {
                    *grpc = grpc_connect(ctx.grpc_port).await;
                }
                match grpc.as_mut() {
                    Some(c) => {
                        let a = send_grpc(c, &id, proto_body.clone().unwrap()).await;
                        if a.unknown {
                            *grpc = None; // a new connection for the next try
                        }
                        a
                    }
                    None => Answer { ok: false, class: "NO_CONNECTION".into(), refused: false, retry: true, unknown: true, ms: 0.0 },
                }
            }
        };
        seen_unknown |= a.unknown;
        {
            let mut x = acc.lock().unwrap();
            x.requests += 1;
            if try_no > 0 {
                x.tries_again += 1;
            }
            *x.classes.entry(a.class.clone()).or_default() += 1;
            if a.ok {
                x.lat[k].push(a.ms);
                x.whole[k].push(t0.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let done = a.ok || !a.retry;
        last = Some(a);
        if done {
            break;
        }
    }
    let a = last.expect("one try");
    let st = if a.ok {
        State::Acked
    } else if seen_unknown {
        State::Unknown
    } else {
        State::Refused
    };
    ctx.ledgers.lock().unwrap()[job.tenant].set(job.first, ctx.traces, g.spans_per_trace, st);
    let mut x = acc.lock().unwrap();
    x.writes[k] += 1;
    match st {
        State::Acked => x.acked[k] += 1,
        State::Refused => x.refused[k] += 1,
        _ => x.unknown[k] += 1,
    }
}

/// What `GET /v1/storage` of one tenant says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Count {
    Spans(u64),
    /// 404: the tenant has no store
    NoStore,
    Error,
}

/// `GET /v1/storage` of one tenant as an answer class: `OK`, `NO_ANSWER`, or `<status> <word>` of the query API's
/// `{"error": ...}`, with ` no-Retry-After` when a 429 or 503 lacks the header.
async fn storage_class(h: &Http) -> String {
    let r = h.c.get(format!("{}/v1/storage", h.base)).header("x-magpie-tenant", h.tenant.as_deref().unwrap_or("")).send().await;
    match r {
        Err(_) => "NO_ANSWER".into(),
        Ok(resp) => {
            let st = resp.status().as_u16();
            if (200..300).contains(&st) || st == 404 {
                return "OK".into();
            }
            let no_retry_after = matches!(st, 429 | 503) && resp.headers().get("retry-after").is_none();
            let b = resp.bytes().await.unwrap_or_default();
            let msg = serde_json::from_slice::<Value>(&b).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_default();
            format!("{st} {}{}", word(&msg), if no_retry_after { " no-Retry-After" } else { "" })
        }
    }
}

/// The server's own count of the stores its thread room takes: the start line "About N stores can be open at once"
/// (a WARNING that it writes when `--max-open-tenants` stores would not fit the system's limit of threads).
fn thread_room(log: &std::path::Path) -> Option<u64> {
    let text = std::fs::read_to_string(log).ok()?;
    let i = text.rfind("About ")?;
    text[i + 6..].split_whitespace().next()?.parse().ok()
}

async fn storage_spans(h: &Http) -> Count {
    match h.get("/v1/storage").await {
        Ok((200, v)) => v["spans"].as_u64().map(Count::Spans).unwrap_or(Count::Error),
        Ok((404, _)) => Count::NoStore,
        _ => Count::Error,
    }
}

/// Waits until the tenant's store shows at least `min` spans (its 0.5 s commit timer), at most `max`.
async fn wait_spans(h: &Http, min: u64, max: Duration) -> Count {
    let t = Instant::now();
    loop {
        let c = storage_spans(h).await;
        let enough = match c {
            Count::Spans(n) => n >= min,
            Count::NoStore => min == 0,
            Count::Error => false,
        };
        if enough || t.elapsed() > max {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn count_json(c: Count) -> Value {
    match c {
        Count::Spans(n) => json!(n),
        Count::NoStore => json!("no store (404)"),
        Count::Error => json!("no answer or not 200"),
    }
}

/// The soft and hard limit of open files of this process: the server is its child and starts with the same.
fn nofile() -> Value {
    let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) } != 0 {
        return Value::Null;
    }
    let v = |x: libc::rlim_t| if x == libc::RLIM_INFINITY { json!("unlimited") } else { json!(x as u64) };
    json!({"soft": v(r.rlim_cur), "hard": v(r.rlim_max)})
}

fn sysctl(name: &str) -> Value {
    std::process::Command::new("sysctl")
        .args(["-n", name])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok())
        .map(|n| json!(n))
        .unwrap_or(Value::Null)
}

const SET_HERE: [&str; 6] = ["--dir", "--tenants-dir", "--auth", "--max-open-tenants", "--tenant-idle-secs", "--keys-file"];

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let steps = a.list("steps", "10,100,300,1000,3000")?;
    let max_open = a.u64("max-open", 100)?;
    let idle = a.u64("idle-secs", 300)?;
    let old_sample = a.u64("old-sample", 100)? as usize;
    let traces = a.u64("traces-per-tenant", 1)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let clients = a.u64("clients", 16)? as usize;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let server_args = split_args(&a.str("server-args", ""))?;
    let stop_share = a.f64("stop-share", 0.5)?;
    let retries = a.u64("retries", 5)? as u32;
    let seed = a.u64("seed", 1)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let plant_cross = a.u64("plant-cross", 0)?;
    let label = a.str("label", "");
    let min_free = a.u64("min-free-gb", 20)?;
    let burst = a.u64("burst", 0)? as usize;
    a.finish()?;
    if steps.is_empty() || steps[0] == 0 || steps.windows(2).any(|w| w[1] <= w[0]) {
        return usage("--steps: tenants in all after each step, growing (10,100,300)");
    }
    if *steps.last().unwrap() > 999_999 || traces == 0 || spt == 0 || clients == 0 || max_open == 0 {
        return usage("--steps at most 999999 tenants; --traces-per-tenant, --spans-per-trace, --clients and --max-open not 0");
    }
    if plant == Plant::Refused {
        return usage("--plant refused is a plant of ingest; tenants has none, lost and wrong");
    }
    if plant_cross > 1 || (plant_cross == 1 && steps[0] < 2) {
        return usage("--plant-cross: 0 or 1, and 1 needs 2 tenants in the first step");
    }
    if let Some(f) = server_args.iter().find(|x| SET_HERE.iter().any(|s| x.as_str() == *s || x.starts_with(&format!("{s}=")))) {
        return usage(format!("--server-args: {f} is set by this command (--max-open, --idle-secs)"));
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let tdir = work.join("tenants");
    let mut args: Vec<String> = vec![
        "--tenants-dir".into(),
        tdir.display().to_string(),
        "--auth".into(),
        "trusted-header".into(),
        "--max-open-tenants".into(),
        max_open.to_string(),
        "--tenant-idle-secs".into(),
        idle.to_string(),
    ];
    args.extend(server_args.iter().cloned());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let g = Gen::new(seed, span_bytes, spt, 1_700_000_000_000, Shape::Plain);
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("server_args".into(), json!(args));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("plant_cross".into(), json!(plant_cross == 1));
    head.insert("load1_at_start".into(), json!(load1()));
    // the limits the server process starts with (its parent's: this process)
    let limits = json!({
        "open_files_ulimit_n": nofile(),
        "kern_num_taskthreads": sysctl("kern.num_taskthreads"),
        "kern_maxfilesperproc": sysctl("kern.maxfilesperproc"),
    });
    head.insert("limits".into(), limits.clone());
    head.insert(
        "read_back_scope".into(),
        json!("every tenant written: a full export of its store (x-magpie-tenant), each span compared with the generator, and its GET /v1/storage count; again the count of every tenant after a clean restart"),
    );

    let log = work.join("server.log");
    let mut srv = Server::start(&bin, &args, &log, Duration::from_secs(60))?;
    let ledgers: Arc<Mutex<Vec<Ledger>>> = Arc::new(Mutex::new(Vec::new()));
    let mut nexts: Vec<u64> = Vec::new();
    let mut rng = Rng(mix(seed ^ 0x7E4A_4715));
    let mut records = Vec::new();
    let mut crashed = false;
    let mut stopped_early = None;
    let mut unclear: BTreeMap<String, u64> = BTreeMap::new();
    let mut first_step_ok = None;
    for (si, &total) in steps.iter().enumerate() {
        let total = total as usize;
        let before = nexts.len();
        ledgers.lock().unwrap().resize_with(total, Ledger::default);
        nexts.resize(total, 0);
        let mut job = |i: usize, new: bool| {
            let j = Job { tenant: i, first: nexts[i], new };
            nexts[i] += traces;
            j
        };
        let new_jobs: Vec<Job> = (before..total).map(|i| job(i, true)).collect();
        let old_jobs: Vec<Job> = sample(&mut rng, before, old_sample).into_iter().map(|i| job(i, false)).collect();
        let ctx = Arc::new(Ctx {
            proto,
            http: Http::new(srv.http, Duration::from_secs(300)),
            grpc_port: srv.grpc,
            g: g.clone(),
            traces,
            retries,
            clients,
            ledgers: ledgers.clone(),
        });
        let acc = Arc::new(Mutex::new(Acc::default()));
        let t = Instant::now();
        rt.block_on(round(ctx.clone(), Arc::new(new_jobs.clone()), acc.clone()));
        let new_s = t.elapsed().as_secs_f64();
        let mut alive = srv.alive();
        if alive && !old_jobs.is_empty() {
            rt.block_on(round(ctx, Arc::new(old_jobs.clone()), acc.clone()));
            alive = srv.alive();
        }
        let wall = t.elapsed().as_secs_f64();
        let x = std::mem::take(&mut *acc.lock().unwrap());
        let not_ok: BTreeMap<String, u64> = x.classes.iter().filter(|(k, _)| k.as_str() != "OK").map(|(k, v)| (k.clone(), *v)).collect();
        for (k, v) in &not_ok {
            if !CLEAR.contains(&k.as_str()) {
                *unclear.entry(k.clone()).or_default() += v;
            }
        }
        let not_ok_n: u64 = not_ok.values().sum();
        let share = if x.requests > 0 { not_ok_n as f64 / x.requests as f64 } else { 0.0 };
        if si == 0 {
            first_step_ok = Some((x.requests == new_jobs.len() as u64 && not_ok_n == 0 && x.acked[0] == new_jobs.len() as u64, json!({"requests": x.requests, "answers": x.classes})));
        }
        let fp = srv.footprint();
        let (threads, files) = if alive { (server::threads(srv.pid), server::open_files(srv.pid)) } else { (None, None) };
        let disk = server::dir_bytes(&tdir);
        let mb = |b: u64| b as f64 / 1048576.0;
        eprintln!(
            "magpie-proof tenants: step {} ({} tenants, {} new, {} old written): {} answers, not-ok share {share:.3}, threads {threads:?}; server alive {alive}",
            si + 1,
            total,
            new_jobs.len(),
            old_jobs.len(),
            x.requests
        );
        let sides = |i: usize| {
            json!({
                "writes": x.writes[i], "acked": x.acked[i], "refused_on_every_try": x.refused[i], "no_answer": x.unknown[i],
                "latency_ms_of_the_accepted_try": summary(x.lat[i].clone()),
                "latency_ms_with_tries_again": summary(x.whole[i].clone()),
            })
        };
        records.push(json!({
            "step": si + 1, "tenants": total, "new_tenants": new_jobs.len(), "old_tenants_written": old_jobs.len(),
            "wall_s": wall, "new_tenants_s": new_s,
            "requests": x.requests, "answers": x.classes, "not_ok_answers": not_ok_n, "not_ok_share": share, "tries_again": x.tries_again,
            "first_writes": sides(0), "writes_to_old_tenants": sides(1),
            "server_footprint_mb_now": fp.map(|f| mb(f.0)), "server_footprint_mb_peak": fp.map(|f| mb(f.1)),
            "server_threads": threads, "server_open_files": files,
            "tenants_dir_bytes": disk, "bytes_per_tenant": disk as f64 / total as f64,
            "load1": load1(),
        }));
        if !alive {
            crashed = true;
            stopped_early = Some(json!({"after_step": si + 1, "tenants": total, "why": "the server process ended", "mode": failure_mode(false, &not_ok)}));
            break;
        }
        if share > stop_share {
            stopped_early = Some(json!({
                "after_step": si + 1, "tenants": total, "why": format!("more than {stop_share} of the answers were not OK"),
                "mode": failure_mode(true, &not_ok), "not_ok_answers": not_ok,
            }));
            break;
        }
    }
    checks.add("the server never stopped (no crash)", !crashed, json!({"steps_run": records.len(), "steps_asked": steps.len()}));
    // With more tenants in the first step than --max-open, a clear refusal (the open-store limit) is right there too.
    if steps[0] <= max_open {
        let (ok1, d1) = first_step_ok.expect("one step ran");
        // a target, not an answer check: a refusal here is slow, not wrong (a miss with every answer right is a LOSS)
        checks.add_target("the first step (no more tenants than --max-open): every write accepted at the first try", ok1, d1);
    }
    checks.add("every answer that was not OK is a clear refusal (the open-store limit or BUSY)", unclear.is_empty(), json!({"other_answers": unclear, "clear": CLEAR}));

    // the burst (D342..D346, ANU-88): reads of `--burst` tenants at once, the ones used longest ago (their stores closed
    // by now). Past the server's thread room every open store is in use, so an open past it must be refused with `503
    // THREADS` and Retry-After, never a broken store; each refused tenant then answers at a later try.
    let mut burst_rec = Value::Null;
    if burst > 0 && !crashed {
        let nb = burst.min(nexts.len());
        let room = thread_room(&log);
        let hb = Http::new(srv.http, Duration::from_secs(600));
        let t0 = Instant::now();
        let first: Vec<String> = rt.block_on(futures_util::future::join_all((0..nb).map(|i| {
            let h = hb.with_tenant(&tenant_id(i));
            async move { storage_class(&h).await }
        })));
        let first_ms = t0.elapsed().as_millis() as u64;
        let threads_after = server::threads(srv.pid);
        let mut classes: BTreeMap<String, u64> = BTreeMap::new();
        for c in &first {
            *classes.entry(c.clone()).or_insert(0) += 1;
        }
        // each tenant that was refused: again, 1 s apart (its Retry-After), up to 30 tries
        let mut never_ok = Vec::new();
        for (i, c) in first.iter().enumerate() {
            if c == "OK" {
                continue;
            }
            let h = hb.with_tenant(&tenant_id(i));
            let ok = rt.block_on(async {
                for _ in 0..30 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if storage_class(&h).await == "OK" {
                        return true;
                    }
                }
                false
            });
            if !ok {
                never_ok.push(tenant_id(i));
            }
        }
        let unclear_b: BTreeMap<&String, &u64> = classes.iter().filter(|(k, _)| k.as_str() != "OK" && !CLEAR.contains(&k.as_str())).collect();
        let threads_refused = classes.get("503 THREADS").copied().unwrap_or(0);
        checks.add("every answer of the burst is OK or a clear refusal with Retry-After", unclear_b.is_empty(), json!({"answers": classes}));
        checks.add("every tenant refused in the burst answers at a later try", never_ok.is_empty(),
            json!({"never_ok": never_ok.len(), "first": never_ok.iter().take(10).collect::<Vec<_>>()}));
        if let Some(r) = room.filter(|r| nb as u64 > *r) {
            // a target, not an answer: the server closes the store used longest ago first and refuses only when every
            // open store is in use; a request holds its store only while it runs (an export holds its own commit, not
            // the store), so traffic may never fill the room. Not seen: a LOSS that says so, with every answer checked.
            checks.add_target("past the thread room the burst got 503 THREADS (with Retry-After)", threads_refused > 0,
                json!({"burst": nb, "thread_room_stores": r, "threads_refusals": threads_refused}));
        }
        burst_rec = json!({"tenants": nb, "thread_room_stores": room, "answers": classes, "wall_ms": first_ms,
            "server_threads_after": threads_after, "refused_then_never_ok": never_ok.len()});
        eprintln!("tenants: burst of {nb} reads at once: {classes:?} (thread room: {room:?} stores)");
    }

    // read back: the server (restarted if it crashed: what it accepted must be there)
    if crashed {
        srv = Server::start(&bin, &args, &log, Duration::from_secs(600))?;
    }
    let http = Http::new(srv.http, Duration::from_secs(3600));
    let n = nexts.len();
    let mut ledgers = std::mem::take(&mut *ledgers.lock().unwrap());
    let first_acked = (0..n).find(|&i| ledgers[i].count(State::Acked).0 > 0);
    if plant == Plant::Lost {
        // planted: one trace of the first tenant counted as accepted that was never sent
        ledgers[0].set(nexts[0], 1, spt, State::Acked);
    }
    let planted_wrong = if plant == Plant::Wrong { first_acked } else { None };
    if plant_cross == 1 {
        // planted: spans of tenant 1 (a trace number its ledger never gave out) sent with the header of tenant 0
        let g1 = tenant_gen(&g, 1);
        let body = to_proto(&g1, &g1.traces(nexts[1], 1)).encode_to_vec();
        let a = rt.block_on(send_http(&http, &tenant_id(0), body, false));
        head.insert("plant_cross_answer".into(), json!(a.class));
    }
    let t_rb = Instant::now();
    let per: Vec<(Value, Count)> = rt.block_on(async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut v = Vec::with_capacity(n);
        for (i, l) in ledgers.iter().enumerate() {
            let h = http.with_tenant(&tenant_id(i));
            let gi = tenant_gen(&g, i);
            let (_, acked) = l.count(State::Acked);
            let c = wait_spans(&h, acked, Duration::from_secs(120)).await;
            let expect = |t: u64, s: u32| gi.expected(&gi.span(t, s));
            let mut rb = read_back(&h, &gi, l, &expect, planted_wrong == Some(i)).await;
            // a tenant whose every write was refused has no store: its export is a 404, and that is right
            let nothing_sent = acked == 0 && l.count(State::Unknown).0 == 0;
            if nothing_sent && c == Count::NoStore && rb["export"] == json!("export: status 404") {
                rb["ok"] = json!(true);
                rb["export"] = json!(0);
                rb["no_store"] = json!(true);
            }
            v.push((rb, c));
        }
        v
    });
    let rb_ms = t_rb.elapsed().as_millis() as u64;
    let sum = |f: &str| per.iter().map(|(r, _)| r[f].as_u64().unwrap_or(0)).sum::<u64>();
    let not_ok_tenants: Vec<Value> = per
        .iter()
        .enumerate()
        .filter(|(_, (r, _))| r["ok"] != json!(true))
        .take(10)
        .map(|(i, (r, _))| {
            json!({"tenant": tenant_id(i), "export": r["export"], "missing_spans": r["missing_spans"], "changed_spans": r["changed_spans"],
                "duplicate_spans": r["duplicate_spans"], "refused_or_unsent_but_present": r["refused_or_unsent_but_present"],
                "ids_outside_the_run": r["ids_outside_the_run"], "planted_wrong_at": r["planted_wrong_at"]})
        })
        .collect();
    let bad_tenants = per.iter().filter(|(r, _)| r["ok"] != json!(true)).count();
    let acked_spans: u64 = ledgers.iter().map(|l| l.count(State::Acked).1).sum();
    let rb = json!({
        "tenants": n, "tenants_not_ok": bad_tenants, "first_tenants_not_ok": not_ok_tenants,
        "tenants_with_no_store": per.iter().filter(|(r, _)| r["no_store"] == json!(true)).count(),
        "acked_spans": acked_spans, "spans_read": sum("spans_of_this_run_read"), "foreign_spans": sum("foreign_spans"),
        "missing_spans": sum("missing_spans"), "changed_spans": sum("changed_spans"), "duplicate_spans": sum("duplicate_spans"),
        "bad_lines": sum("bad_lines"), "ids_outside_the_run": sum("ids_outside_the_run"),
        "refused_or_unsent_but_present": sum("refused_or_unsent_but_present"), "unknown_present_spans": sum("unknown_present_spans"),
        "planted_wrong_in": planted_wrong.map(tenant_id), "read_ms": rb_ms,
    });
    checks.add("every tenant's accepted spans read back whole and once from its own store (live server)", n > 0 && bad_tenants == 0, rb.clone());
    let foreign: Vec<Value> =
        per.iter().enumerate().filter(|(_, (r, _))| r["foreign_spans"].as_u64() != Some(0)).take(10).map(|(i, (r, _))| json!({"tenant": tenant_id(i), "foreign_spans": r["foreign_spans"]})).collect();
    checks.add("no tenant's store holds a span of another tenant", foreign.is_empty(), json!({"tenants_with_foreign_spans": foreign, "foreign_spans": sum("foreign_spans")}));
    let exported = |r: &Value| if r["no_store"] == json!(true) { Some(Count::NoStore) } else { r["export"].as_u64().map(Count::Spans) };
    let count_off: Vec<Value> = per
        .iter()
        .enumerate()
        .filter(|(_, (r, c))| exported(r) != Some(*c))
        .take(10)
        .map(|(i, (r, c))| json!({"tenant": tenant_id(i), "storage_spans": count_json(*c), "exported": r["export"]}))
        .collect();
    checks.add("every tenant's span count (GET /v1/storage) equals the spans it exported", count_off.is_empty(), json!({"tenants_off": count_off}));

    // a clean stop and a new start: every tenant has the same count
    let stop1 = srv.stop(Duration::from_secs(600));
    checks.add("the server stops cleanly (exit 0)", stop1["clean"] == json!(true), stop1.clone());
    let per_tenant_bytes: Vec<f64> = (0..n).map(|i| server::dir_bytes(&tdir.join(tenant_id(i))) as f64).collect();
    // a tenant whose every write was refused has no store, so no folder either: a failed open leaves nothing (ANU-88)
    let leftover: Vec<String> = per
        .iter()
        .enumerate()
        .filter(|(i, (r, _))| r["no_store"] == json!(true) && tdir.join(tenant_id(*i)).exists())
        .map(|(i, _)| tenant_id(i))
        .collect();
    checks.add(
        "no folder is left for a tenant that has no store (a failed open leaves nothing)",
        leftover.is_empty(),
        json!({"leftover_folders": leftover.len(), "first": leftover.iter().take(10).collect::<Vec<_>>()}),
    );
    let t = Instant::now();
    let mut srv2 = Server::start(&bin, &args, &log, Duration::from_secs(600))?;
    let restart_ms = t.elapsed().as_millis() as u64;
    let http2 = Http::new(srv2.http, Duration::from_secs(600));
    let after: Vec<Count> = rt.block_on(async {
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            v.push(storage_spans(&http2.with_tenant(&tenant_id(i))).await);
        }
        v
    });
    let moved: Vec<Value> = per
        .iter()
        .zip(&after)
        .enumerate()
        .filter(|(_, ((r, _), c))| exported(r) != Some(**c))
        .take(10)
        .map(|(i, ((r, _), c))| json!({"tenant": tenant_id(i), "after_restart": count_json(*c), "before": r["export"]}))
        .collect();
    checks.add("after a clean restart every tenant has the same spans", moved.is_empty(), json!({"tenants_off": moved}));
    let stop2 = srv2.stop(Duration::from_secs(600));

    let p99_first = records.first().and_then(|r| r["first_writes"]["latency_ms_of_the_accepted_try"]["p99"].as_f64());
    let measured = json!({
        "steps": records,
        "stopped_early": stopped_early,
        "limits": limits,
        "first_write_p99_vs_the_first_step": records.iter().map(|r| {
            let p = r["first_writes"]["latency_ms_of_the_accepted_try"]["p99"].as_f64();
            json!({"tenants": r["tenants"], "ratio": p.zip(p99_first).filter(|(_, b)| *b > 0.0).map(|(a, b)| a / b)})
        }).collect::<Vec<_>>(),
        "tenants_dir_bytes_after_stop": server::dir_bytes(&tdir),
        "bytes_per_tenant_after_stop": summary(per_tenant_bytes),
        "read_back": rb,
        "burst": burst_rec,
        "restart": {"stop_before": stop1, "restart_ms": restart_ms, "stop_after": stop2},
    });
    finish(&out, "tenants", &a, &label, head, &checks, measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tenant_limit_has_a_class() {
        // the server's message (crates/server/src/tenants.rs): its first word is the number
        let m = "10 tenant stores are open and all in use; try again";
        assert_eq!(word(m), "tenant");
        assert_eq!(word("THREADS: the store of this tenant cannot be opened now"), "THREADS");
        assert_eq!(word("BUSY: 16 writes run and 64 wait; send it again later"), "BUSY");
        assert_eq!(word("cannot open the store of tenant \"t1\": x"), "cannot");
        assert_eq!(word(""), "-");
        assert_eq!(word("12 34"), "-");
    }

    #[test]
    fn tenant_ids_are_valid_and_generators_apart() {
        for i in [0, 1, 999_999] {
            let id = tenant_id(i);
            assert!((1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), "{id}");
        }
        let g = Gen::new(1, 100, 3, 0, Shape::Plain);
        let (a, b) = (tenant_gen(&g, 0), tenant_gen(&g, 1));
        assert_ne!(a.tag, b.tag);
        let v = a.span(0, 2);
        // a span of tenant 0 is foreign to tenant 1 and to the run's generator: a read-back sees it as foreign
        assert_eq!(a.decode(&crate::gen::hex(&v.trace_id), &crate::gen::hex(&v.span_id)), Some((0, 2)));
        assert_eq!(b.decode(&crate::gen::hex(&v.trace_id), &crate::gen::hex(&v.span_id)), None);
        assert_eq!(g.decode(&crate::gen::hex(&v.trace_id), &crate::gen::hex(&v.span_id)), None);
    }

    #[test]
    fn a_sample_is_distinct_and_in_range() {
        let mut r = Rng(5);
        let s = sample(&mut r, 50, 20);
        assert_eq!(s.len(), 20);
        let set: std::collections::BTreeSet<_> = s.iter().collect();
        assert_eq!(set.len(), 20);
        assert!(s.iter().all(|x| *x < 50));
        assert_eq!(sample(&mut r, 3, 10).len(), 3);
        assert!(sample(&mut r, 0, 10).is_empty());
    }

    #[test]
    fn failure_modes() {
        let m = |v: &[(&str, u64)]| v.iter().map(|(k, n)| (k.to_string(), *n)).collect::<BTreeMap<_, _>>();
        assert_eq!(failure_mode(false, &m(&[])), "crashed: the server process ended");
        assert_eq!(failure_mode(true, &m(&[("503 tenant", 9), ("429 BUSY", 3)])), "refused with a clear error");
        assert_eq!(failure_mode(true, &m(&[("503 tenant", 9), ("503 cannot", 1)])), "refused with an unclear error");
        assert!(failure_mode(true, &m(&[("NO_ANSWER", 9), ("503 tenant", 1)])).starts_with("slowed"));
        assert!(failure_mode(true, &m(&[("Unavailable transport", 9)])).starts_with("slowed"));
    }
}
