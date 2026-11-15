// Four follow-up experiments on tantivy for the trace store design. One binary, one subcommand per experiment.
//   tantivy-deep <experiment> <data_dir> <work_dir> <out.json> <profile> [key=value ...]
//
//   fresh    freshness under load.      keys: rate (spans/s; default 2000, heavy 200), secs (60), ts (200,1000,5000 ms),
//                                             threads (1), heap_mb (1024)
//   io       reads per cold query.      keys: gap (65536 = coalesce distance in bytes)
//   bigspan  very large spans.          keys: grid (1x10,10x10,50x10,200x1 = MB x docs), heaps (50,1024 MB)
//   groupby  aggregation, many groups.  keys: search_threads (1), default_bucket_limit (65000, test hook)
//
// Schema, ingest settings and query code are copied from bench/tantivy/src/main.rs (the first harness).
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::ops::{Bound, Range};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use tantivy::aggregation::agg_req::Aggregations;
use tantivy::aggregation::{AggContextParams, AggregationCollector, AggregationLimitsGuard};
use tantivy::collector::sort_key::{SortByStaticFastValue, SortByString};
use tantivy::collector::{Count, DocSetCollector, TopDocs};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{
    Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr,
};
use tantivy::query::{AllQuery, BooleanQuery, PhraseQuery, Query, RangeQuery, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value as _, FAST, INDEXED, STORED, TEXT};
use tantivy::{HasLen, Index, IndexReader, IndexWriter, Order, ReloadPolicy, Searcher, TantivyDocument, Term};

const WRITER_HEAP: usize = 1 << 30; // first harness: 1 GiB total
const MAX_THREADS: usize = 8; // first harness: same cap as tantivy's Index::writer()
const COMMIT_EVERY_BYTES: u64 = 64 << 20; // first harness: commit after each 64 MiB of raw ndjson
const RUNS: usize = 8;
const DICT: &str = if cfg!(feature = "sstable") { "sstable" } else { "fst" };
const DAY_MS: i64 = 86_400_000;

// ---------- shared: data, schema, index build, queries ----------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Span {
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

/// Same schema as the first harness. `extras` (groupby only) adds two fast fields:
/// `tokens` = inputTokens + outputTokens, and `startedAtDate` = startedAt as a date.
fn schema(extras: bool) -> Schema {
    let raw = TextOptions::default()
        .set_indexing_options(
            TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic),
        )
        .set_stored();
    let raw_fast = raw.clone().set_fast("raw");
    let mut b = Schema::builder();
    b.add_text_field("traceId", raw_fast.clone());
    b.add_text_field("spanId", raw_fast.clone());
    b.add_text_field("userId", raw_fast.clone());
    b.add_text_field("spanType", raw_fast.clone());
    b.add_text_field("model", raw_fast.clone());
    b.add_text_field("error", raw_fast);
    b.add_text_field("parentSpanId", raw);
    b.add_text_field("name", TextOptions::default().set_stored());
    b.add_i64_field("startedAt", INDEXED | FAST | STORED);
    b.add_i64_field("endedAt", STORED);
    b.add_u64_field("inputTokens", FAST | STORED);
    b.add_u64_field("outputTokens", FAST | STORED);
    b.add_text_field("input", TEXT | STORED);
    b.add_text_field("output", TEXT | STORED);
    if extras {
        b.add_u64_field("tokens", FAST);
        b.add_date_field("startedAtDate", FAST);
    }
    b.build()
}

struct F {
    trace_id: Field,
    span_id: Field,
    user_id: Field,
    span_type: Field,
    model: Field,
    error: Field,
    parent: Field,
    name: Field,
    started: Field,
    ended: Field,
    in_tok: Field,
    out_tok: Field,
    input: Field,
    output: Field,
    tokens: Option<Field>,
    started_date: Option<Field>,
}
impl F {
    fn new(sc: &Schema) -> F {
        let f = |n: &str| sc.get_field(n).unwrap();
        F {
            trace_id: f("traceId"),
            span_id: f("spanId"),
            user_id: f("userId"),
            span_type: f("spanType"),
            model: f("model"),
            error: f("error"),
            parent: f("parentSpanId"),
            name: f("name"),
            started: f("startedAt"),
            ended: f("endedAt"),
            in_tok: f("inputTokens"),
            out_tok: f("outputTokens"),
            input: f("input"),
            output: f("output"),
            tokens: sc.get_field("tokens").ok(),
            started_date: sc.get_field("startedAtDate").ok(),
        }
    }
}

fn make_doc(f: &F, s: Span) -> TantivyDocument {
    let mut d = TantivyDocument::default();
    d.add_text(f.trace_id, s.trace_id);
    d.add_text(f.span_id, s.span_id);
    d.add_text(f.user_id, s.user_id);
    d.add_text(f.span_type, s.span_type);
    d.add_text(f.name, s.name);
    for (fld, v) in [(f.model, s.model), (f.error, s.error), (f.parent, s.parent_span_id)] {
        if let Some(v) = v {
            d.add_text(fld, v); // null = field absent
        }
    }
    d.add_i64(f.started, s.started_at);
    d.add_i64(f.ended, s.ended_at);
    d.add_u64(f.in_tok, s.input_tokens);
    d.add_u64(f.out_tok, s.output_tokens);
    if let Some(t) = f.tokens {
        d.add_u64(t, s.input_tokens + s.output_tokens);
    }
    if let Some(t) = f.started_date {
        d.add_date(t, tantivy::DateTime::from_timestamp_millis(s.started_at));
    }
    d.add_text(f.input, s.input);
    d.add_text(f.output, s.output);
    d
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum()
}

/// Index build with the first harness's settings ("default" variant). Reused if the directory was already built
/// from the same ndjson file (same byte length), because the heavy build takes minutes.
fn build_index(data: &Path, dir: &Path, extras: bool) -> tantivy::Result<Value> {
    let path = data.join("spans.ndjson");
    let raw_bytes = fs::metadata(&path)?.len();
    let stamp = dir.with_extension("ingest.json");
    if let Ok(b) = fs::read(&stamp) {
        let v: Value = serde_json::from_slice(&b).unwrap();
        if v["raw_bytes"].as_u64() == Some(raw_bytes) && dir.join("meta.json").exists() {
            println!("reuse index {}", dir.display());
            return Ok(v);
        }
    }
    let _ = fs::remove_file(&stamp);
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let sc = schema(extras);
    let f = F::new(&sc);
    let threads = std::thread::available_parallelism()?.get().min(MAX_THREADS);
    let t0 = Instant::now();
    let index = Index::create_in_dir(dir, sc)?;
    let mut w: IndexWriter = index.writer_with_num_threads(threads, WRITER_HEAP)?;
    let (mut spans, mut commits, mut uncommitted) = (0u64, 0u64, 0u64);
    let mut r = BufReader::with_capacity(8 << 20, File::open(&path)?);
    let mut line = String::new();
    while r.read_line(&mut line)? > 0 {
        w.add_document(make_doc(&f, serde_json::from_str(&line).expect("bad span line")))?;
        spans += 1;
        uncommitted += line.len() as u64;
        if uncommitted >= COMMIT_EVERY_BYTES {
            w.commit()?;
            (commits, uncommitted) = (commits + 1, 0);
        }
        line.clear();
    }
    w.commit()?;
    w.wait_merging_threads()?;
    let stats = json!({
        "ingest_seconds": t0.elapsed().as_secs_f64(), "spans": spans, "disk_bytes": dir_bytes(dir), "raw_bytes": raw_bytes,
        "segments": index.searchable_segment_metas()?.len(), "threads": threads, "writer_heap_bytes": WRITER_HEAP,
        "commits": commits + 1, "term_dictionary": DICT, "extra_fields": extras,
    });
    println!("built index {} {stats}", dir.display());
    fs::write(&stamp, stats.to_string())?;
    Ok(stats)
}

fn term(f: Field, v: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(Term::from_field_text(f, v), IndexRecordOption::Basic))
}
fn all(qs: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    Box::new(BooleanQuery::intersection(qs))
}
/// "contains word W" = W in input OR in output.
fn word(f: &F, w: &str) -> Box<dyn Query> {
    Box::new(BooleanQuery::union(vec![term(f.input, w), term(f.output, w)]))
}
fn phrase(f: &F, p: &str) -> Box<dyn Query> {
    let ph = |fld| -> Box<dyn Query> { Box::new(PhraseQuery::new(p.split(' ').map(|w| Term::from_field_text(fld, w)).collect())) };
    Box::new(BooleanQuery::union(vec![ph(f.input), ph(f.output)]))
}
fn since(f: &F, from: i64) -> Box<dyn Query> {
    Box::new(RangeQuery::new(Bound::Included(Term::from_field_i64(f.started, from)), Bound::Unbounded))
}
/// Top 50 by startedAt desc, ties by spanId asc; ids from the fast field.
fn newest50(s: &Searcher, q: &dyn Query) -> Vec<String> {
    let c = TopDocs::with_limit(50).order_by((
        (SortByStaticFastValue::<i64>::for_field("startedAt"), Order::Desc),
        (SortByString::for_field("spanId"), Order::Asc),
    ));
    s.search(q, &c).unwrap().into_iter().map(|((_, id), _)| id.unwrap()).collect()
}
/// All spans of a trace, stored docs decoded, input + output copied out. Returns (spans, payload bytes).
fn fetch_trace(s: &Searcher, f: &F, tid: &str) -> (usize, usize) {
    let mut addrs: Vec<_> = s.search(&*term(f.trace_id, tid), &DocSetCollector).unwrap().into_iter().collect();
    addrs.sort();
    let mut bytes = 0;
    for a in &addrs {
        let d: TantivyDocument = s.doc(*a).unwrap();
        let i: String = d.get_first(f.input).unwrap().as_str().unwrap().to_owned();
        let o: String = d.get_first(f.output).unwrap().as_str().unwrap().to_owned();
        bytes += std::hint::black_box(&i).len() + std::hint::black_box(&o).len();
    }
    (addrs.len(), bytes)
}
fn run_agg(s: &Searcher, index: &Index, q: &dyn Query, req: &Value, limits: AggregationLimitsGuard) -> tantivy::Result<Value> {
    let agg: Aggregations = serde_json::from_value(req.clone()).unwrap();
    let c = AggregationCollector::from_aggs(agg, AggContextParams::new(limits, index.tokenizers().clone()));
    Ok(serde_json::to_value(s.search(q, &c)?).unwrap())
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}
fn pcts(v: &[f64]) -> Value {
    if v.is_empty() {
        return json!({ "n": 0 });
    }
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    let p = |q: f64| v[((v.len() as f64 * q).ceil() as usize).clamp(1, v.len()) - 1];
    json!({ "n": v.len(), "p50": p(0.5), "p99": p(0.99), "max": v[v.len() - 1] })
}

struct Kv(HashMap<String, String>);
impl Kv {
    fn new(args: &[String], allowed: &[&str]) -> Kv {
        Kv(args
            .iter()
            .map(|a| {
                let (k, v) = a.split_once('=').unwrap_or_else(|| panic!("expected key=value, got {a}"));
                assert!(allowed.contains(&k), "unknown key {k}; allowed: {allowed:?}");
                (k.to_string(), v.to_string())
            })
            .collect())
    }
    fn get<T: std::str::FromStr>(&self, k: &str, default: T) -> T {
        self.0.get(k).map(|v| v.parse().unwrap_or_else(|_| panic!("bad value for {k}"))).unwrap_or(default)
    }
    fn list<T: std::str::FromStr>(&self, k: &str, default: &str) -> Vec<T> {
        let s = self.0.get(k).map(String::as_str).unwrap_or(default);
        s.split(',').map(|v| v.parse().unwrap_or_else(|_| panic!("bad value for {k}"))).collect()
    }
}
fn truth_of(data: &Path) -> Value {
    serde_json::from_slice(&fs::read(data.join("truth.json")).unwrap()).unwrap()
}
fn write_result(out: &Path, v: &Value) {
    fs::write(out, serde_json::to_string_pretty(v).unwrap()).unwrap();
    println!("wrote {}", out.display());
}

// ---------- E1 fresh: commit every T ms under a paced writer, one reader thread ----------

struct Batch {
    added: Vec<(String, Instant)>, // (spanId, instant just before its add_document)
    trace: String,                 // a traceId that has at least one span in this commit
}

/// One round of the three reader queries. Returns the rare-word count.
fn three_queries(s: &Searcher, f: &F, rare: &str, common: &str, trace: Option<&str>, lat: &mut [Vec<f64>; 3]) -> usize {
    let t = Instant::now();
    let n = s.search(&*word(f, rare), &Count).unwrap();
    lat[0].push(ms(t));
    let t = Instant::now();
    std::hint::black_box(newest50(s, &*word(f, common)));
    lat[1].push(ms(t));
    if let Some(tid) = trace {
        let t = Instant::now();
        let (spans, _) = fetch_trace(s, f, tid);
        lat[2].push(ms(t));
        assert!(spans >= 1, "trace {tid} was committed but the reader found no span");
    }
    n
}
fn lat_json(lat: &[Vec<f64>; 3]) -> Value {
    json!({ "rare_count_ms": pcts(&lat[0]), "newest50_common_ms": pcts(&lat[1]), "fetch_trace_ms": pcts(&lat[2]) })
}

#[allow(clippy::too_many_arguments)]
fn fresh_one(data: &Path, dir: &Path, t_ms: u64, rate: f64, secs: f64, threads: usize, heap: usize, truth: &Value) -> tantivy::Result<Value> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let (rare, common) = (truth["needles"]["RARE"].as_str().unwrap(), truth["needles"]["COMMON"].as_str().unwrap());
    let sc = schema(false);
    let f = F::new(&sc);
    let index = Index::create_in_dir(dir, sc)?;
    let mut w: IndexWriter = index.writer_with_num_threads(threads, heap)?;
    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let (tx, rx) = mpsc::channel::<Batch>();
    let period = Duration::from_millis(t_ms);
    let mut lines = BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?);

    // writer state
    let (mut spans, mut bytes, mut rare_n, mut common_n) = (0u64, 0u64, 0usize, 0usize);
    let (mut commit_ms, mut commit_gap_ms, mut max_lag, mut eof) = (Vec::new(), Vec::new(), 0f64, false);
    let mut elapsed = 0f64;

    let (rd, wres) = std::thread::scope(|scope| {
        let (reader, f) = (&reader, &f);
        let rd = scope.spawn(move || {
            // reader thread: reload when the writer says a commit is done, else run the three queries
            let (mut tts, mut segs, mut lat) = (Vec::new(), Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
            let mut trace: Option<String> = None;
            loop {
                let (mut got, mut done) = (Vec::new(), false);
                loop {
                    match rx.try_recv() {
                        Ok(b) => got.push(b),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            done = true;
                            break;
                        }
                    }
                }
                if !got.is_empty() {
                    reader.reload().unwrap();
                    let s = reader.searcher();
                    for b in got {
                        // the oldest and the newest span of the commit must both be visible now
                        for (id, _) in [&b.added[0], &b.added[b.added.len() - 1]] {
                            assert_eq!(s.search(&*term(f.span_id, id), &Count).unwrap(), 1, "span {id} not searchable after commit + reload");
                        }
                        let visible = Instant::now();
                        tts.extend(b.added.iter().map(|(_, t)| visible.duration_since(*t).as_secs_f64() * 1e3));
                        trace = Some(b.trace);
                    }
                    segs.push(s.segment_readers().len());
                }
                if done {
                    break;
                }
                three_queries(&reader.searcher(), f, rare, common, trace.as_deref(), &mut lat);
                std::thread::sleep(Duration::from_millis(1)); // keeps the reader near 1 core or less, bounds the sample count
            }
            (tts, segs, lat, trace)
        });

        // writer: this thread. Span i is due at t0 + i / rate.
        let wres = (|| -> tantivy::Result<()> {
            let tx = tx; // dropped at the end of this closure: tells the reader to stop
            let mut pending: Vec<(String, Instant)> = Vec::new();
            let mut pending_trace = String::new();
            let mut line = String::new();
            let t0 = Instant::now();
            let (mut next_commit, mut last_commit) = (t0 + period, t0);
            loop {
                let now = Instant::now();
                let stop = now.duration_since(t0).as_secs_f64() >= secs || eof;
                if (now >= next_commit || stop) && !pending.is_empty() {
                    w.commit()?;
                    let end = Instant::now();
                    commit_ms.push(end.duration_since(now).as_secs_f64() * 1e3);
                    commit_gap_ms.push(now.duration_since(last_commit).as_secs_f64() * 1e3);
                    last_commit = now;
                    // next commit T after the start of this one; but always leave T/4 for adds if the commit was slow
                    next_commit = (now + period).max(end + period / 4);
                    tx.send(Batch { added: std::mem::take(&mut pending), trace: std::mem::take(&mut pending_trace) }).unwrap();
                    continue;
                }
                if stop {
                    elapsed = now.duration_since(t0).as_secs_f64();
                    return Ok(());
                }
                if now >= next_commit {
                    next_commit = now + period; // nothing to commit
                }
                let due = t0 + Duration::from_secs_f64(spans as f64 / rate);
                if due > now {
                    std::thread::sleep(due.min(next_commit).saturating_duration_since(now));
                    continue;
                }
                max_lag = max_lag.max(now.duration_since(due).as_secs_f64() * 1e3);
                line.clear();
                if lines.read_line(&mut line)? == 0 {
                    eof = true;
                    continue;
                }
                let s: Span = serde_json::from_str(&line).expect("bad span line");
                rare_n += (s.input.contains(rare) || s.output.contains(rare)) as usize;
                common_n += (s.input.contains(common) || s.output.contains(common)) as usize;
                if pending.is_empty() {
                    pending_trace = s.trace_id.clone();
                }
                pending.push((s.span_id.clone(), Instant::now()));
                w.add_document(make_doc(f, s))?;
                spans += 1;
                bytes += line.len() as u64;
            }
        })();
        (rd.join().unwrap(), wres)
    });
    wres?;
    let (tts, segs, lat, trace) = rd;
    assert_eq!(tts.len() as u64, spans, "every written span must have a time-to-searchable sample");

    let backlog = (elapsed * rate).floor() - spans as f64; // spans that were due but not written when the window closed
    let t = Instant::now();
    w.wait_merging_threads()?;
    let merge_wait_ms = ms(t);
    reader.reload()?;
    let s = reader.searcher();
    assert_eq!(s.num_docs(), spans, "docs in index != spans written");
    assert_eq!(s.search(&*word(&f, common), &Count)?, common_n, "common-word count != count seen by the writer");
    let mut after = [Vec::new(), Vec::new(), Vec::new()];
    for _ in 0..200 {
        let n = three_queries(&reader.searcher(), &f, rare, common, trace.as_deref(), &mut after);
        assert_eq!(n, rare_n, "rare-word count != count seen by the writer");
    }
    let r = json!({
        "commit_every_ms": t_ms, "target_spans_per_sec": rate, "window_secs": secs,
        "spans_written": spans, "achieved_spans_per_sec": spans as f64 / elapsed, "achieved_mb_per_sec": bytes as f64 / 1e6 / elapsed,
        "mean_span_bytes": bytes as f64 / spans.max(1) as f64,
        "writer_held_rate": !eof && backlog < rate * 0.5, "backlog_spans_at_end": backlog.max(0.0), "max_lag_behind_schedule_ms": max_lag,
        "input_file_ended_early": eof,
        "commit_ms": pcts(&commit_ms), "commit_start_to_start_ms": pcts(&commit_gap_ms),
        "time_to_searchable_ms": pcts(&tts),
        "segments_seen_by_reader": { "min": segs.iter().min(), "max": segs.iter().max(), "end_of_ingest": segs.last(),
            "after_merges": s.segment_readers().len(), "at_each_reload": segs },
        "query_ms_during_ingest": lat_json(&lat),
        "query_ms_after_merges": lat_json(&after),
        "wait_merging_threads_ms": merge_wait_ms, "disk_bytes": dir_bytes(dir),
        "rare_hits": rare_n, "common_hits": common_n,
    });
    println!(
        "T={t_ms}ms spans={spans} rate={:.0}/s held={} commit p50/p99/max={}/{}/{} tts p50/p99/max={}/{}/{} segs max={:?}",
        spans as f64 / elapsed, r["writer_held_rate"], r["commit_ms"]["p50"], r["commit_ms"]["p99"], r["commit_ms"]["max"],
        r["time_to_searchable_ms"]["p50"], r["time_to_searchable_ms"]["p99"], r["time_to_searchable_ms"]["max"], segs.iter().max()
    );
    drop(s);
    drop(reader);
    let _ = fs::remove_dir_all(dir); // throwaway index
    Ok(r)
}

fn fresh(data: &Path, work: &Path, out: &Path, profile: &str, kv: Kv) -> tantivy::Result<()> {
    let truth = truth_of(data);
    let rate: f64 = kv.get("rate", if profile == "heavy" { 200.0 } else { 2000.0 });
    let (secs, threads, heap_mb): (f64, usize, usize) = (kv.get("secs", 60.0), kv.get("threads", 1), kv.get("heap_mb", 1024));
    let mut grid = Vec::new();
    for t_ms in kv.list::<u64>("ts", "200,1000,5000") {
        grid.push(fresh_one(data, &work.join(format!("fresh-{profile}-{t_ms}")), t_ms, rate, secs, threads, heap_mb << 20, &truth)?);
    }
    write_result(out, &json!({
        "experiment": "fresh", "engine": "tantivy", "version": tantivy::version_string(), "profile": profile,
        "settings": format!(
            "1 writer thread replays spans.ndjson from the start at a wall-clock paced rate (JSON parse + add_document + commit all on that thread; {threads} tantivy indexing thread(s), writer heap {heap_mb} MB, default LogMergePolicy, merges run in tantivy's background threads). Commit: due every T ms after the start of the last commit, and not sooner than T/4 after its end. Reader: 1 thread, ReloadPolicy::Manual; the writer sends a signal after each commit() returns and the reader calls reload() before its next query. Manual was chosen because writer and reader are in one process: OnCommitWithDelay finds commits by polling meta.json every 500 ms (tantivy file_watcher.rs), which would add up to 500 ms. Reader loop: rare-word count, newest-50 with common word, fetch one committed trace with payload, then sleep 1 ms. time_to_searchable = from just before add_document(span) to after the reader reloaded and a term query on the oldest and newest spanId of that commit returned 1; one sample per span. Queries are single-threaded. A fresh index per T; the index is deleted at the end."),
        "indexing_threads": threads, "writer_heap_bytes": heap_mb << 20, "search_threads": 1, "grid": grid,
    }));
    Ok(())
}

// ---------- E2 io: a Directory that logs every read ----------

type ReadLog = Arc<Mutex<Vec<(String, usize, usize, usize)>>>; // (file, offset, length, file length)

/// Wraps MmapDirectory. Every FileHandle::read_bytes (and atomic_read) is logged. With mmap a read_bytes call costs
/// nothing by itself, but it is the exact range a non-mmap Directory (object storage) would have to fetch.
#[derive(Clone, Debug)]
struct LogDir {
    inner: MmapDirectory,
    log: ReadLog,
}
#[derive(Debug)]
struct LogHandle {
    inner: Arc<dyn FileHandle>,
    name: String,
    log: ReadLog,
}
impl HasLen for LogHandle {
    fn len(&self) -> usize {
        self.inner.len()
    }
}
impl FileHandle for LogHandle {
    fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
        self.log.lock().unwrap().push((self.name.clone(), r.start, r.len(), self.inner.len()));
        self.inner.read_bytes(r)
    }
}
impl Directory for LogDir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let inner = self.inner.get_file_handle(path)?;
        Ok(Arc::new(LogHandle { inner, name: path.to_string_lossy().into_owned(), log: self.log.clone() }))
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        let b = self.inner.atomic_read(path)?;
        self.log.lock().unwrap().push((path.to_string_lossy().into_owned(), 0, b.len(), b.len()));
        Ok(b)
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        self.inner.delete(path)
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        self.inner.open_write(path)
    }
    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        self.inner.atomic_write(path, data)
    }
    fn sync_directory(&self) -> io::Result<()> {
        self.inner.sync_directory()
    }
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.inner.acquire_lock(lock)
    }
    fn watch(&self, cb: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(cb)
    }
}

fn ext_of(name: &str) -> String {
    if name.ends_with(".json") {
        name.to_string() // meta.json, .managed.json
    } else {
        name.rsplit('.').next().unwrap().to_string()
    }
}

/// Ranges of one file merged when the hole between them is <= gap. Returns (number of ranges, bytes incl. holes).
fn coalesce(log: &[(String, usize, usize, usize)], gap: usize) -> (usize, usize) {
    let mut by_file: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for (f, off, len, _) in log {
        by_file.entry(f).or_default().push((*off, off + len));
    }
    let (mut n, mut bytes) = (0, 0);
    for v in by_file.values_mut() {
        v.sort();
        let mut cur = v[0];
        for &(a, b) in &v[1..] {
            if a <= cur.1 + gap {
                cur.1 = cur.1.max(b);
            } else {
                n += 1;
                bytes += cur.1 - cur.0;
                cur = (a, b);
            }
        }
        n += 1;
        bytes += cur.1 - cur.0;
    }
    (n, bytes)
}

fn read_summary(log: &ReadLog, gap: usize) -> Value {
    let log: Vec<_> = std::mem::take(&mut *log.lock().unwrap()).into_iter().filter(|r| r.2 > 0).collect(); // zero-length reads dropped
    // per file type: (read calls, bytes, files touched -> file length, whole-file reads, whole-file bytes)
    let mut ext: BTreeMap<String, (u64, u64, BTreeMap<&str, usize>, u64, u64)> = BTreeMap::new();
    for (f, off, len, flen) in &log {
        let e = ext.entry(ext_of(f)).or_default();
        e.0 += 1;
        e.1 += *len as u64;
        e.2.insert(f, *flen);
        if *off == 0 && len == flen {
            e.3 += 1;
            e.4 += *len as u64;
        }
    }
    let mut big: Vec<_> = log.iter().collect();
    big.sort_by_key(|r| std::cmp::Reverse(r.2));
    big.dedup();
    let (cn, cb) = coalesce(&log, gap);
    let (dn, db) = coalesce(&log, 0);
    json!({
        "read_calls": log.len(), "distinct_files": log.iter().map(|r| &r.0).collect::<BTreeSet<_>>().len(),
        "bytes": log.iter().map(|r| r.2).sum::<usize>(),
        "coalesced_reads": cn, "coalesced_bytes": cb, // ranges of one file merged if the hole is <= gap; bytes include the holes
        "distinct_ranges": dn, "distinct_bytes": db, // overlapping/adjacent ranges merged, no holes: bytes with repeat reads removed
        "by_file_type": ext.iter().map(|(k, e)| (k.clone(), json!({ "read_calls": e.0, "bytes": e.1, "files": e.2.len(),
            "total_bytes_of_those_files": e.2.values().sum::<usize>(), "whole_file_reads": e.3, "whole_file_bytes": e.4 }))).collect::<serde_json::Map<_, _>>(),
        "whole_file_reads": ext.values().map(|e| e.3).sum::<u64>(),
        "largest_reads": big.iter().take(8).map(|(f, off, len, flen)| json!({ "type": ext_of(f), "offset": off, "bytes": len, "file_bytes": flen })).collect::<Vec<_>>(),
    })
}

fn io_query(name: &str, s: &Searcher, index: &Index, f: &F, truth: &Value) -> (Value, Value) {
    let needle = |k: &str| truth["needles"][k].as_str().unwrap();
    let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    match name {
        "Q1" => (json!(s.search(&*word(f, needle("RARE")), &Count).unwrap()), truth["q1_rare_spans"].clone()),
        "Q2" => (json!(newest50(s, &*word(f, needle("COMMON")))), truth["q2_newest50"].clone()),
        "Q3" => (json!(s.search(&*phrase(f, needle("PHRASE")), &Count).unwrap()), truth["q3_phrase_spans"].clone()),
        "Q4" => {
            let tr = &truth["q4_traces"][0];
            (json!(fetch_trace(s, f, tr["traceId"].as_str().unwrap()).0), tr["spans"].clone())
        }
        "Q6" => {
            let req = json!({ "m": { "terms": { "field": "model" },
                "aggs": { "i": { "sum": { "field": "inputTokens" } }, "o": { "sum": { "field": "outputTokens" } } } } });
            let q = all(vec![term(f.span_type, "model_generation"), since(f, agg_from)]);
            let v = run_agg(s, index, &*q, &req, Default::default()).unwrap();
            (json!(sums_by_key(&v["m"])), truth["q6_tokens_by_model"].clone())
        }
        "Q8" => {
            let q = all(vec![word(f, needle("COMMON")), term(f.span_type, "tool_call"), since(f, agg_from)]);
            (json!(s.search(&*q, &Count).unwrap()), truth["q8_spans"].clone())
        }
        _ => unreachable!(),
    }
}

fn io(data: &Path, work: &Path, out: &Path, profile: &str, kv: Kv) -> tantivy::Result<()> {
    let truth = truth_of(data);
    let gap: usize = kv.get("gap", 64 << 10);
    let dir = work.join(format!("{profile}-base-{DICT}"));
    let ing = build_index(data, &dir, false)?;
    let mut files: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for e in fs::read_dir(&dir)? {
        let e = e?;
        let x = files.entry(ext_of(&e.file_name().to_string_lossy())).or_default();
        *x = (x.0 + 1, x.1 + e.metadata()?.len());
    }
    let log: ReadLog = Default::default();
    let mut open = Value::Null;
    let mut queries = serde_json::Map::new();
    for name in ["Q1", "Q2", "Q3", "Q4", "Q6", "Q8"] {
        // a fresh Index + IndexReader per query: nothing is left over from the query before
        log.lock().unwrap().clear();
        let index = Index::open(LogDir { inner: MmapDirectory::open(&dir)?, log: log.clone() })?;
        let o1 = read_summary(&log, gap);
        let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        let o2 = read_summary(&log, gap);
        assert!(o1["read_calls"].as_u64().unwrap() > 0 && o2["read_calls"].as_u64().unwrap() > 0, "no read logged at open");
        if open.is_null() {
            open = json!({ "index_open": o1, "reader_open_all_segments": o2 });
        }
        let f = F::new(&index.schema());
        let mut runs = Vec::new();
        for _ in 0..2 {
            let (got, want) = io_query(name, &reader.searcher(), &index, &f, &truth);
            assert_eq!(got, want, "{name} answer != truth");
            runs.push(read_summary(&log, gap));
        }
        assert!(runs[0]["read_calls"].as_u64().unwrap() > 0, "{name}: first run logged no read");
        println!(
            "{name} first run: {} reads, {} files, {} bytes, coalesced {} reads / {} bytes | second run: {} reads, {} bytes",
            runs[0]["read_calls"], runs[0]["distinct_files"], runs[0]["bytes"], runs[0]["coalesced_reads"], runs[0]["coalesced_bytes"],
            runs[1]["read_calls"], runs[1]["bytes"]
        );
        queries.insert(name.into(), json!({ "ok": true, "first_run": runs[0], "second_run_same_reader": runs[1] }));
    }
    for k in ["index_open", "reader_open_all_segments"] {
        println!("{k}: {} reads, {} bytes, {} whole-file reads; by type {}", open[k]["read_calls"], open[k]["bytes"], open[k]["whole_file_reads"], open[k]["by_file_type"]);
    }
    write_result(out, &json!({
        "experiment": "io", "engine": "tantivy", "version": tantivy::version_string(), "profile": profile,
        "term_dictionary": DICT,
        "settings": format!(
            "Directory = wrapper over MmapDirectory that logs every FileHandle::read_bytes(range) and atomic_read; zero-length reads dropped. With mmap the call is free, but the range is what tantivy asks any Directory for, so it is what an object-storage Directory must fetch. Tantivy asks for whole slices and then touches only some pages; bytes here are bytes ASKED FOR, an upper bound of bytes touched. Index built like the first harness (same schema, commit every 64 MiB, default merge policy, no force merge). Term dictionary: {DICT}. For each query: new Index::open + new IndexReader (opens every segment), run 1, run 2 on the same reader. coalesced = ranges of one file merged when the hole is <= {gap} bytes (bytes include holes). Search is single-threaded; doc store cache 100 blocks (default)."),
        "index": ing, "index_files_by_type": files.iter().map(|(k, v)| (k.clone(), json!({ "files": v.0, "bytes": v.1 }))).collect::<serde_json::Map<_, _>>(),
        "search_threads": 1, "indexing_threads": ing["threads"], "writer_heap_bytes": ing["writer_heap_bytes"],
        "open": open, "queries": queries,
    }));
    Ok(())
}

// ---------- E3 bigspan: 1 / 10 / 50 MB spans ----------

fn peak_rss_bytes() -> u64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 } // macOS: bytes, Linux: KiB
}

/// Same vocabulary and Zipf-like pick as gen.mjs; `bytes` of lowercase words joined by one space.
fn big_text(bytes: usize) -> String {
    let words = fs::read_to_string("/usr/share/dict/words").expect("/usr/share/dict/words");
    let vocab: Vec<&str> =
        words.lines().filter(|w| (3..=12).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())).take(60_000).collect();
    let mut s: u64 = 0x9e3779b97f4a7c15;
    let mut out = String::with_capacity(bytes + 16);
    while out.len() < bytes {
        s ^= s << 13; // xorshift64
        s ^= s >> 7;
        s ^= s << 17;
        let r = (s >> 11) as f64 / (1u64 << 53) as f64;
        out.push_str(vocab[(vocab.len() as f64 * r * r * r) as usize]);
        out.push(' ');
    }
    out.pop();
    out
}

/// One (size, heap) case in its own process, so that peak RSS belongs to this case only.
fn bigspan_one(data: &Path, work: &Path, size_mb: usize, n: usize, heap_mb: usize) -> tantivy::Result<Value> {
    let dir = work.join(format!("bigspan-{size_mb}m-{heap_mb}h"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let sc = schema(false);
    let f = F::new(&sc);
    let index = Index::create_in_dir(&dir, sc)?;
    let mut w: IndexWriter = index.writer_with_num_threads(1, heap_mb << 20)?; // 1 thread: the whole heap is one budget
    let mut base_docs = 0u64;
    for line in BufReader::new(File::open(data.join("spans.ndjson"))?).lines() {
        w.add_document(make_doc(&f, serde_json::from_str(&line?).expect("bad span line")))?;
        base_docs += 1;
    }
    w.commit()?;
    let base_bytes = dir_bytes(&dir);

    let base = big_text(size_mb << 20);
    let mid = base.len() / 2 + base[base.len() / 2..].find(' ').unwrap();
    let end_pos = base.split(' ').count() as u64 + 2; // 0-based token position of the end needle: base words + mid needle + "zqtail"
    let id = |i: usize| format!("zqbig{size_mb}m{heap_mb}h{i}");
    let rss_before = peak_rss_bytes();
    let t = Instant::now();
    let mut doc_bytes = 0;
    for i in 0..n {
        let text = format!("{} zqmid{} {} zqtail zqend{}", &base[..mid], id(i), &base[mid + 1..], id(i));
        doc_bytes = text.len();
        let s = Span {
            trace_id: "bigtrace".into(), user_id: "user_big".into(), span_id: id(i), parent_span_id: None, name: "big".into(),
            span_type: "tool_call".into(), model: None, started_at: 0, ended_at: 0, input_tokens: 0, output_tokens: 0,
            error: None, input: "big span".into(), output: text,
        };
        w.add_document(make_doc(&f, s))?;
    }
    let add_ms = ms(t);
    let t2 = Instant::now();
    w.commit()?;
    let (commit_ms, total_ms) = (ms(t2), ms(t));
    let rss_commit = peak_rss_bytes();
    drop(base);
    let segments_at_commit = index.searchable_segment_metas()?.len();
    let size_at_commit = dir_bytes(&dir);
    let t = Instant::now();
    w.wait_merging_threads()?;
    let merge_ms = ms(t);
    let rss_merge = peak_rss_bytes();

    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let s = reader.searcher();
    assert_eq!(s.num_docs(), base_docs + n as u64, "big documents are missing from the index");
    let count = |q: &dyn Query| s.search(q, &Count).unwrap();
    let ph = |a: &str, b: &str| PhraseQuery::new(vec![Term::from_field_text(f.output, a), Term::from_field_text(f.output, b)]);
    let (mut end_term, mut mid_term, mut end_phrase, mut reversed_no_match, mut stored_ok) = (true, true, true, true, true);
    let (mut fetch_ms, mut query_ms) = (Vec::new(), Vec::new());
    for i in 0..n {
        let (end, midw) = (format!("zqend{}", id(i)), format!("zqmid{}", id(i)));
        let t = Instant::now();
        end_term &= count(&*term(f.output, &end)) == 1;
        mid_term &= count(&*term(f.output, &midw)) == 1;
        end_phrase &= count(&ph("zqtail", &end)) == 1;
        reversed_no_match &= count(&ph(&end, "zqtail")) == 0;
        query_ms.push(ms(t));
        let hit = s.search(&*term(f.span_id, &id(i)), &TopDocs::with_limit(1).order_by_score())?;
        assert_eq!(hit.len(), 1, "big document {} not found by spanId", id(i));
        let t = Instant::now();
        let d: TantivyDocument = s.doc(hit[0].1)?;
        let o: String = d.get_first(f.output).unwrap().as_str().unwrap().to_owned();
        fetch_ms.push(ms(t));
        stored_ok &= o.len() == doc_bytes && o.ends_with(&end);
    }
    assert!(mid_term, "needle in the middle of a big document not found");
    let r = json!({
        "ok": end_term && end_phrase && reversed_no_match && stored_ok,
        "doc_bytes": doc_bytes, "docs": n, "end_needle_token_position": end_pos,
        "position_past_2_16": end_pos > 1 << 16, "position_past_2_24": end_pos > 1 << 24,
        "add_document_ms_total": add_ms, "commit_ms": commit_ms, "add_plus_commit_ms": total_ms,
        "mb_per_sec": (doc_bytes * n) as f64 / 1e6 / (total_ms / 1e3),
        "wait_merging_threads_ms": merge_ms, "segments_after_commit": segments_at_commit, "segments_after_merges": s.segment_readers().len(),
        "peak_rss_bytes_before_big_docs": rss_before, "peak_rss_bytes_after_commit": rss_commit,
        "peak_rss_bytes_after_merges": rss_merge, "peak_rss_bytes_end": peak_rss_bytes(),
        "index_bytes_dev_only": base_bytes, "index_bytes_added_at_commit": size_at_commit - base_bytes,
        "index_bytes_added_after_merges": dir_bytes(&dir) as i64 - base_bytes as i64,
        "term_query_finds_end_needle": end_term, "term_query_finds_middle_needle": mid_term,
        "phrase_query_at_end_works": end_phrase, "reversed_phrase_has_no_match": reversed_no_match,
        "four_needle_queries_ms": pcts(&query_ms),
        "stored_doc_fetch_ms": pcts(&fetch_ms), "stored_doc_identical_length_and_tail": stored_ok,
    });
    drop(s);
    drop(reader);
    let _ = fs::remove_dir_all(&dir);
    Ok(r)
}

fn bigspan(data: &Path, work: &Path, out: &Path, profile: &str, kv: Kv) -> tantivy::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cases = Vec::new();
    let mut any_ok = false;
    for heap_mb in kv.list::<usize>("heaps", "50,1024") {
        for g in kv.list::<String>("grid", "1x10,10x10,50x10,200x1") {
            let (size_mb, n) = g.split_once('x').expect("grid item = <MB>x<docs>");
            let o = std::process::Command::new(&exe)
                .args(["bigspan-one", data.to_str().unwrap(), work.to_str().unwrap(), size_mb, n, &heap_mb.to_string()])
                .output()?;
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let result: Option<Value> = stdout.lines().last().and_then(|l| serde_json::from_str(l).ok());
            any_ok |= result.as_ref().is_some_and(|r| r["ok"] == true);
            println!("size={size_mb}MB n={n} heap={heap_mb}MB exit={} {}", o.status, result.as_ref().map(|r| r.to_string()).unwrap_or_default());
            let tail: String = stderr.chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect();
            cases.push(json!({ "size_mb": size_mb.parse::<u64>().unwrap(), "docs": n.parse::<u64>().unwrap(), "writer_heap_mb": heap_mb,
                "exit": o.status.to_string(), "result": result, "stderr_tail": tail }));
        }
    }
    write_result(out, &json!({
        "experiment": "bigspan", "engine": "tantivy", "version": tantivy::version_string(), "profile": profile,
        "settings": "Each case = its own process (so peak RSS from getrusage belongs to the case): new index, the profile's spans added and committed, then N big documents added + 1 commit. 1 indexing thread, so the writer heap is one budget. Big text = words from /usr/share/dict/words filtered and picked like gen.mjs, in the `output` field (stored + indexed with positions); needle zqmid<id> in the middle, text ends with `zqtail zqend<id>`. The generator's base text (1 x size) is alive during add + commit and is inside the RSS numbers; peak_rss_bytes_before_big_docs is the baseline with it. add_document only puts the document in tantivy's queue (bounded at 10,000 documents, not bytes), so several big documents can wait in RAM at once. Phrase check: `zqtail zqend<id>` = 1 hit and the reversed order = 0 hits. Search single-threaded.",
        "limits_read_from_tantivy_0_27_source": {
            "writer_heap_per_thread_min_bytes": 15_000_000, "writer_heap_per_thread_max_bytes": u32::MAX as u64 - 1_000_000,
            "max_token_len_bytes": 65530, "default_tokenizer_drops_tokens_longer_than_bytes": 40,
            "doc_store_block_bytes": 16384, "add_document_queue_bound_docs": 10_000,
        },
        "indexing_threads": 1, "search_threads": 1, "cases": cases,
    }));
    assert!(any_ok, "no bigspan case passed all its checks");
    Ok(())
}

// ---------- E4 groupby: aggregation API with many groups ----------

/// terms buckets with sub-aggs "i" and "o" -> { key: i + o }
fn sums_by_key(agg: &Value) -> BTreeMap<String, u64> {
    let sum = |b: &Value| (b["i"]["value"].as_f64().unwrap() + b["o"]["value"].as_f64().unwrap()) as u64;
    agg["buckets"].as_array().unwrap().iter().map(|b| (b["key"].as_str().unwrap().to_string(), sum(b))).collect()
}
fn top50(mut v: Vec<(String, u64)>) -> Vec<(String, u64)> {
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0))); // sum desc, traceId asc
    v.truncate(50);
    v
}
/// histogram buckets -> { day number since 1970 : count }, empty days dropped
fn days(agg: &Value) -> BTreeMap<String, u64> {
    let it = agg["buckets"].as_array().unwrap().iter();
    it.filter(|b| b["doc_count"].as_u64().unwrap() > 0)
        .map(|b| (((b["key"].as_f64().unwrap() / DAY_MS as f64).floor() as i64).to_string(), b["doc_count"].as_u64().unwrap()))
        .collect()
}

/// 8 runs with a fresh Searcher each; all 8 answers must be the same.
fn bench8(reader: &IndexReader, run: impl Fn(&Searcher) -> tantivy::Result<Value>) -> (Value, Value) {
    let (mut times, mut first) = (Vec::new(), Value::Null);
    for i in 0..RUNS {
        let t = Instant::now();
        let s = reader.searcher();
        match run(&s) {
            Ok(v) => {
                times.push(ms(t));
                if i == 0 {
                    first = v;
                } else {
                    assert_eq!(v, first, "answer changed between runs");
                }
            }
            Err(e) => return (Value::Null, json!({ "ok": false, "error": e.to_string() })),
        }
    }
    (first, json!({ "cold_ms": times[0], "warm_ms": times[1..] }))
}

fn groupby(data: &Path, work: &Path, out: &Path, profile: &str, kv: Kv) -> tantivy::Result<()> {
    let truth = truth_of(data);
    let common = truth["needles"]["COMMON"].as_str().unwrap();
    let traces = truth["traces"].as_u64().unwrap();
    let dir = work.join(format!("{profile}-agg-{DICT}"));
    let ing = build_index(data, &dir, true)?;
    let search_threads: usize = kv.get("search_threads", 1);
    let default_buckets: u32 = kv.get("default_bucket_limit", 65_000); // tantivy's DEFAULT_BUCKET_LIMIT; lower it to test the error path
    let t = Instant::now();
    let mut index = Index::open_in_dir(&dir)?;
    if search_threads > 1 {
        index.set_multithread_executor(search_threads)?;
    }
    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let open_ms = ms(t);
    let f = F::new(&index.schema());
    let default_limits = || AggregationLimitsGuard::new(None, Some(default_buckets));
    let raised_limits = || AggregationLimitsGuard::new(Some(8 << 30), Some(u32::MAX));
    let sums = json!({ "i": { "sum": { "field": "inputTokens" } }, "o": { "sum": { "field": "outputTokens" } } });
    let all_groups = traces as u32 + 1; // "size" that returns every trace
    let by_user = json!({ "g": { "terms": { "field": "userId", "size": 1000 }, "aggs": sums } });
    let by_trace = json!({ "g": { "terms": { "field": "traceId", "size": all_groups, "segment_size": all_groups }, "aggs": sums } });
    let complete = |v: &Value| assert_eq!(v["g"]["sum_other_doc_count"], 0, "terms aggregation dropped groups");

    let mut answers = serde_json::Map::new();
    let mut q = serde_json::Map::new();
    macro_rules! put {
        ($k:expr, $note:expr, $r:expr $(,)?) => {{
            let (answer, mut timing): (Value, Value) = $r;
            timing["note"] = json!($note);
            println!("{}: {}", $k, timing);
            answers.insert($k.to_string(), answer);
            q.insert($k.to_string(), timing);
        }};
    }

    put!("a", "terms(userId, size 1000) + 2 sum sub-aggs, added in the client; default limits", bench8(&reader, |s| {
        let v = run_agg(s, &index, &AllQuery, &by_user, default_limits())?;
        complete(&v);
        Ok(json!(sums_by_key(&v["g"])))
    }));

    // (b) all groups come back and the client picks the top 50: the API cannot order by a sum of two fields.
    let b_default = run_agg(&reader.searcher(), &index, &AllQuery, &by_trace, default_limits()).err().map(|e| e.to_string());
    let b_limits = || if b_default.is_some() { raised_limits() } else { default_limits() };
    put!(
        "b",
        &format!(
            "terms(traceId, size = segment_size = {all_groups} = every trace) + 2 sum sub-aggs; client adds, sorts, keeps 50. With default limits (bucket limit {default_buckets}, memory 500 MB): {}",
            match &b_default {
                Some(e) => format!("FAILS with `{e}`; timed runs use memory limit 8 GiB + bucket limit u32::MAX"),
                None => "works; timed runs use default limits".to_string(),
            }
        ),
        bench8(&reader, |s| {
            let v = run_agg(s, &index, &AllQuery, &by_trace, b_limits())?;
            complete(&v);
            Ok(json!(top50(sums_by_key(&v["g"]).into_iter().collect())))
        }),
    );

    // (b2) the cheap way: precomputed `tokens` field, terms ordered by its sum, size 50. Per-segment top lists, so it can be wrong.
    let by_trace_top = json!({ "g": { "terms": { "field": "traceId", "size": 50, "order": { "s": "desc" } },
        "aggs": { "s": { "sum": { "field": "tokens" } } } } });
    let b2 = bench8(&reader, |s| {
        let v = run_agg(s, &index, &AllQuery, &by_trace_top, default_limits())?;
        let it = v["g"]["buckets"].as_array().unwrap().iter();
        Ok(json!(top50(it.map(|b| (b["key"].as_str().unwrap().to_string(), b["s"]["value"].as_f64().unwrap() as u64)).collect())))
    });
    let b2_exact = b2.0 == answers["b"];
    put!(
        "b2_top50_ordered_by_sum",
        &format!("extra fast field tokens = inputTokens + outputTokens; terms(traceId, size 50, order by sum(tokens) desc, segment_size default = 500), default limits. Each segment returns only its own top 500, so the answer is approximate. Equal to the exact answer (b) on this data: {b2_exact}"),
        b2,
    );

    put!("c", "histogram(startedAt i64, interval 86400000 ms); empty buckets dropped in the client; default limits", bench8(&reader, |s| {
        let req = json!({ "g": { "histogram": { "field": "startedAt", "interval": DAY_MS } } });
        Ok(json!(days(&run_agg(s, &index, &AllQuery, &req, default_limits())?["g"])))
    }));
    put!("c2_date_histogram", "date_histogram needs a date field: extra fast field startedAtDate (seconds precision), fixed_interval 1d", bench8(&reader, |s| {
        let req = json!({ "g": { "date_histogram": { "field": "startedAtDate", "fixed_interval": "1d" } } });
        Ok(json!(days(&run_agg(s, &index, &AllQuery, &req, default_limits())?["g"])))
    }));
    assert_eq!(answers["c"], answers["c2_date_histogram"], "histogram and date_histogram disagree");

    put!("d", "same as (a) with query: COMMON in input OR output", bench8(&reader, |s| {
        let v = run_agg(s, &index, &*word(&f, common), &by_user, default_limits())?;
        complete(&v);
        Ok(json!(sums_by_key(&v["g"])))
    }));
    put!("d_filter_only", "count of spans with COMMON, no aggregation (the text filter by itself)", bench8(&reader, |s| {
        Ok(json!(s.search(&*word(&f, common), &Count)?))
    }));

    let spans = reader.searcher().num_docs();
    assert_eq!(spans, truth["spans"].as_u64().unwrap(), "span count in index != truth");
    assert_eq!(answers["d_filter_only"], truth["q2_common_spans"], "COMMON span count != truth");
    assert!(answers["a"].as_object().unwrap().len() <= 500, "more than 500 users");
    write_result(out, &json!({
        "experiment": "groupby", "engine": "tantivy", "version": tantivy::version_string(), "profile": profile,
        "settings": format!(
            "Index built like the first harness plus 2 extra fast fields (tokens, startedAtDate); {} segments, no force merge. New process, 1 IndexReader, fresh Searcher per run, {search_threads} search thread(s), mmap directory; cold_ms = first run, OS file cache not cleared. Index open {open_ms:.2} ms (not in query times). Aggregation limits: tantivy default = 500 MB memory + 65000 buckets. Answers are compared with DuckDB by groupby-duckdb.mjs, which adds the `duckdb` and `equal` blocks to this file.",
            ing["segments"]),
        "index": ing, "search_threads": search_threads, "indexing_threads": ing["threads"], "writer_heap_bytes": ing["writer_heap_bytes"],
        "spans": spans, "groups": { "users": answers["a"].as_object().unwrap().len(), "traces": traces, "days": answers["c"].as_object().unwrap().len(),
            "users_with_common_word": answers["d"].as_object().unwrap().len() },
        "b_fails_with_default_limits": b_default, "b2_equals_exact_answer": b2_exact,
        "tantivy": q, "answers": answers,
    }));
    Ok(())
}

fn main() -> tantivy::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.get(1).map(String::as_str) == Some("bigspan-one") {
        // child of `bigspan`: <data> <work> <size_mb> <docs> <heap_mb>; prints one JSON line
        let r = bigspan_one(Path::new(&a[2]), Path::new(&a[3]), a[4].parse().unwrap(), a[5].parse().unwrap(), a[6].parse().unwrap())?;
        println!("{r}");
        return Ok(());
    }
    if a.len() < 6 {
        panic!("usage: tantivy-deep <fresh|io|bigspan|groupby> <data_dir> <work_dir> <out.json> <profile> [key=value ...]");
    }
    let (data, work, out, profile) = (PathBuf::from(&a[2]), PathBuf::from(&a[3]), PathBuf::from(&a[4]), a[5].as_str());
    let kv = |allowed: &[&str]| Kv::new(&a[6..], allowed);
    match a[1].as_str() {
        "fresh" => fresh(&data, &work, &out, profile, kv(&["rate", "secs", "ts", "threads", "heap_mb"])),
        "io" => io(&data, &work, &out, profile, kv(&["gap"])),
        "bigspan" => bigspan(&data, &work, &out, profile, kv(&["grid", "heaps"])),
        "groupby" => groupby(&data, &work, &out, profile, kv(&["search_threads", "default_bucket_limit"])),
        e => panic!("unknown experiment {e}"),
    }
}
