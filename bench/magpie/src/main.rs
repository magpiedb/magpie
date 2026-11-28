// magpie-core harness for bench/SPEC.md. Uses ONLY the public magpie-core API.
//   magpie-bench ingest <data_dir> <store_dir> <variant>
//   magpie-bench query  <data_dir> <store_dir> <variant> <profile> <result.json>
//   magpie-bench live   <data_dir> <store_dir> <variant>   (M1.5 scenario: interleaved traces, start+end upserts, late scores)
// variants: lz4 | zstd (Options default) | zstd-cluster (cluster_by_trace) | zstd-t4 (4 indexing threads)
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Instant;

use magpie_core::{Compression, Filter, GroupBy, GroupKey, Metric, Options, ScoreFilter, Score, Sort, Span, StrField, Store, Text, TraceFilter, TraceQuery};
use serde::Deserialize;
use serde_json::{json, Value};

const COMMIT_EVERY_BYTES: u64 = 64 << 20; // same as bench/tantivy
const BATCH: usize = 1000;
const RUNS: usize = 8;

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct In {
    trace_id: String,
    user_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    name: String,
    span_type: String,
    model: Option<String>,
    started_at: i64,
    ended_at: i64,
    input_tokens: u64,
    output_tokens: u64,
    error: Option<String>,
    input: String,
    output: String,
}

fn to_span(i: In) -> Span {
    to_span_v(&i, true)
}

/// `full` = the complete (end) version; else the "start" version: no end, no output, no tokens, no error.
fn to_span_v(i: &In, full: bool) -> Span {
    let i = i.clone();
    let mut s = Span::new(i.trace_id, i.span_id, i.span_type, i.started_at);
    s.parent_span_id = i.parent_span_id;
    s.name = i.name;
    s.model = i.model;
    s.user_id = Some(i.user_id);
    s.input = i.input;
    if full {
        s.ended_at = Some(i.ended_at);
        s.input_tokens = i.input_tokens;
        s.output_tokens = i.output_tokens;
        s.error = i.error;
        s.output = i.output;
    }
    s
}

fn opts(variant: &str, read_only: bool) -> Options {
    let compression = match variant {
        "lz4" => Compression::Lz4,
        "zstd" | "zstd-cluster" | "zstd-t4" => Compression::Zstd(3),
        v => panic!("unknown variant {v}"),
    };
    Options {
        compression,
        read_only,
        cluster_by_trace: variant == "zstd-cluster",
        indexing_threads: if variant == "zstd-t4" { 4 } else { Options::default().indexing_threads },
        // The harness commits by itself. MAGPIE_DURABILITY=none|os|disk; "none" (no write log) is the default
        // here, so the numbers compare with the earlier rounds and with engines loaded in bulk.
        commit_interval: None,
        durability: match std::env::var("MAGPIE_DURABILITY").as_deref() {
            Ok("os") => magpie_core::Durability::Os,
            Ok("disk") => magpie_core::Durability::Disk,
            _ => magpie_core::Durability::None,
        },
        ..Options::default()
    }
}

fn peak_rss_bytes() -> u64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let m = ru.ru_maxrss as u64;
    if cfg!(target_os = "macos") { m } else { m * 1024 } // macOS: bytes, Linux: KiB
}

fn ingest(data: &Path, dir: &Path, variant: &str) -> magpie_core::Result<()> {
    let _ = fs::remove_dir_all(dir);
    let raw_bytes = fs::metadata(data.join("spans.ndjson"))?.len();
    let o = opts(variant, false);
    let heap = o.writer_heap_bytes;
    let t0 = Instant::now();
    let store = Store::open(dir, o)?;
    let mut r = BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?);
    let (mut spans, mut commits, mut uncommitted) = (0u64, 0u64, 0u64);
    let (mut batch, mut line) = (Vec::with_capacity(BATCH), String::new());
    while r.read_line(&mut line)? > 0 {
        uncommitted += line.len() as u64;
        batch.push(to_span(serde_json::from_str::<In>(&line).expect("bad span line")));
        line.clear();
        if batch.len() == BATCH {
            spans += store.write(std::mem::take(&mut batch))? as u64;
            if uncommitted >= COMMIT_EVERY_BYTES {
                store.commit()?;
                (commits, uncommitted) = (commits + 1, 0);
            }
        }
    }
    spans += store.write(batch)? as u64;
    store.commit()?;
    commits += 1;
    store.close()?; // waits for merges
    let secs = t0.elapsed().as_secs_f64();
    let rss = peak_rss_bytes();
    let ro = Store::open(dir, opts(variant, true))?;
    assert_eq!(ro.span_count(), spans, "stored span count != ingested");
    let stats = json!({
        "ingest_seconds": secs, "ingest_spans_per_sec": spans as f64 / secs, "spans": spans,
        "disk_bytes": ro.disk_bytes()?, "raw_bytes": raw_bytes, "segments": ro.segment_count(),
        "commits": commits, "writer_heap_bytes": heap, "peak_rss_bytes": rss,
    });
    println!("ingest {stats}");
    fs::write(dir.with_extension("ingest.json"), stats.to_string())?;
    Ok(())
}

const SCORE_NAME: &str = "quality";
const SCORE_OLD: f64 = 0.9; // first value of every scored trace
const SCORE_NEW: f64 = 0.1; // overwrite of every second scored trace
const SCORE_MIN: f64 = 0.5; // the any_score check: min filter

/// The M1.5 scenario. `window` traces open at once, spans interleaved round-robin; each span upserted as a
/// "start" version and, 2 spans later in its own trace (so many upserts later overall), as the "end" version.
fn live(data: &Path, dir: &Path, variant: &str, window: usize, commit_every: u64) -> magpie_core::Result<()> {
    let _ = fs::remove_dir_all(dir);
    let raw_bytes = fs::metadata(data.join("spans.ndjson"))?.len();
    let o = opts(variant, false);
    let heap = o.writer_heap_bytes;
    let t0 = Instant::now();
    let store = Store::open(dir, o)?;
    let mut r = BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?);
    // read the next whole trace (the file keeps the spans of a trace together)
    let mut peeked: Option<In> = None;
    let mut line = String::new();
    let mut next_trace = |r: &mut BufReader<File>| -> Option<Vec<In>> {
        let mut spans: Vec<In> = peeked.take().into_iter().collect();
        loop {
            line.clear();
            if r.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let i: In = serde_json::from_str(&line).expect("bad span line");
            if spans.first().is_some_and(|f| f.trace_id != i.trace_id) {
                peeked = Some(i);
                break;
            }
            spans.push(i);
        }
        (!spans.is_empty()).then(|| {
            spans.sort_by_key(|s| s.started_at); // stable: start-time order
            spans
        })
    };
    struct Open { spans: Vec<In>, events: Vec<(usize, bool)>, next: usize }
    let open_trace = |spans: Vec<In>| {
        let n = spans.len();
        let mut events = Vec::with_capacity(2 * n);
        for i in 0..n {
            events.push((i, false));
            if i >= 2 { events.push((i - 2, true)); }
        }
        events.extend((n.saturating_sub(2)..n).map(|i| (i, true)));
        Open { spans, events, next: 0 }
    };
    let mut open: VecDeque<Open> = VecDeque::new();
    let (mut upserts, mut since_commit) = (0u64, 0u64);
    let mut commit_ms: Vec<f64> = Vec::new();
    let mut trace_ids: Vec<String> = Vec::new();
    let mut buf: Vec<Span> = Vec::with_capacity(100);
    let mut eof = false;
    let commit = |commit_ms: &mut Vec<f64>| -> magpie_core::Result<()> {
        let t = Instant::now();
        store.commit()?;
        commit_ms.push(ms(t));
        Ok(())
    };
    loop {
        while !eof && open.len() < window {
            match next_trace(&mut r) {
                Some(sp) => { trace_ids.push(sp[0].trace_id.clone()); open.push_back(open_trace(sp)); }
                None => eof = true,
            }
        }
        let Some(mut t) = open.pop_front() else { break };
        let (i, end) = t.events[t.next];
        t.next += 1;
        buf.push(to_span_v(&t.spans[i], end));
        if t.next < t.events.len() { open.push_back(t); }
        upserts += 1;
        since_commit += 1;
        if buf.len() == 100 || since_commit >= commit_every || (open.is_empty() && eof) {
            store.upsert(std::mem::take(&mut buf))?;
            if since_commit >= commit_every {
                commit(&mut commit_ms)?;
                since_commit = 0;
            }
        }
    }
    commit(&mut commit_ms)?;
    // late scores: one per 10th trace, then half of them overwritten
    let scored: Vec<&String> = trace_ids.iter().step_by(10).collect();
    let at = 1_700_000_000_000;
    store.write_scores(scored.iter().map(|t| Score::new(t.as_str(), SCORE_NAME, SCORE_OLD, at)))?;
    commit(&mut commit_ms)?;
    store.write_scores(scored.iter().enumerate().filter(|(k, _)| k % 2 == 0).map(|(_, t)| Score::new(t.as_str(), SCORE_NAME, SCORE_NEW, at + 1)))?;
    commit(&mut commit_ms)?;
    store.close()?;
    let secs = t0.elapsed().as_secs_f64();
    let rss = peak_rss_bytes();
    let ro = Store::open(dir, opts(variant, true))?;
    let finals: Vec<Value> = scored.iter().enumerate().map(|(k, t)| json!([t, if k % 2 == 0 { SCORE_NEW } else { SCORE_OLD }])).collect();
    let q = commit_ms.len() / 4;
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let stats = json!({
        "live": true, "ingest_seconds": secs, "ingest_spans_per_sec": ro.span_count() as f64 / secs, "upserts": upserts,
        "upserts_per_sec": upserts as f64 / secs, "spans": ro.span_count(), "traces": ro.trace_count(),
        "disk_bytes": ro.disk_bytes()?, "raw_bytes": raw_bytes, "segments": ro.segment_count(),
        "commits": commit_ms.len(), "writer_heap_bytes": heap, "peak_rss_bytes": rss,
        "window": window, "commit_every": commit_every, "scores": finals,
        "commit_ms": { "first_quarter_avg": avg(&commit_ms[..q.max(1)]), "last_quarter_avg": avg(&commit_ms[commit_ms.len() - q.max(1)..]),
                       "max": commit_ms.iter().cloned().fold(0.0, f64::max), "all": commit_ms },
    });
    let mut brief = stats.clone();
    brief.as_object_mut().unwrap().remove("scores");
    println!("live {brief}");
    fs::write(dir.with_extension("ingest.json"), stats.to_string())?;
    Ok(())
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}
fn median(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}
/// 8 timed runs of `run` (API call + decoding), each result checked outside the timer.
fn bench<T>(run: impl Fn() -> T, check: impl Fn(&T) -> Result<String, String>) -> Value {
    let (mut times, mut note, mut ok) = (Vec::new(), String::new(), true);
    for _ in 0..RUNS {
        let t = Instant::now();
        let r = run();
        times.push(ms(t));
        match check(&r) {
            Ok(n) if ok => note = n,
            Ok(_) => {}
            Err(e) => (ok, note) = (false, e),
        }
    }
    json!({ "ok": ok, "cold_ms": times[0], "warm_ms": times[1..], "note": note })
}
fn eq<T: PartialEq + std::fmt::Debug>(got: &T, want: &T, note: String) -> Result<String, String> {
    if got == want { Ok(note) } else { Err(format!("MISMATCH got {got:?} want {want:?}")) }
}
fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn query(data: &Path, dir: &Path, variant: &str, profile: &str, out: &Path) -> magpie_core::Result<()> {
    let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json"))?).unwrap();
    let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json"))?).unwrap();
    let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
    let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
    let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    let q5_user = truth["params"]["Q5_USER"].as_str().unwrap().to_string();
    let q7_model = truth["params"]["Q7_MODEL"].as_str().unwrap().to_string();

    let t_open = Instant::now();
    let store = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t_open);
    let is_live = ing["live"] == true;
    let mut checks: Vec<(String, bool, String)> = Vec::new(); // live-only extra checks
    if is_live {
        let (sc, tc) = (store.span_count(), store.trace_count());
        checks.push(("span_count".into(), sc == truth["spans"].as_u64().unwrap(), format!("{sc} spans in store, truth {}", truth["spans"])));
        checks.push(("trace_count".into(), tc == truth["traces"].as_u64().unwrap(), format!("{tc} traces in store, truth {}", truth["traces"])));
    } else {
        assert_eq!(store.span_count(), truth["spans"].as_u64().unwrap(), "span count in store != truth");
    }

    let text = |t: Text| Filter { text: Some(t), ..Default::default() };
    let mut q = serde_json::Map::new();

    q.insert("Q1".into(), bench(
        || store.count(&text(Text::words(&rare))).unwrap(),
        |n| eq(n, &truth["q1_rare_spans"].as_u64().unwrap(), format!("count={n}"))));

    q.insert("Q2".into(), bench(
        || store.search(&text(Text::words(&common)), Sort::Newest, 50).unwrap().into_iter().map(|h| h.span_id).collect::<Vec<_>>(),
        |ids| eq(ids, &strs(&truth["q2_newest50"]), "search(Newest, 50); ids from columns".into())));

    q.insert("Q3".into(), bench(
        || store.count(&text(Text::phrase(&phrase))).unwrap(),
        |n| eq(n, &truth["q3_phrase_spans"].as_u64().unwrap(), format!("count={n}; Text::phrase on input OR output"))));

    // Q4: get_trace returns whole spans, so input+output are fully decoded into owned Strings.
    let q4 = truth["q4_traces"].as_array().unwrap();
    let q4_run = || {
        let (mut t, mut bytes, mut err) = (Vec::new(), 0, None);
        for tr in q4 {
            let t0 = Instant::now();
            let spans = store.get_trace(tr["traceId"].as_str().unwrap()).unwrap();
            bytes += spans.iter().map(|s| std::hint::black_box(&s.input).len() + std::hint::black_box(&s.output).len()).sum::<usize>();
            t.push(ms(t0));
            if spans.len() as u64 != tr["spans"].as_u64().unwrap() {
                err = Some(format!("MISMATCH trace {} got {} spans want {}", tr["traceId"], spans.len(), tr["spans"]));
            }
        }
        (median(&t), t[0], t.iter().cloned().fold(0.0, f64::max), bytes, err)
    };
    let runs: Vec<_> = (0..RUNS).map(|_| q4_run()).collect();
    let err = runs.iter().find_map(|r| r.4.clone());
    q.insert("Q4".into(), json!({
        "ok": err.is_none(), "cold_ms": runs[0].0, "warm_ms": runs[1..].iter().map(|r| r.0).collect::<Vec<_>>(),
        "note": err.unwrap_or(format!(
            "each value = median ms per trace over {} traces via get_trace (all fields decoded); input+output bytes read over all traces = {}; run 1: first trace {:.3} ms, slowest {:.3} ms; warm runs hit the doc store block cache (tantivy default)",
            q4.len(), runs[0].3, runs[0].1, runs[0].2)),
    }));

    q.insert("Q5".into(), bench(
        || {
            let tq = TraceQuery { filter: TraceFilter { user_id: Some(q5_user.clone()), ..Default::default() }, limit: 50, ..Default::default() };
            store.find_traces(&tq).unwrap().traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>()
        },
        |ids| eq(ids, &strs(&truth["q5_newest50"]), "find_traces(filter.user_id)".into())));

    let want6: BTreeMap<String, u64> =
        truth["q6_tokens_by_model"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap())).collect();
    q.insert("Q6".into(), bench(
        || {
            let f = Filter { kind: Some("model_generation".into()), from: Some(agg_from), ..Default::default() };
            store.aggregate(&f, GroupBy::Field(StrField::Model), &[Metric::TotalTokens]).unwrap().into_iter()
                .map(|r| (match r.key { GroupKey::Str(s) => s, k => format!("{k:?}") }, r.sums[0]))
                .collect::<BTreeMap<String, u64>>()
        },
        |got| eq(got, &want6, "aggregate(GroupBy::Field(Model), TotalTokens), exact integer sums".into())));

    q.insert("Q7".into(), bench(
        || {
            let tq = TraceQuery {
                any_span: vec![
                    Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() },
                    Filter { kind: Some("model_generation".into()), model: Some(q7_model.clone()), ..Default::default() },
                ],
                limit: 50,
                ..Default::default()
            };
            let l = store.find_traces(&tq).unwrap();
            (l.count, l.traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>())
        },
        |got| eq(got, &(truth["q7_traces"].as_u64().unwrap(), strs(&truth["q7_newest50"])), format!("count={}; find_traces with 2 any_span filters", got.0))));

    q.insert("Q8".into(), bench(
        || store.count(&Filter { text: Some(Text::words(&common)), kind: Some("tool_call".into()), from: Some(agg_from), ..Default::default() }).unwrap(),
        |n| eq(n, &truth["q8_spans"].as_u64().unwrap(), format!("count={n}"))));

    if is_live {
        let finals: Vec<(String, f64)> = ing["scores"].as_array().unwrap().iter().map(|x| (x[0].as_str().unwrap().to_string(), x[1].as_f64().unwrap())).collect();
        let bad: Vec<String> = finals.iter().take(5).chain(finals.iter().rev().take(5)).filter_map(|(t, v)| {
            let sc = store.get_scores(t).unwrap();
            (sc.len() != 1 || sc[0].value != *v || sc[0].name != SCORE_NAME).then(|| format!("{t}: want {v}, got {:?}", sc.iter().map(|s| s.value).collect::<Vec<_>>()))
        }).collect();
        checks.push(("get_scores".into(), bad.is_empty(), format!("10 scored traces: exactly one score with the final value; {}", bad.join("; "))));
        let want = finals.iter().filter(|(_, v)| *v >= SCORE_MIN).count() as u64;
        let tq = TraceQuery {
            any_score: vec![ScoreFilter { name: SCORE_NAME.into(), min: Some(SCORE_MIN), ..Default::default() }],
            limit: usize::MAX, ..Default::default()
        };
        let l = store.find_traces(&tq).unwrap();
        let mut got: Vec<String> = l.traces.iter().map(|t| t.trace_id.clone()).collect();
        let mut exp: Vec<String> = finals.iter().filter(|(_, v)| *v >= SCORE_MIN).map(|(t, _)| t.clone()).collect();
        got.sort();
        exp.sort();
        checks.push(("any_score".into(), l.count == want && got == exp, format!("find_traces(any_score {SCORE_NAME} >= {SCORE_MIN}) count={} want {want}", l.count)));
    }
    let label = if is_live { format!("live-{variant}") } else { variant.to_string() };
    let result = json!({
        "engine": "magpie", "variant": label, "profile": profile, "version": env!("CARGO_PKG_VERSION"),
        "settings": format!(
            "embedded Rust library magpie-core (Tantivy 0.27), cargo --release. Only the public API is used. Ingest: {}, {} commits, Store::close (waits for merges) inside the timer; JSON parse on the same thread. Writer: {} (variant {variant}), heap {} bytes (core default). Doc store: {}. Queries: read-only Store opened in a new process, reader reloaded on open, single-threaded search. cold_ms = first run in a new process, OS file cache not cleared. Store open (not in any query time): {:.2} ms. Peak RSS of the ingest process: {} bytes.",
            if is_live { format!("LIVE: {} traces open at once, round-robin; every span Store::upsert-ed twice (start version, then end version 2 spans later in its trace); commit every {} upserts; then one score per 10th trace, commit, overwrite half, commit", ing["window"], ing["commit_every"]) }
            else { "Store::write in batches of 1000 spans, one commit per 64 MiB of raw input + a final one".to_string() },
            ing["commits"],
            format!("{} indexing thread(s), cluster_by_trace={}", if variant == "zstd-t4" { 4 } else { 1 }, variant == "zstd-cluster"),
            ing["writer_heap_bytes"],
            if variant == "lz4" { "LZ4, 16 KB blocks" } else { "zstd level 3, 16 KB blocks (default)" },
            open_ms, ing["peak_rss_bytes"]),
        "ingest_seconds": ing["ingest_seconds"], "ingest_spans_per_sec": ing["ingest_spans_per_sec"],
        "live": if is_live { json!({
            "upserts": ing["upserts"], "upserts_per_sec": ing["upserts_per_sec"], "traces": ing["traces"], "window": ing["window"],
            "commit_every": ing["commit_every"], "commits": ing["commits"], "commit_ms": ing["commit_ms"],
            "checks": checks.iter().map(|(n, ok, note)| json!({"name": n, "ok": ok, "note": note})).collect::<Vec<_>>(),
        }) } else { Value::Null },
        "disk_bytes": ing["disk_bytes"], "raw_bytes": ing["raw_bytes"], "segments": ing["segments"],
        "spans": ing["spans"], "peak_rss_bytes": ing["peak_rss_bytes"], "open_ms": open_ms, "queries": q,
    });
    fs::write(out, serde_json::to_string_pretty(&result).unwrap())?;
    for (k, v) in result["queries"].as_object().unwrap() {
        let warm: Vec<f64> = v["warm_ms"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        println!("{k} ok={} cold={:.3} warm_med={:.3} {}", v["ok"], v["cold_ms"].as_f64().unwrap(), median(&warm), v["note"]);
    }
    for (n, ok, note) in &checks {
        println!("LIVE {n} ok={ok} {note}");
    }
    // A wrong answer is a failure (D12), so CI and scripts see it.
    if result["queries"].as_object().unwrap().values().any(|v| v["ok"] != true) || checks.iter().any(|c| !c.1) {
        eprintln!("at least one query returned a wrong answer");
        std::process::exit(1);
    }
    Ok(())
}

fn main() -> magpie_core::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("ingest") => ingest(Path::new(&a[2]), Path::new(&a[3]), &a[4]),
        Some("live") => live(Path::new(&a[2]), Path::new(&a[3]), &a[4], 200, 2000),
        Some("query") => query(Path::new(&a[2]), Path::new(&a[3]), &a[4], &a[5], Path::new(&a[6])),
        _ => panic!("usage: ingest <data> <store> <variant> | live <data> <store> <variant> | query <data> <store> <variant> <profile> <out.json>"),
    }
}
