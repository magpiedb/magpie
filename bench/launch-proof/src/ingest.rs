//! `ingest`: the highest sustained ingest rate through magpie-server, by steps of more clients, until it slows,
//! refuses or breaks; then every accepted span is read back (and once more after a clean restart).
//!
//! magpie-proof ingest --server <magpie-server> --work <new dir> --out <file.json> [--proto http|http-json|grpc]
//!   [--steps 1,2,4,8,16,32,64,128] [--step-secs 30] [--batch-traces 50] [--spans-per-trace 10] [--span-bytes 1000]
//!   [--shape plain|messages] [--server-args "--durability disk"] [--stop-share 0.5] [--retries 5] [--seed 1]
//!   [--plant none|lost|wrong|refused] [--label TEXT] [--min-free-gb 20]
//!   Fixed rates instead of steps of clients: [--rates 1000,2000 --clients 16 --must-sustain 0.97]: each step asks
//!   for that many spans/s from all clients together; with --must-sustain a step that accepts less than that share
//!   of the asked rate fails the run (a sustained-rate claim).

use crate::common::*;
use crate::gen::{Gen, Shape};
use crate::load::{self, LoadCfg, Proto, Target};
use crate::readback::{read_back, wait_committed, Ledger, State};
use crate::server::{version, Server};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The refusal classes a loaded server may give, each a clear "send it again later" or a documented limit.
pub const CLEAR: [&str; 6] = ["429 BUSY", "Unavailable BUSY", "503 BODY_TIMEOUT", "DeadlineExceeded TIMEOUT", "503 server", "Unavailable server"];

pub fn shape(a: &Args) -> Res<Shape> {
    match a.str("shape", "plain").as_str() {
        "plain" => Ok(Shape::Plain),
        "messages" => Ok(Shape::Messages),
        s => usage(format!("--shape {s:?}: plain or messages")),
    }
}

pub fn split_args(s: &str) -> Res<Vec<String>> {
    if s.contains(['"', '\'']) {
        return usage("--server-args: no quotes (a path with a space is not supported)");
    }
    Ok(s.split_whitespace().map(String::from).collect())
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let rates = a.list("rates", "")?;
    let rate_clients = a.u64("clients", 16)?;
    let must_sustain = a.f64("must-sustain", 0.0)?;
    let steps = if rates.is_empty() { a.list("steps", "1,2,4,8,16,32,64,128")? } else { vec![rate_clients; rates.len()] };
    let step_secs = a.f64("step-secs", 30.0)?;
    let batch_traces = a.u64("batch-traces", 50)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let shape = shape(&a)?;
    let mut server_args = split_args(&a.str("server-args", ""))?;
    let stop_share = a.f64("stop-share", 0.5)?;
    let retries = a.u64("retries", 5)? as u32;
    let seed = a.u64("seed", 1)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    let min_free = a.u64("min-free-gb", 20)?;
    a.finish()?;
    if steps.is_empty() || batch_traces == 0 || spt == 0 {
        return usage("--steps, --batch-traces and --spans-per-trace must not be empty or 0");
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let store = work.join("store");
    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    if plant == Plant::Refused {
        // planted: the server refuses every request (fewer spans allowed than one request has)
        server_args.extend(["--max-spans-per-request".into(), (batch_traces * spt as u64 - 1).max(1).to_string()]);
    }
    args.extend(server_args.iter().cloned());
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let g = Gen::new(seed, span_bytes, spt, 1_700_000_000_000, shape);
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("server_args".into(), json!(args));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));

    let mut srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(60))?;
    let next = Arc::new(AtomicU64::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let target = Target { http: crate::client::Http::new(srv.http, Duration::from_secs(300)), grpc_port: srv.grpc };
    let mut records = Vec::new();
    let mut crashed = false;
    let mut stopped_early = None;
    for (i, &clients) in steps.iter().enumerate() {
        let rate = rates.get(i).map(|r| *r as f64);
        let cfg = LoadCfg { proto, clients: clients as usize, batch_traces, secs: step_secs, rate, retries, tenant: None };
        // the disk guard: a step stops early when the free disk falls under --min-free-gb (a guard, as in
        // bench/scale; the step record says so); the steps after it do not run
        let stop = Arc::new(AtomicBool::new(false));
        let guard = {
            let (stop, work) = (stop.clone(), work.clone());
            rt.spawn(async move {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if free_disk_bytes(&work).unwrap_or(u64::MAX) < min_free << 30 {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                false
            })
        };
        let mut r = rt.block_on(load::run(&target, &g, next.clone(), ledger.clone(), &cfg, stop.clone(), Some(srv.pid)));
        let guard_stopped = stop.swap(true, std::sync::atomic::Ordering::Relaxed) && rt.block_on(guard).unwrap_or(false);
        r["stopped_by_the_disk_guard"] = json!(guard_stopped);
        let alive = srv.alive();
        eprintln!(
            "magpie-proof ingest: step {} ({} clients): {} answers, not-ok share {:.3}; server alive {alive}",
            i + 1,
            clients,
            r["requests"],
            r["not_ok_share"].as_f64().unwrap_or(0.0)
        );
        let share = r["not_ok_share"].as_f64().unwrap_or(1.0);
        records.push(r);
        if !alive {
            crashed = true;
            stopped_early = Some(json!({"after_step": i + 1, "why": "the server process ended"}));
            break;
        }
        if records.last().is_some_and(|r| r["stopped_by_the_disk_guard"] == json!(true)) {
            stopped_early = Some(json!({"after_step": i + 1, "why": format!("the free disk fell under {min_free} GB (the guard)")}));
            break;
        }
        if share > stop_share {
            stopped_early = Some(json!({"after_step": i + 1, "why": format!("more than {stop_share} of the answers were not OK")}));
            break;
        }
    }
    checks.add("the server never stopped under load", !crashed, json!({"steps_run": records.len()}));
    let first = &records[0];
    checks.add(
        "the lightest step: every request accepted at the first try",
        first["ok_requests"] == first["requests"] && first["requests"].as_u64().unwrap_or(0) > 0,
        json!({"requests": first["requests"], "answers": first["answers"]}),
    );
    let mut unclear = std::collections::BTreeMap::new();
    for r in &records {
        for (k, v) in r["answers"].as_object().into_iter().flatten() {
            if k != "OK" && !CLEAR.contains(&k.as_str()) {
                *unclear.entry(k.clone()).or_insert(0u64) += v.as_u64().unwrap_or(0);
            }
        }
    }
    checks.add("every refusal is a clear, documented one", unclear.is_empty(), json!({"other_answers": unclear}));
    if must_sustain > 0.0 {
        let short: Vec<Value> = records
            .iter()
            // the asked spans of a step are rate x seconds; the clients keep an absolute schedule, so a slow server
            // leaves spans unsent at the end of the step and the share falls
            .filter(|r| r["accepted_spans"].as_f64().unwrap_or(0.0) < must_sustain * r["rate_asked"].as_f64().unwrap_or(f64::INFINITY) * step_secs)
            .map(|r| json!({"asked_spans_per_s": r["rate_asked"], "asked_spans": r["rate_asked"].as_f64().map(|x| x * step_secs), "accepted_spans": r["accepted_spans"]}))
            .collect();
        checks.add_target(
            "every fixed-rate step accepted at least --must-sustain of the asked rate",
            !rates.is_empty() && short.is_empty() && records.len() == rates.len(),
            json!({"short_steps": short, "steps_run": records.len(), "steps_asked": rates.len()}),
        );
    }

    // read back: the server (restarted if it crashed: what it accepted must be there)
    if crashed {
        srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    }
    let http = crate::client::Http::new(srv.http, Duration::from_secs(3600));
    let (_, acked_spans) = ledger.lock().unwrap().count(State::Acked);
    let (committed, wait_ms) = rt.block_on(wait_committed(&http, acked_spans, Duration::from_secs(300)));
    if plant == Plant::Lost {
        // planted after the wait (else the wait would wait its whole limit for it): one trace counted as accepted
        // that was never sent
        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ledger.lock().unwrap().set(n, 1, spt, State::Acked);
    }
    let l = ledger.lock().unwrap();
    let expect = |t: u64, s: u32| g.expected(&g.span(t, s));
    let rb = rt.block_on(read_back(&http, &g, &l, &expect, plant == Plant::Wrong));
    checks.add("every accepted span read back whole and once (live server)", rb["ok"] == json!(true), rb.clone());
    let exported = rb["export"].as_u64();
    checks.add("the store's span count equals the spans exported", exported.is_some() && committed == exported, json!({"storage_spans": committed, "exported": exported, "wait_ms": wait_ms}));
    // a clean stop and a new start: the same count
    let stop1 = srv.stop(Duration::from_secs(300));
    checks.add("the server stops cleanly (exit 0)", stop1["clean"] == json!(true), stop1.clone());
    let mut srv2 = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    let http2 = crate::client::Http::new(srv2.http, Duration::from_secs(600));
    let after = rt.block_on(http2.get("/v1/storage")).ok().and_then(|(_, v)| v["spans"].as_u64());
    checks.add("after a restart the store has the same spans", after.is_some() && after == exported, json!({"after_restart": after, "before": exported}));
    let stop2 = srv2.stop(Duration::from_secs(300));
    drop(l);

    // the best step: the most accepted spans/s with no answer missing and at most 1% not OK
    let best = records
        .iter()
        .filter(|r| r["traces_unknown"] == json!(0) && r["not_ok_share"].as_f64().unwrap_or(1.0) <= 0.01)
        .max_by(|a, b| a["accepted_spans_per_s"].as_f64().unwrap_or(0.0).total_cmp(&b["accepted_spans_per_s"].as_f64().unwrap_or(0.0)));
    let degraded = records.iter().position(|r| r["not_ok_share"].as_f64().unwrap_or(0.0) > 0.01 || r["traces_unknown"] != json!(0));
    let measured = json!({
        "steps": records,
        "best_step": best,
        "first_step_with_refusals": degraded.map(|i| json!({"step": i + 1, "clients": steps[i], "answers": records[i]["answers"]})),
        "stopped_early": stopped_early,
        "store_bytes_after": crate::server::dir_bytes(&store),
        "read_back": rb,
        "restart": {"stop_before": stop1, "stop_after": stop2},
    });
    finish(&out, "ingest", &a, &label, head, &checks, measured)
}
