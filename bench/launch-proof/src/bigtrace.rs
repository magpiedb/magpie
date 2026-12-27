//! `bigtrace`: the largest trace accepted and readable through magpie-server. Per size, one new trace of that many
//! spans, sent in requests of `--batch-spans`; then its span list is walked to the end, it is counted, the needle of
//! its last span is found, its last span is read whole, and the whole trace is asked for in one answer
//! (`GET /v1/traces/{id}`: its time, its bytes, and whether it completes). At the end every span of every size is
//! read back by an export.
//!
//! magpie-proof bigtrace --server <magpie-server> --work <new dir> --out <file.json> [--spans 3000,10000,30000,100000]
//!   [--span-bytes 1000] [--batch-spans 1000] [--proto http|http-json|grpc] [--server-args ""] [--page 10000]
//!   [--retries 5] [--seed 1] [--min-free-gb 5] [--plant none|lost|wrong] [--label TEXT]

use crate::bigspan::{get_raw, needle, send, span_with_needle, Sampler};
use crate::client::Http;
use crate::common::*;
use crate::gen::{hex, Gen, Shape, SpanV};
use crate::load::{Proto, Target};
use crate::readback::{read_back, same, wait_committed, Ledger, State};
use crate::server::{version, Server};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

/// Span `s` of the trace `t` of `n` spans: the last one ends with the trace's needle.
fn make(g: &Gen, seed: u64, t: u64, s: u32, n: u32, bytes: usize) -> SpanV {
    if s + 1 == n {
        span_with_needle(g, t, s, bytes, &needle(seed, t))
    } else {
        g.span_sized(t, s, bytes)
    }
}

/// Only the ids of the rows of a whole trace (the text is not kept in the client).
#[derive(serde::Deserialize)]
struct Whole {
    spans: Vec<IdOnly>,
}
#[derive(serde::Deserialize)]
struct IdOnly {
    #[serde(rename = "spanId")]
    span_id: String,
}

/// The walk of `GET /v1/traces/{id}/spans` to its end: what it gave.
#[derive(Default, Debug, PartialEq)]
pub struct Walk {
    pub pages: u64,
    pub rows: u64,
    pub distinct: u64,
    pub duplicates: u64,
    /// rows whose ids are not a span of this trace (another trace, a span number at or above n)
    pub foreign: u64,
    /// the `count` of every page, when they agree; None when a page had none or they differ
    pub count: Option<u64>,
    pub problem: Option<String>,
}

/// Adds one page of the span list to the walk. Returns the next cursor.
pub fn walk_page(w: &mut Walk, seen: &mut HashSet<u32>, page: &Value, g: &Gen, trace_no: u64, n: u32) -> Option<String> {
    w.pages += 1;
    let c = page["count"].as_u64();
    w.count = if w.pages == 1 { c } else { w.count.filter(|x| Some(*x) == c) };
    let tid = hex(&g.trace_id(trace_no));
    for r in page["spans"].as_array().into_iter().flatten() {
        w.rows += 1;
        match g.decode(&tid, r["spanId"].as_str().unwrap_or("")) {
            Some((t, s)) if t == trace_no && s < n => {
                if seen.insert(s) {
                    w.distinct += 1;
                } else {
                    w.duplicates += 1;
                }
            }
            _ => w.foreign += 1,
        }
    }
    page["nextCursor"].as_str().map(String::from)
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let sizes = a.list("spans", "3000,10000,30000,100000")?;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let batch = a.u64("batch-spans", 1000)?;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let server_args = crate::ingest::split_args(&a.str("server-args", ""))?;
    let page = a.u64("page", 10_000)?;
    let retries = a.u64("retries", 5)? as u32;
    let seed = a.u64("seed", 1)?;
    let min_free = a.u64("min-free-gb", 5)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    a.finish()?;
    if sizes.is_empty() || sizes.iter().any(|n| *n < 2 || *n > u32::MAX as u64 / 2) || batch == 0 || page == 0 || span_bytes < 64 {
        return usage("--spans: sizes of at least 2 spans; --batch-spans and --page above 0; --span-bytes at least 64");
    }
    if plant == Plant::Refused {
        return usage("bigtrace plants: none, lost (one trace never sent) or wrong (the reference of one span changed)");
    }
    fresh_dir(&work)?;
    if free_disk_bytes(&work).unwrap_or(0) < min_free << 30 {
        return usage(format!("less than {min_free} GB free at {}: nothing started", work.display()));
    }
    let store = work.join("store");
    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    args.extend(server_args.iter().cloned());
    let mut checks = Checks::default();
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("server_args".into(), json!(args));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let mut srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(60))?;
    let target = Target { http: Http::new(srv.http, Duration::from_secs(600)), grpc_port: srv.grpc };
    let http = Http::new(srv.http, Duration::from_secs(600));
    let g = Gen::new(seed, span_bytes, 1, 1_700_000_000_000, Shape::Plain);
    let mut ledger = Ledger::default();
    let mut grpc = None;
    let mut acked_spans = 0u64;
    let mut rows = Vec::new();
    for (i, &size) in sizes.iter().enumerate() {
        let (t, n) = (i as u64, size as u32);
        let tid = hex(&g.trace_id(t));
        let name = format!("trace {} ({n} spans)", i + 1);
        let sampler = Sampler::start(srv.pid);
        let cpu0 = crate::server::cpu_secs(srv.pid);
        // the write: requests of --batch-spans spans, one at a time
        let t0 = Instant::now();
        let (mut ok_req, mut not_ok, mut unknown, mut wire, mut tries_again) = (0u64, 0u64, false, 0u64, 0u64);
        let mut classes: BTreeMap<String, u64> = BTreeMap::new();
        let mut lat = Vec::new();
        let mut first = 0u32;
        while first < n {
            let end = (first as u64 + batch).min(n as u64) as u32;
            let spans: Vec<SpanV> = (first..end).map(|s| make(&g, seed, t, s, n, span_bytes)).collect();
            let sent = rt.block_on(send(&target, proto, &g, &spans, retries, &mut grpc));
            drop(spans);
            wire += sent.wire_bytes;
            tries_again += sent.tries as u64 - 1;
            unknown |= sent.unknown;
            *classes.entry(sent.answer.class.clone()).or_default() += 1;
            if sent.answer.ok {
                ok_req += 1;
                lat.push(sent.answer.ms);
            } else {
                not_ok += 1;
            }
            first = end;
        }
        let write_s = t0.elapsed().as_secs_f64();
        let cpu_write = crate::server::cpu_secs(srv.pid).zip(cpu0).map(|(b, a)| b - a);
        let state = if not_ok == 0 {
            State::Acked
        } else if unknown || ok_req > 0 {
            State::Unknown // some requests of the trace may be stored
        } else {
            State::Refused
        };
        ledger.set(t, 1, n, state);
        checks.add(&format!("{name}: every request accepted"), not_ok == 0, json!({"answers": classes}));
        if state == State::Acked {
            acked_spans += n as u64;
        }
        let (committed, wait_ms) = rt.block_on(wait_committed(&http, acked_spans, Duration::from_secs(1800)));
        eprintln!("magpie-proof bigtrace: {name}: written in {write_s:.1} s; store has {committed:?} spans");
        checks.add(&format!("{name}: the store counts every accepted span after the commit"), committed == Some(acked_spans), json!({"storage_spans": committed, "accepted": acked_spans}));
        let mut row = json!({
            "spans": n, "span_bytes": span_bytes, "batch_spans": batch, "requests_ok": ok_req, "requests_not_ok": not_ok,
            "answers": classes, "tries_again": tries_again, "wire_bytes": wire,
            "write_s": write_s, "write_spans_per_s": n as f64 / write_s, "request_ms": summary(lat),
            "commit_wait_ms": wait_ms, "server_cpu_s_write": cpu_write,
        });

        // the span list, walked to its end
        let t1 = Instant::now();
        let mut walk = Walk::default();
        let mut seen = HashSet::with_capacity(n as usize);
        let mut cursor: Option<String> = None;
        let mut page_ms = Vec::new();
        let max_pages = (n as u64).div_ceil(page) + 5;
        loop {
            let path = match &cursor {
                None => format!("/v1/traces/{tid}/spans?limit={page}"),
                Some(c) => format!("/v1/traces/{tid}/spans?limit={page}&cursor={c}"),
            };
            let tp = Instant::now();
            match rt.block_on(http.get(&path)) {
                Ok((200, v)) => {
                    page_ms.push(tp.elapsed().as_secs_f64() * 1000.0);
                    cursor = walk_page(&mut walk, &mut seen, &v, &g, t, n);
                }
                Ok((st, v)) => {
                    walk.problem = Some(format!("status {st} {}", crate::client::word(v["error"].as_str().unwrap_or(""))));
                    break;
                }
                Err(e) => {
                    walk.problem = Some(e);
                    break;
                }
            }
            if cursor.is_none() {
                break;
            }
            if walk.pages >= max_pages {
                walk.problem = Some(format!("more than {max_pages} pages"));
                break;
            }
        }
        let walk_ms = t1.elapsed().as_secs_f64() * 1000.0;
        drop(seen);
        let nn = n as u64;
        checks.add(
            &format!("{name}: the span list walked to its end gives exactly every span once"),
            walk.problem.is_none() && walk.rows == nn && walk.distinct == nn && walk.duplicates == 0 && walk.foreign == 0 && walk.count == Some(nn),
            json!({"pages": walk.pages, "rows": walk.rows, "distinct": walk.distinct, "duplicates": walk.duplicates, "foreign": walk.foreign, "count": walk.count, "problem": walk.problem}),
        );
        // the count of the trace
        let tc = Instant::now();
        let counted = rt.block_on(http.post("/v1/count", &json!({"filter": {"traceId": tid}}))).ok().filter(|(st, _)| *st == 200).and_then(|(_, v)| v["count"].as_u64());
        let count_ms = tc.elapsed().as_secs_f64() * 1000.0;
        checks.add(&format!("{name}: POST /v1/count of the trace = its spans"), counted == Some(nn), json!({"count": counted}));
        // the needle of the last span: found once, in that span
        let last = make(&g, seed, t, n - 1, n, span_bytes);
        let last_id = hex(&last.span_id);
        let ts = Instant::now();
        let found = rt.block_on(http.post("/v1/search", &json!({"filter": {"text": {"words": needle(seed, t)}}, "limit": 2})));
        let needle_ms = ts.elapsed().as_secs_f64() * 1000.0;
        let ids: Option<Vec<String>> = found.ok().filter(|(st, _)| *st == 200).and_then(|(_, v)| v["spans"].as_array().map(|a| a.iter().map(|x| x["spanId"].as_str().unwrap_or("").to_string()).collect()));
        checks.add(&format!("{name}: the needle of the last span finds that span only"), ids.as_deref() == Some(std::slice::from_ref(&last_id)), json!({"rows": ids.as_ref().map(|x| x.len()), "is_the_last_span": ids.as_ref().map(|x| x.first() == Some(&last_id))}));
        // the last span, whole
        let tg = Instant::now();
        let got = rt.block_on(http.get(&format!("/v1/traces/{tid}/spans/{last_id}")));
        let get_ms = tg.elapsed().as_secs_f64() * 1000.0;
        let want = g.expected(&last);
        let (ok, detail) = match &got {
            Ok((200, v)) => match same(v, &want) {
                None => (true, json!({})),
                Some(f) => (false, json!({"differs": f})),
            },
            Ok((st, _)) => (false, json!({"status": st})),
            Err(e) => (false, json!({"no_answer": e})),
        };
        checks.add(&format!("{name}: GET of the last span gives it byte for byte"), ok, detail);
        // the whole trace in one answer: whether it completes, its bytes and time (README: hundreds of MB at 100,000)
        let whole_sampler = Sampler::start(srv.pid);
        let whole_http = Http::new(srv.http, Duration::from_secs(1800));
        let whole = rt.block_on(get_raw(&whole_http, &format!("/v1/traces/{tid}")));
        let (whole_peak, whole_before) = whole_sampler.stop();
        let whole_rec = match &whole {
            Ok((st, body, ms)) => {
                let parsed: Option<Whole> = if *st == 200 { serde_json::from_slice(body).ok() } else { None };
                let distinct = parsed.as_ref().map(|w| w.spans.iter().filter_map(|r| g.decode(&tid, &r.span_id)).filter(|(tt, s)| *tt == t && *s < n).map(|(_, s)| s).collect::<HashSet<u32>>().len() as u64);
                let rows_n = parsed.as_ref().map(|w| w.spans.len() as u64);
                if *st == 200 {
                    checks.add(&format!("{name}: GET /v1/traces/{{id}}, when it completes, has every span once"), rows_n == Some(nn) && distinct == Some(nn), json!({"rows": rows_n, "distinct": distinct}));
                }
                json!({"completed": *st == 200, "status": st, "bytes": body.len(), "ms": ms, "rows": rows_n})
            }
            Err(e) => json!({"completed": false, "problem": e}),
        };
        drop(whole);
        let (peak, _) = sampler.stop();
        let alive = srv.alive();
        checks.add(&format!("{name}: the server is alive"), alive, json!({}));
        row["read_ms"] = json!({"span_list_walk": walk_ms, "span_list_pages": walk.pages, "span_list_page_ms": summary(page_ms), "count": count_ms, "needle_search": needle_ms, "get_last_span": get_ms});
        row["whole_trace"] = whole_rec;
        row["whole_trace"]["server_peak_footprint_mb"] = json!(whole_peak as f64 / 1048576.0);
        row["whole_trace"]["server_footprint_before_mb"] = json!(whole_before as f64 / 1048576.0);
        row["server_peak_footprint_mb"] = json!(peak as f64 / 1048576.0);
        row["server_peak_footprint_since_start_mb"] = json!(srv.footprint().map(|(_, p)| p as f64 / 1048576.0));
        row["server_cpu_s_total"] = json!(crate::server::cpu_secs(srv.pid).zip(cpu0).map(|(b, a)| b - a));
        rows.push(row);
        if !alive {
            break;
        }
    }
    if !srv.alive() {
        srv = Server::start(&bin, &args, &work.join("server.log"), Duration::from_secs(600))?;
    }
    let http = Http::new(srv.http, Duration::from_secs(3600));
    if plant == Plant::Lost {
        // planted: one trace counted as accepted that was never sent
        ledger.set(sizes.len() as u64, 1, 1, State::Acked);
    }
    let expect = |t: u64, s: u32| {
        let n = sizes.get(t as usize).copied().unwrap_or(1) as u32;
        g.expected(&make(&g, seed, t, s, n, span_bytes))
    };
    let rb = rt.block_on(read_back(&http, &g, &ledger, &expect, plant == Plant::Wrong));
    checks.add("every accepted span of every trace read back whole and once", rb["ok"] == json!(true), rb.clone());
    let stop = srv.stop(Duration::from_secs(600));
    checks.add("the server stops cleanly (exit 0)", stop["clean"] == json!(true), stop.clone());
    let measured = json!({
        "proto": proto.name(),
        "traces": rows,
        "read_back": rb,
        "stop": stop,
        "store_bytes_after": crate::server::dir_bytes(&store),
    });
    finish(&out, "bigtrace", &a, &label, head, &checks, measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_counts_every_span_once_and_nothing_else() {
        let g = Gen::new(3, 100, 1, 0, Shape::Plain);
        let id = |gg: &Gen, t: u64, s: u32| json!({"spanId": hex(&gg.span_id(t, s))});
        let mut w = Walk::default();
        let mut seen = HashSet::new();
        let p1 = json!({"count": 4, "spans": [id(&g, 7, 0), id(&g, 7, 1)], "nextCursor": "c1"});
        assert_eq!(walk_page(&mut w, &mut seen, &p1, &g, 7, 4).as_deref(), Some("c1"));
        let p2 = json!({"count": 4, "spans": [id(&g, 7, 2), id(&g, 7, 3)], "nextCursor": null});
        assert_eq!(walk_page(&mut w, &mut seen, &p2, &g, 7, 4), None);
        assert_eq!(w, Walk { pages: 2, rows: 4, distinct: 4, duplicates: 0, foreign: 0, count: Some(4), problem: None });
        // a span twice, a span of another trace, a span number beyond the trace, a page with another count
        let mut w = Walk::default();
        let mut seen = HashSet::new();
        let bad = json!({"count": 4, "spans": [id(&g, 7, 0), id(&g, 7, 0), id(&g, 8, 1), id(&g, 7, 9), {"spanId": "nothex"}]});
        walk_page(&mut w, &mut seen, &bad, &g, 7, 4);
        assert_eq!((w.rows, w.distinct, w.duplicates, w.foreign), (5, 1, 1, 3));
        walk_page(&mut w, &mut seen, &json!({"count": 5, "spans": []}), &g, 7, 4);
        assert_eq!(w.count, None);
    }

    #[test]
    fn only_the_last_span_has_the_needle() {
        let g = Gen::new(3, 100, 1, 0, Shape::Plain);
        let nd = needle(3, 7);
        assert!(make(&g, 3, 7, 4, 5, 300).output.ends_with(&nd));
        assert!(!make(&g, 3, 7, 3, 5, 300).output.contains(&nd));
    }
}
