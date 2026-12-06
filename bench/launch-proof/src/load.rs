//! The load: N clients, each with its own connection, each sends one OTLP request at a time (as an SDK's batch
//! exporter does), sends a refused request again when the OTLP spec says so, and records every answer.

use crate::client::{Answer, Grpc, Http};
use crate::common::{summary, Res, Stop};
use crate::gen::{to_json, to_proto, Gen};
use crate::readback::{Ledger, State};
use prost::Message;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proto {
    Http,
    HttpJson,
    Grpc,
}
impl Proto {
    pub fn parse(s: &str) -> Res<Proto> {
        Ok(match s {
            "http" => Proto::Http,
            "http-json" => Proto::HttpJson,
            "grpc" => Proto::Grpc,
            _ => return Err(Stop::Usage(format!("--proto {s:?}: http, http-json or grpc"))),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Proto::Http => "http",
            Proto::HttpJson => "http-json",
            Proto::Grpc => "grpc",
        }
    }
}

#[derive(Clone)]
pub struct LoadCfg {
    pub proto: Proto,
    pub clients: usize,
    /// whole traces per request
    pub batch_traces: u64,
    pub secs: f64,
    /// spans per second for all clients together; None: as fast as the server answers
    pub rate: Option<f64>,
    /// tries after the first one for an answer the spec says to send again (1 s apart, Retry-After: 1)
    pub retries: u32,
    pub tenant: Option<String>,
}

#[derive(Default)]
struct Acc {
    requests: u64,
    ok_requests: u64,
    ok_spans: u64,
    ok_wire_bytes: u64,
    ok_text_bytes: u64,
    tries_again: u64,
    classes: BTreeMap<String, u64>,
    dropped_traces: u64,
    unknown_traces: u64,
    lat_ms: Vec<f64>,
}

/// Where the clients send: the server's ports.
#[derive(Clone)]
pub struct Target {
    pub http: Http,
    pub grpc_port: u16,
}

/// Runs the load for `cfg.secs`. New trace numbers come from `next`; every request's outcome goes into `ledger`.
/// `stop` ends it early (a planned kill). Returns the step record.
pub async fn run(target: &Target, g: &Gen, next: Arc<AtomicU64>, ledger: Arc<Mutex<Ledger>>, cfg: &LoadCfg, stop: Arc<AtomicBool>, server_pid: Option<i32>) -> Value {
    let acc = Arc::new(Mutex::new(Acc::default()));
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_secs_f64(cfg.secs);
    let cpu0 = cpu_secs();
    let server_cpu0 = server_pid.and_then(crate::server::cpu_secs);
    // memory of the server, every 250 ms
    let peak = Arc::new(AtomicU64::new(0));
    let sampling = Arc::new(AtomicBool::new(true));
    let sampler = server_pid.map(|pid| {
        let (peak, on) = (peak.clone(), sampling.clone());
        tokio::spawn(async move {
            while on.load(Ordering::Relaxed) {
                if let Some((now, _)) = crate::server::footprint(pid) {
                    peak.fetch_max(now, Ordering::Relaxed);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
    });
    let spans_per_req = cfg.batch_traces * g.spans_per_trace as u64;
    let gap = cfg.rate.map(|r| Duration::from_secs_f64(spans_per_req as f64 * cfg.clients as f64 / r.max(1e-9)));
    let mut tasks = Vec::new();
    for c in 0..cfg.clients {
        let (target, g, next, ledger, acc, cfg, stop) = (target.clone(), g.clone(), next.clone(), ledger.clone(), acc.clone(), cfg.clone(), stop.clone());
        tasks.push(tokio::spawn(async move {
            let http = match &cfg.tenant {
                Some(t) => target.http.with_tenant(t),
                None => target.http.clone(),
            };
            let mut grpc = None;
            // spread the clients over the first gap
            let mut due = Instant::now() + gap.map(|d| d.mul_f64(c as f64 / cfg.clients as f64)).unwrap_or_default();
            while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                if gap.is_some() {
                    // never sleep past the end of the step (a slow rate has gaps longer than what is left of it)
                    tokio::time::sleep_until(due.min(deadline).into()).await;
                    due += gap.unwrap();
                    if Instant::now() >= deadline || stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
                let first = next.fetch_add(cfg.batch_traces, Ordering::Relaxed);
                let spans = g.traces(first, cfg.batch_traces);
                let text: u64 = spans.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum();
                let n = spans.len() as u64;
                let (proto_body, json_body) = match cfg.proto {
                    Proto::HttpJson => (None, Some(to_json(&g, &spans).into_bytes())),
                    _ => (Some(to_proto(&g, &spans)), None),
                };
                drop(spans);
                let wire = proto_body.as_ref().map(|b| b.encoded_len()).or(json_body.as_ref().map(|b| b.len())).unwrap_or(0) as u64;
                ledger.lock().unwrap().set(first, cfg.batch_traces, g.spans_per_trace, State::Unknown);
                let mut seen_unknown = false;
                let mut last: Option<Answer> = None;
                for try_no in 0..=cfg.retries {
                    if try_no > 0 {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    let a = match cfg.proto {
                        Proto::Http => http.otlp(proto_body.as_ref().unwrap().encode_to_vec(), false).await,
                        Proto::HttpJson => http.otlp(json_body.clone().unwrap(), true).await,
                        Proto::Grpc => {
                            if grpc.is_none() {
                                grpc = Grpc::connect(target.grpc_port, cfg.tenant.clone()).await.ok();
                            }
                            match grpc.as_mut() {
                                Some(gc) => {
                                    let a = gc.export(proto_body.clone().unwrap()).await;
                                    if a.unknown {
                                        grpc = None; // a new connection for the next try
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
                            x.ok_requests += 1;
                            x.ok_spans += n;
                            x.ok_wire_bytes += wire;
                            x.ok_text_bytes += text;
                            x.lat_ms.push(a.ms);
                        }
                    }
                    let done = a.ok || !a.retry || stop.load(Ordering::Relaxed);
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
                ledger.lock().unwrap().set(first, cfg.batch_traces, g.spans_per_trace, st);
                let mut x = acc.lock().unwrap();
                match st {
                    State::Refused => x.dropped_traces += cfg.batch_traces,
                    State::Unknown => x.unknown_traces += cfg.batch_traces,
                    _ => {}
                }
            }
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
    let wall = t0.elapsed().as_secs_f64();
    sampling.store(false, Ordering::Relaxed);
    if let Some(s) = sampler {
        let _ = s.await;
    }
    let cpu = cpu_secs() - cpu0;
    let server_cpu = match (server_cpu0, server_pid.and_then(crate::server::cpu_secs)) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let x = std::mem::take(&mut *acc.lock().unwrap());
    let refused: u64 = x.classes.iter().filter(|(k, _)| k.as_str() != "OK").map(|(_, v)| v).sum();
    json!({
        "proto": cfg.proto.name(), "clients": cfg.clients, "spans_per_request": spans_per_req, "rate_asked": cfg.rate,
        "secs_asked": cfg.secs, "wall_s": wall,
        "requests": x.requests, "ok_requests": x.ok_requests, "answers": x.classes, "not_ok_answers": refused,
        "not_ok_share": if x.requests > 0 { refused as f64 / x.requests as f64 } else { 0.0 },
        "tries_again": x.tries_again, "traces_given_up_refused": x.dropped_traces, "traces_unknown": x.unknown_traces,
        "accepted_spans": x.ok_spans, "accepted_spans_per_s": x.ok_spans as f64 / wall,
        "accepted_wire_mb_per_s": x.ok_wire_bytes as f64 / wall / 1e6, "accepted_text_mb_per_s": x.ok_text_bytes as f64 / wall / 1e6,
        "latency_ms_of_accepted": summary(x.lat_ms),
        "server_peak_footprint_mb": if server_pid.is_some() { json!(peak.load(Ordering::Relaxed) as f64 / 1048576.0) } else { Value::Null },
        "client_cpu_cores": cpu / wall,
        // the server's own CPU in this step (user + system), and per accepted span (includes its commits and merges
        // in the step's time; background work after the step is not in it)
        "server_cpu_s": server_cpu, "server_cpu_cores": server_cpu.map(|c| c / wall),
        "server_cpu_us_per_accepted_span": server_cpu.filter(|_| x.ok_spans > 0).map(|c| c * 1e6 / x.ok_spans as f64),
        "load1": crate::common::load1(),
    })
}

/// CPU seconds of this process (user + system): a load that the client itself limits shows here.
pub fn cpu_secs() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    tv(u.ru_utime) + tv(u.ru_stime)
}
