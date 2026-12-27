//! `killsoak`: hours of load with `kill -9` of the server at random times, a restart on the same store each time, and
//! 0 accepted writes lost. After each kill a cheap check (the restarted store holds at least every span acked so far);
//! at the end a clean stop, a restart and a full read-back: every acked span there, equal, once; no refused span; the
//! spans of requests that got no answer (in flight at a kill) counted, and each such request whole or absent.
//!
//! magpie-proof killsoak --server <magpie-server> --work <new dir> --out <file.json> [--secs 3600]
//!   [--kill-min-secs 30] [--kill-max-secs 120] [--clients 8] [--rate 0 (spans/s; 0: as fast as it goes)]
//!   [--span-bytes 1000] [--batch-traces 5] [--spans-per-trace 10] [--proto http|http-json|grpc]
//!   [--server-args "--durability disk"] [--retries 5] [--seed 1] [--plant none|lost|wrong] [--label TEXT]
//!   [--min-free-gb 20]
//!
//! `--durability disk` and `os` must lose no acked write at a kill of the process (README "--durability"); `none` may,
//! by design, and is refused here: it is not a pass case. `--negative-control 1` runs it anyway, to show that the
//! checks catch a real loss of the real server (such a run is expected to FAIL; the result file says so).

use crate::client::Http;
use crate::common::*;
use crate::gen::{hex, Gen, Shape};
use crate::ingest::split_args;
use crate::load::{self, LoadCfg, Proto, Target};
use crate::readback::{read_back, Ledger, State};
use crate::server::{self, version, Server};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The durability the server will run with (`--durability X` or `--durability=X`; the server's default is `disk`).
pub fn durability(server_args: &[String]) -> String {
    let mut d = "disk".to_string();
    let mut it = server_args.iter();
    while let Some(x) = it.next() {
        if x == "--durability" {
            if let Some(v) = it.next() {
                d = v.clone();
            }
        } else if let Some(v) = x.strip_prefix("--durability=") {
            d = v.to_string();
        }
    }
    d
}

/// The span count in the server's start message: the row "  Data  <dir> (1,234 spans)", or in the start line of 0.1.0:
/// "magpie-server: store <dir>, N spans; ...".
pub fn start_line_spans(text: &str) -> Option<u64> {
    let n = match text.lines().find(|l| l.starts_with("  Data ")) {
        Some(row) => row.rsplit_once(" span")?.0.rsplit_once('(')?.1.replace(',', ""),
        None => text.split_once(" spans; ")?.0.rsplit_once(", ")?.1.to_string(),
    };
    n.parse().ok()
}

/// A kill time in [min, max] seconds, in ms steps.
pub fn kill_after(rng: &mut Rng, min: f64, max: f64) -> f64 {
    let span_ms = ((max - min) * 1000.0).round().max(0.0) as u64;
    min + rng.below(span_ms + 1) as f64 / 1000.0
}

/// Traces with no answer yet among the newest `window` trace numbers of this cycle (`first` .. `next`): requests in
/// flight (each client has one at a time, so they are among the newest).
pub fn in_flight(l: &Ledger, first: u64, next: u64, window: u64) -> u64 {
    let lo = next.saturating_sub(window).max(first);
    (lo..next.min(l.len())).filter(|t| l.state(*t) == State::Unknown).count() as u64
}

/// Requests that got no answer, from the ledger: `load::run` gives each request `batch` trace numbers from one counter
/// that starts at 0, so request k is the traces k*batch .. k*batch+batch, and all of them have one state. Returns the
/// first trace number of each request whose state is Unknown.
pub fn unknown_requests(l: &Ledger, batch: u64) -> Vec<u64> {
    (0..l.len()).step_by(batch as usize).filter(|t| l.state(*t) == State::Unknown).collect()
}

/// Of the requests (first trace numbers) that got no answer: how many are in the store whole, how many not at all, and
/// how many only in part (a write that is not all or nothing). `present[t]`: distinct spans of trace t in the store.
pub fn whole_or_absent(reqs: &[u64], batch: u64, spans_per_trace: u64, present: &BTreeMap<u64, u64>) -> (u64, u64, u64) {
    let (mut whole, mut absent, mut part) = (0, 0, 0);
    for &r in reqs {
        let have: u64 = (r..r + batch).map(|t| present.get(&t).copied().unwrap_or(0)).sum();
        if have == 0 {
            absent += 1;
        } else if have == batch * spans_per_trace {
            whole += 1;
        } else {
            part += 1;
        }
    }
    (whole, absent, part)
}

/// Exports the spans of these traces only (`or` of `traceId` filters, 500 at a time): distinct spans per trace number.
async fn present_spans(http: &Http, g: &Gen, traces: &[u64]) -> Result<BTreeMap<u64, u64>, String> {
    let mut seen: BTreeSet<(u64, u32)> = BTreeSet::new();
    for chunk in traces.chunks(500) {
        let or: Vec<Value> = chunk.iter().map(|t| json!({"traceId": hex(&g.trace_id(*t))})).collect();
        http.export(&json!({"or": or}), |line| {
            if let Ok(v) = serde_json::from_slice::<Value>(line) {
                if let (Some(ti), Some(si)) = (v["traceId"].as_str(), v["spanId"].as_str()) {
                    if let Some(ts) = g.decode(ti, si) {
                        seen.insert(ts);
                    }
                }
            }
        })
        .await?;
    }
    let mut m = BTreeMap::new();
    for (t, _) in seen {
        *m.entry(t).or_insert(0) += 1;
    }
    Ok(m)
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let secs = a.f64("secs", 3600.0)?;
    let kmin = a.f64("kill-min-secs", 30.0)?;
    let kmax = a.f64("kill-max-secs", 120.0)?;
    let clients = a.u64("clients", 8)? as usize;
    let rate = a.f64("rate", 0.0)?;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let batch_traces = a.u64("batch-traces", 5)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let server_args = split_args(&a.str("server-args", "--durability disk"))?;
    let retries = a.u64("retries", 5)? as u32;
    let seed = a.u64("seed", 1)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    let min_free = a.u64("min-free-gb", 20)?;
    let negative = a.u64("negative-control", 0)?;
    a.finish()?;
    if !(secs > 0.0 && kmin > 0.0 && kmax >= kmin) || clients == 0 || batch_traces == 0 || spt == 0 || rate < 0.0 {
        return usage("--secs and --kill-min-secs above 0, --kill-max-secs at least --kill-min-secs; --clients, --batch-traces, --spans-per-trace not 0; --rate 0 or more");
    }
    let dur = durability(&server_args);
    if negative > 1 || (negative == 1 && dur != "none") {
        return usage("--negative-control 1 is only for --server-args \"--durability none\"");
    }
    if dur != "disk" && dur != "os" && negative == 0 {
        return usage(format!("--durability {dur}: only disk and os promise that a kill of the process loses no acked write (README); this is not a pass case"));
    }
    if plant == Plant::Refused {
        return usage("--plant refused is a plant of ingest; killsoak has none, lost and wrong");
    }
    if server_args.iter().any(|x| x == "--dir" || x.starts_with("--dir=") || x == "--tenants-dir" || x.starts_with("--tenants-dir=")) {
        return usage("--server-args: the store folder is set by this command (<work>/store)");
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let store = work.join("store");
    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    args.extend(server_args.iter().cloned());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let g = Gen::new(seed, span_bytes, spt, 1_700_000_000_000, Shape::Plain);
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("server_args".into(), json!(args));
    head.insert("durability".into(), json!(dur));
    if negative == 1 {
        head.insert("negative_control".into(), json!("durability none: acked writes after the last commit may be lost at a kill; this run must FAIL when a kill loses one"));
    }
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));

    let log = work.join("server.log");
    let next = Arc::new(AtomicU64::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let mut rng = Rng(mix(seed ^ 0x0C11_1A9E));
    let t0 = Instant::now();
    let mut srv = Server::start(&bin, &args, &log, Duration::from_secs(60))?;
    let mut cycles: Vec<Value> = Vec::new();
    let mut restarts_ms: Vec<f64> = Vec::new();
    let mut kills = 0u64;
    let mut kills_in_flight = 0u64;
    let mut lost_after_kill: Vec<Value> = Vec::new();
    let mut too_many_after_kill: Vec<Value> = Vec::new();
    let mut ended_by_itself: Option<Value> = None;
    let mut no_restart: Option<Value> = None;
    let mut peak_mb = 0f64;
    loop {
        let remaining = secs - t0.elapsed().as_secs_f64();
        if remaining <= 0.5 {
            break;
        }
        let kill_in = kill_after(&mut rng, kmin, kmax);
        let kill = kill_in < remaining;
        let target = Target { http: Http::new(srv.http, Duration::from_secs(300)), grpc_port: srv.grpc };
        let stop = Arc::new(AtomicBool::new(false));
        // with a kill the load runs until the stop flag; without, to the end of the soak
        let cfg = LoadCfg { proto, clients, batch_traces, secs: if kill { remaining + 3600.0 } else { remaining }, rate: (rate > 0.0).then_some(rate), retries, tenant: None };
        let cycle_first = next.load(Ordering::Relaxed);
        let (g2, next2, ledger2, stop2, pid) = (g.clone(), next.clone(), ledger.clone(), stop.clone(), srv.pid);
        let handle = rt.spawn(async move { load::run(&target, &g2, next2, ledger2, &cfg, stop2, Some(pid)).await });
        let mut cycle = Map::new();
        cycle.insert("cycle".into(), json!(cycles.len() + 1));
        cycle.insert("started_at_s".into(), json!(t0.elapsed().as_secs_f64()));
        if kill {
            std::thread::sleep(Duration::from_secs_f64(kill_in));
            // the kill must hit requests in flight: wait (at most 5 s) until a recent request of this cycle has no
            // answer yet (`load::run` marks a request Unknown before it sends it, and Acked/Refused at its answer)
            let tw = Instant::now();
            let in_flight = loop {
                let c = in_flight(&ledger.lock().unwrap(), cycle_first, next.load(Ordering::Relaxed), clients as u64 * batch_traces * 4);
                if c > 0 || tw.elapsed() > Duration::from_secs(5) {
                    break c;
                }
                std::thread::sleep(Duration::from_micros(500));
            };
            let waited_ms = tw.elapsed().as_secs_f64() * 1000.0;
            let alive = srv.alive();
            let fp = srv.footprint();
            srv.kill9();
            stop.store(true, Ordering::Relaxed);
            let rec = rt.block_on(handle).map_err(|e| Stop::Setup(format!("the load task failed: {e}")))?;
            if !alive {
                ended_by_itself.get_or_insert(json!({"cycle": cycles.len() + 1, "at_s": t0.elapsed().as_secs_f64()}));
            }
            kills += 1;
            kills_in_flight += u64::from(in_flight > 0);
            if let Some(p) = rec["server_peak_footprint_mb"].as_f64() {
                peak_mb = peak_mb.max(p);
            }
            cycle.insert("killed_after_s".into(), json!(kill_in));
            cycle.insert("server_alive_before_the_kill".into(), json!(alive));
            cycle.insert("traces_in_flight_at_the_kill".into(), json!(in_flight));
            cycle.insert("waited_ms_for_a_request_in_flight".into(), json!(waited_ms));
            cycle.insert("server_footprint_mb_peak_lifetime".into(), json!(fp.map(|f| f.1 as f64 / 1048576.0)));
            cycle.insert("load".into(), rec);
            // the restart, on the same store
            let t = Instant::now();
            match Server::start(&bin, &args, &log, Duration::from_secs(600)) {
                Ok(s) => srv = s,
                Err(e) => {
                    let m = match e {
                        Stop::Setup(m) | Stop::Usage(m) => m,
                    };
                    no_restart = Some(json!({"cycle": cycles.len() + 1, "why": m}));
                    cycles.push(Value::Object(cycle));
                    break;
                }
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            restarts_ms.push(ms);
            let start_spans = start_line_spans(&srv.start_line);
            let (acked, unknown) = {
                let l = ledger.lock().unwrap();
                (l.count(State::Acked).1, l.count(State::Unknown).1)
            };
            let h = Http::new(srv.http, Duration::from_secs(300));
            let storage = rt.block_on(h.get("/v1/storage")).ok().and_then(|(_, v)| v["spans"].as_u64());
            let lost = !(start_spans.is_some_and(|n| n >= acked) && storage.is_some_and(|n| n >= acked));
            let detail = json!({"cycle": cycles.len() + 1, "acked_spans_so_far": acked, "unknown_spans_so_far": unknown, "start_line_spans": start_spans, "storage_spans": storage});
            if lost {
                lost_after_kill.push(detail.clone());
            }
            if storage.is_some_and(|n| n > acked + unknown) {
                too_many_after_kill.push(detail.clone());
            }
            cycle.insert("restart_ms".into(), json!(ms));
            cycle.insert("after_restart".into(), detail);
            cycle.insert("store_bytes".into(), json!(server::dir_bytes(&store)));
            eprintln!(
                "magpie-proof killsoak: cycle {}: killed after {kill_in:.1} s with {in_flight} traces in flight; restart {ms:.0} ms; acked {acked}, store {storage:?}",
                cycles.len() + 1
            );
        } else {
            let rec = rt.block_on(handle).map_err(|e| Stop::Setup(format!("the load task failed: {e}")))?;
            if let Some(p) = rec["server_peak_footprint_mb"].as_f64() {
                peak_mb = peak_mb.max(p);
            }
            cycle.insert("killed_after_s".into(), Value::Null);
            cycle.insert("load".into(), rec);
            let alive = srv.alive();
            if !alive {
                ended_by_itself.get_or_insert(json!({"cycle": cycles.len() + 1, "at_s": t0.elapsed().as_secs_f64()}));
            }
            cycle.insert("server_alive_at_the_end".into(), json!(alive));
            eprintln!("magpie-proof killsoak: cycle {}: the last part, no kill; server alive {alive}", cycles.len() + 1);
        }
        cycles.push(Value::Object(cycle));
    }
    let soak_s = t0.elapsed().as_secs_f64();
    checks.add("the server never ended by itself (only by the planned kills)", ended_by_itself.is_none(), json!({"first": ended_by_itself}));
    checks.add("the server started again after every kill", no_restart.is_none(), json!({"failed": no_restart, "restarts": restarts_ms.len()}));
    checks.add("at least one kill hit requests in flight", kills_in_flight > 0, json!({"kills": kills, "kills_with_requests_in_flight": kills_in_flight}));
    checks.add(
        "after every kill the restarted store holds every span acked so far (start line and GET /v1/storage)",
        lost_after_kill.is_empty() && kills > 0,
        json!({"kills": kills, "cycles_short": lost_after_kill}),
    );
    checks.add("after every kill the store holds no more spans than were sent (acked + no answer)", too_many_after_kill.is_empty(), json!({"cycles_over": too_many_after_kill}));

    // the end: a clean stop, a new start, a full read-back
    let stop1 = if no_restart.is_none() { srv.stop(Duration::from_secs(600)) } else { json!({"how": "no server: it did not start again"}) };
    checks.add("the server stops cleanly at the end (exit 0)", stop1["clean"] == json!(true), stop1.clone());
    let t = Instant::now();
    let mut srv2 = Server::start(&bin, &args, &log, Duration::from_secs(600))?;
    let final_restart_ms = t.elapsed().as_secs_f64() * 1000.0;
    let http2 = Http::new(srv2.http, Duration::from_secs(3600));
    if plant == Plant::Lost {
        // planted: one trace counted as accepted that was never sent
        let n = next.fetch_add(batch_traces, Ordering::Relaxed);
        ledger.lock().unwrap().set(n, 1, spt, State::Acked);
    }
    let l = ledger.lock().unwrap();
    let storage = rt.block_on(http2.get("/v1/storage")).ok().and_then(|(_, v)| v["spans"].as_u64());
    let expect = |t: u64, s: u32| g.expected(&g.span(t, s));
    let rb = rt.block_on(read_back(&http2, &g, &l, &expect, plant == Plant::Wrong));
    checks.add("every acked span read back whole and once; no refused span present", rb["ok"] == json!(true), rb.clone());
    checks.add("no span the run did not make (foreign_spans 0)", rb["foreign_spans"] == json!(0), json!({"foreign_spans": rb["foreign_spans"]}));
    let exported = rb["export"].as_u64();
    checks.add("the store's span count equals the spans exported", exported.is_some() && storage == exported, json!({"storage_spans": storage, "exported": exported}));
    let reqs = unknown_requests(&l, batch_traces);
    let unknown_traces: Vec<u64> = reqs.iter().flat_map(|r| *r..*r + batch_traces).collect();
    let present = rt.block_on(present_spans(&http2, &g, &unknown_traces));
    let (whole, absent, part) = match &present {
        Ok(p) => whole_or_absent(&reqs, batch_traces, spt as u64, p),
        Err(_) => (0, 0, 0),
    };
    checks.add(
        "every request that got no answer is in the store whole or not at all",
        present.is_ok() && part == 0,
        json!({"requests_with_no_answer": reqs.len(), "whole": whole, "absent": absent, "in_part": part, "export": present.as_ref().err()}),
    );
    let (acked_traces, acked_spans) = l.count(State::Acked);
    let (unknown_t, unknown_spans) = l.count(State::Unknown);
    let (refused_t, refused_spans) = l.count(State::Refused);
    drop(l);
    let stop2 = srv2.stop(Duration::from_secs(600));
    let unknown_present = rb["unknown_present_spans"].as_u64().unwrap_or(0);
    let measured = json!({
        "soak_s": soak_s,
        "cycles": cycles.len(),
        "kills": kills,
        "kills_with_requests_in_flight": kills_in_flight,
        "acked": {"traces": acked_traces, "spans": acked_spans},
        "refused": {"traces": refused_t, "spans": refused_spans},
        "no_answer": {
            "traces": unknown_t, "spans": unknown_spans, "requests": reqs.len(),
            "spans_present": unknown_present, "spans_absent": unknown_spans.saturating_sub(unknown_present),
            "traces_partly_present": rb["unknown_traces_partly_present"],
            "requests_whole": whole, "requests_absent": absent, "requests_in_part": part,
        },
        "restart_ms_after_a_kill": summary(restarts_ms),
        "restart_ms_after_the_clean_stop": final_restart_ms,
        "store_bytes_at_the_end": server::dir_bytes(&store),
        "server_peak_footprint_mb_max_of_cycles": peak_mb,
        "per_cycle": cycles,
        "read_back": rb,
        "end": {"stop_before": stop1, "stop_after": stop2},
    });
    finish(&out, "killsoak", &a, &label, head, &checks, measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durability_of_the_server_args() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(durability(&v("")), "disk");
        assert_eq!(durability(&v("--durability os")), "os");
        assert_eq!(durability(&v("--durability=none --x 1")), "none");
        assert_eq!(durability(&v("--durability os --durability none")), "none");
    }

    #[test]
    fn the_span_count_of_the_start_line() {
        let l = "magpie-server: store /a, b/store, 1234 spans; no API keys; no price table; nothing masked. OTLP/HTTP and query API on http://127.0.0.1:1, OTLP/gRPC on 127.0.0.1:2. GenAI";
        assert_eq!(start_line_spans(l), Some(1234));
        assert_eq!(start_line_spans("magpie-server: store /x, 0 spans; no API keys"), Some(0));
        assert_eq!(start_line_spans("magpie-server: one store per tenant in /x, at most 5 open; no"), None);
        let new = |data: &str| format!("magpie-server 0.2.0 is running. Stop it with Ctrl-C.\n  Data         {data}\n  Viewer       off (--no-ui)\n");
        assert_eq!(start_line_spans(&new("/a (b)/store (1,234 spans)")), Some(1234));
        assert_eq!(start_line_spans(&new("/x (1 span), uploaded to s3://b/p")), Some(1));
        assert_eq!(start_line_spans(&new("/x (one store per tenant, at most 5 open)")), None);
    }

    #[test]
    fn kill_times_stay_in_bounds() {
        let mut r = Rng(3);
        for _ in 0..1000 {
            let k = kill_after(&mut r, 5.0, 15.0);
            assert!((5.0..=15.0).contains(&k), "{k}");
        }
        assert_eq!(kill_after(&mut r, 7.0, 7.0), 7.0);
    }

    #[test]
    fn in_flight_counts_only_this_cycle_and_the_newest() {
        let mut l = Ledger::default();
        l.set(0, 5, 10, State::Unknown); // a request of the cycle before, with no answer
        l.set(5, 5, 10, State::Acked);
        l.set(10, 5, 10, State::Unknown); // in flight now
        assert_eq!(in_flight(&l, 5, 15, 100), 5);
        assert_eq!(in_flight(&l, 0, 15, 100), 10);
        assert_eq!(in_flight(&l, 5, 15, 3), 3);
        assert_eq!(in_flight(&l, 15, 15, 100), 0);
    }

    #[test]
    fn requests_with_no_answer_whole_absent_or_in_part() {
        let mut l = Ledger::default();
        l.set(0, 5, 10, State::Acked);
        l.set(5, 5, 10, State::Unknown);
        l.set(10, 5, 10, State::Unknown);
        l.set(15, 5, 10, State::Refused);
        l.set(20, 5, 10, State::Unknown);
        let reqs = unknown_requests(&l, 5);
        assert_eq!(reqs, vec![5, 10, 20]);
        let mut p = BTreeMap::new();
        for t in 5..10 {
            p.insert(t, 10); // request 5: whole
        }
        p.insert(20, 10); // request 20: one trace of five: in part
        assert_eq!(whole_or_absent(&reqs, 5, 10, &p), (1, 1, 1));
        p.insert(7, 9); // one span of request 5 missing: in part
        assert_eq!(whole_or_absent(&reqs, 5, 10, &p), (0, 1, 2));
    }
}
