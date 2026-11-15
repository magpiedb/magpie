// Tantivy (as a Rust library) harness for bench/SPEC.md.
//   tantivy-bench ingest <data_dir> <index_dir> <variant>
//   tantivy-bench query  <data_dir> <index_dir> <variant> <profile> <result.json>
// variants: default | shuffled (random ingest order) | merged1 (force-merge to 1 segment)
//           | ordered (1 indexing thread, so doc order = file order)
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::ops::Bound;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};
use tantivy::aggregation::agg_req::Aggregations;
use tantivy::aggregation::{AggContextParams, AggregationCollector};
use tantivy::collector::sort_key::{SortByStaticFastValue, SortByString};
use tantivy::collector::{Collector, Count, DocSetCollector, SegmentCollector, TopDocs};
use tantivy::columnar::StrColumn;
use tantivy::query::{BooleanQuery, ExistsQuery, PhraseQuery, Query, RangeQuery, TermQuery, TermSetQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value as _, FAST, INDEXED, STORED, TEXT,
};
use tantivy::{
    DocId, Index, IndexReader, IndexWriter, Order, ReloadPolicy, Score, Searcher, SegmentOrdinal, SegmentReader,
    TantivyDocument, Term,
};

const WRITER_HEAP: usize = 1 << 30; // 1 GiB total, split over the indexing threads
const MAX_THREADS: usize = 8; // same cap as tantivy's own Index::writer()
const COMMIT_EVERY_BYTES: u64 = 64 << 20; // commit after each 64 MiB of raw ndjson, like a live store that commits every second or two
const RUNS: usize = 8;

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

fn schema() -> Schema {
    // raw = one untokenized term, no fieldnorms (ids are never scored).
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
    b.add_text_field("error", raw_fast); // fast => ExistsQuery can answer "error is not null"
    b.add_text_field("parentSpanId", raw);
    b.add_text_field("name", TextOptions::default().set_stored());
    b.add_i64_field("startedAt", INDEXED | FAST | STORED);
    b.add_i64_field("endedAt", STORED);
    b.add_u64_field("inputTokens", FAST | STORED);
    b.add_u64_field("outputTokens", FAST | STORED);
    b.add_text_field("input", TEXT | STORED); // default tokenizer, freqs + positions
    b.add_text_field("output", TEXT | STORED);
    b.build()
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum()
}

fn ingest(data: &Path, dir: &Path, variant: &str) -> tantivy::Result<()> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let sc = schema();
    let f = |n: &str| sc.get_field(n).unwrap();
    let (trace_id, span_id, user_id, span_type, model, error, parent, name) =
        (f("traceId"), f("spanId"), f("userId"), f("spanType"), f("model"), f("error"), f("parentSpanId"), f("name"));
    let (started, ended, in_tok, out_tok, input, output) =
        (f("startedAt"), f("endedAt"), f("inputTokens"), f("outputTokens"), f("input"), f("output"));
    let path = data.join("spans.ndjson");
    let raw_bytes = fs::metadata(&path)?.len();

    // shuffled: line offset table + Fisher-Yates with a fixed seed. Not part of the timed ingest (test scaffolding).
    let t_scan = Instant::now();
    let mut order: Vec<(u64, u32)> = Vec::new();
    if variant == "shuffled" {
        let mut r = BufReader::with_capacity(8 << 20, File::open(&path)?);
        let (mut off, mut buf) = (0u64, Vec::new());
        loop {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            order.push((off, n as u32));
            off += n as u64;
        }
        let mut s: u64 = 0x9e3779b97f4a7c15;
        for i in (1..order.len()).rev() {
            s ^= s << 13; // xorshift64
            s ^= s >> 7;
            s ^= s << 17;
            order.swap(i, (s % (i as u64 + 1)) as usize);
        }
    }
    let scan_seconds = t_scan.elapsed().as_secs_f64();

    // With more than 1 thread tantivy hands each doc to whichever worker is free, so neighbours in the file
    // end up in different segments. "ordered" uses 1 thread to keep a trace's spans next to each other.
    let threads = if variant == "ordered" { 1 } else { std::thread::available_parallelism()?.get().min(MAX_THREADS) };
    let t0 = Instant::now();
    let index = Index::create_in_dir(dir, sc.clone())?; // default IndexSettings: LZ4 doc store, 16 KB blocks
    let mut w: IndexWriter = index.writer_with_num_threads(threads, WRITER_HEAP)?; // default LogMergePolicy
    let (mut spans, mut commits, mut uncommitted) = (0u64, 0u64, 0u64);
    let mut add = |line: &str| -> tantivy::Result<()> {
        let s: Span = serde_json::from_str(line).expect("bad span line");
        let mut d = TantivyDocument::default();
        d.add_text(trace_id, s.trace_id);
        d.add_text(span_id, s.span_id);
        d.add_text(user_id, s.user_id);
        d.add_text(span_type, s.span_type);
        d.add_text(name, s.name);
        for (fld, v) in [(model, s.model), (error, s.error), (parent, s.parent_span_id)] {
            if let Some(v) = v {
                d.add_text(fld, v); // null = field absent
            }
        }
        d.add_i64(started, s.started_at);
        d.add_i64(ended, s.ended_at);
        d.add_u64(in_tok, s.input_tokens);
        d.add_u64(out_tok, s.output_tokens);
        d.add_text(input, s.input);
        d.add_text(output, s.output);
        w.add_document(d)?;
        spans += 1;
        uncommitted += line.len() as u64;
        if uncommitted >= COMMIT_EVERY_BYTES {
            w.commit()?;
            (commits, uncommitted) = (commits + 1, 0);
        }
        Ok(())
    };
    if variant == "shuffled" {
        let file = File::open(&path)?;
        let mut buf = Vec::new();
        for &(off, len) in &order {
            buf.resize(len as usize, 0);
            file.read_exact_at(&mut buf, off)?;
            add(std::str::from_utf8(&buf).unwrap())?;
        }
    } else {
        let mut r = BufReader::with_capacity(8 << 20, File::open(&path)?);
        let mut line = String::new();
        while r.read_line(&mut line)? > 0 {
            add(&line)?;
            line.clear();
        }
    }
    drop(add);
    w.commit()?;
    commits += 1;
    w.wait_merging_threads()?; // the merges the default policy started are part of the ingest time
    if variant == "merged1" {
        // second writer, after the policy merges are done, so the forced merge cannot race with them
        let mut w: IndexWriter = index.writer_with_num_threads(1, 50 << 20)?;
        w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        let ids = index.searchable_segment_ids()?;
        if ids.len() > 1 {
            w.merge(&ids).wait()?;
        }
        w.wait_merging_threads()?;
    }
    let secs = t0.elapsed().as_secs_f64();

    let stats = json!({
        "ingest_seconds": secs, "ingest_spans_per_sec": spans as f64 / secs, "spans": spans,
        "disk_bytes": dir_bytes(dir), "raw_bytes": raw_bytes, "segments": index.searchable_segment_metas()?.len(),
        "threads": threads, "writer_heap_bytes": WRITER_HEAP, "commits": commits, "shuffle_offset_scan_seconds": scan_seconds,
    });
    println!("ingest {stats}");
    fs::write(dir.with_extension("ingest.json"), stats.to_string())?;
    Ok(())
}

// ---- query side ----

/// Collects the distinct values of a raw string fast field over all matching docs (used for Q7's "join").
struct DistinctStr(&'static str);
struct DistinctStrSeg(StrColumn, Vec<u64>);
impl Collector for DistinctStr {
    type Fruit = HashSet<String>;
    type Child = DistinctStrSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<DistinctStrSeg> {
        Ok(DistinctStrSeg(seg.fast_fields().str(self.0)?.expect("fast str column"), Vec::new()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<String>>) -> tantivy::Result<HashSet<String>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}
impl SegmentCollector for DistinctStrSeg {
    type Fruit = Vec<String>;
    fn collect(&mut self, doc: DocId, _: Score) {
        self.1.extend(self.0.ords().first(doc));
    }
    fn harvest(mut self) -> Vec<String> {
        // term ordinals are per segment, so they must become strings before segments can be combined
        self.1.sort_unstable();
        self.1.dedup();
        let mut out = Vec::with_capacity(self.1.len());
        let all = self.0.dictionary().sorted_ords_to_term_cb(&self.1, |b| out.push(String::from_utf8(b.to_vec()).unwrap()));
        assert!(all.unwrap(), "term ordinal not in dictionary");
        out
    }
}

fn term(f: Field, v: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(Term::from_field_text(f, v), IndexRecordOption::Basic))
}
fn all(qs: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    Box::new(BooleanQuery::intersection(qs))
}

/// Top 50 by startedAt desc, ties by `id_field` asc. Ids come from the fast field, not the doc store.
fn newest50(s: &Searcher, q: &dyn Query, id_field: &str) -> Vec<String> {
    let c = TopDocs::with_limit(50).order_by((
        (SortByStaticFastValue::<i64>::for_field("startedAt"), Order::Desc),
        (SortByString::for_field(id_field), Order::Asc),
    ));
    s.search(q, &c).unwrap().into_iter().map(|((_, id), _)| id.unwrap()).collect()
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}
fn median(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// 8 timed runs, each with a fresh Searcher. Every run's result is checked (outside the timer).
fn bench<T>(reader: &IndexReader, run: impl Fn(&Searcher) -> T, check: impl Fn(&T) -> Result<String, String>) -> Value {
    let (mut times, mut note, mut ok) = (Vec::new(), String::new(), true);
    for _ in 0..RUNS {
        let t = Instant::now();
        let s = reader.searcher();
        let r = run(&s);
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
    if got == want {
        Ok(note)
    } else {
        Err(format!("MISMATCH got {got:?} want {want:?}"))
    }
}
fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn query(data: &Path, dir: &Path, variant: &str, profile: &str, out: &Path) -> tantivy::Result<()> {
    let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json"))?).unwrap();
    let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json"))?).unwrap();
    let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
    let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
    let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    let q5_user = truth["params"]["Q5_USER"].as_str().unwrap();
    let q7_model = truth["params"]["Q7_MODEL"].as_str().unwrap();

    let t_open = Instant::now();
    let index = Index::open_in_dir(dir)?;
    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let open_ms = ms(t_open);
    let sc = index.schema();
    let f = |n: &str| sc.get_field(n).unwrap();
    let (input, output, trace_id, span_type, user_id, model, started) =
        (f("input"), f("output"), f("traceId"), f("spanType"), f("userId"), f("model"), f("startedAt"));

    // "contains word W" = W in input OR in output. Needles are single lowercase words, as the default tokenizer emits.
    let word = |w: &str| -> Box<dyn Query> { Box::new(BooleanQuery::union(vec![term(input, w), term(output, w)])) };
    let since = || -> Box<dyn Query> {
        Box::new(RangeQuery::new(Bound::Included(Term::from_field_i64(started, agg_from)), Bound::Unbounded))
    };
    let mut q = serde_json::Map::new();

    q.insert(
        "Q1".into(),
        bench(&reader, |s| s.search(&*word(&rare), &Count).unwrap() as u64, |n| {
            eq(n, &truth["q1_rare_spans"].as_u64().unwrap(), format!("count={n}"))
        }),
    );

    q.insert(
        "Q2".into(),
        bench(&reader, |s| newest50(s, &*word(&common), "spanId"), |ids| {
            eq(ids, &strs(&truth["q2_newest50"]), "top-50 collector, sort key (startedAt desc, spanId asc) from fast fields".into())
        }),
    );

    q.insert(
        "Q3".into(),
        bench(
            &reader,
            |s| {
                let ph = |fld| -> Box<dyn Query> {
                    Box::new(PhraseQuery::new(phrase.split(' ').map(|w| Term::from_field_text(fld, w)).collect()))
                };
                s.search(&BooleanQuery::union(vec![ph(input), ph(output)]), &Count).unwrap() as u64
            },
            |n| eq(n, &truth["q3_phrase_spans"].as_u64().unwrap(), format!("count={n}; PhraseQuery slop 0 on input OR output")),
        ),
    );

    // Q4: term query on traceId, then every stored doc is decoded and input+output are copied to owned Strings.
    let fetch = |s: &Searcher, tid: &str| -> (usize, usize) {
        let mut addrs: Vec<_> = s.search(&*term(trace_id, tid), &DocSetCollector).unwrap().into_iter().collect();
        addrs.sort();
        if std::env::var("Q4_DEBUG").is_ok() {
            eprintln!("Q4 doc addresses {tid}: {:?}", addrs.iter().map(|a| (a.segment_ord, a.doc_id)).collect::<Vec<_>>());
        }
        let mut bytes = 0;
        for a in &addrs {
            let d: TantivyDocument = s.doc(*a).unwrap();
            let i: String = d.get_first(input).unwrap().as_str().unwrap().to_owned();
            let o: String = d.get_first(output).unwrap().as_str().unwrap().to_owned();
            bytes += std::hint::black_box(&i).len() + std::hint::black_box(&o).len();
        }
        (addrs.len(), bytes)
    };
    let q4_traces = truth["q4_traces"].as_array().unwrap();
    // one run = fetch every q4 trace once; returns (median ms per trace, first trace ms, max ms, total bytes, error)
    let q4_run = |r: &IndexReader| {
        let (mut t, mut total, mut err) = (Vec::new(), 0, None);
        for tr in q4_traces {
            let t0 = Instant::now();
            let s = r.searcher();
            let (n, b) = fetch(&s, tr["traceId"].as_str().unwrap());
            t.push(ms(t0));
            total += b;
            if n as u64 != tr["spans"].as_u64().unwrap() {
                err = Some(format!("MISMATCH trace {} got {n} spans want {}", tr["traceId"], tr["spans"]));
            }
        }
        (median(&t), t[0], t.iter().cloned().fold(0.0, f64::max), total, err)
    };
    let runs: Vec<_> = (0..RUNS).map(|_| q4_run(&reader)).collect();
    // same again with a doc store cache of 1 block per segment: spans that share a block still decompress it once,
    // but nothing is left over from earlier runs. This is what a fetch of a trace not seen before costs.
    let nocache: IndexReader =
        index.reader_builder().reload_policy(ReloadPolicy::Manual).doc_store_cache_num_blocks(1).try_into()?;
    let nc: Vec<f64> = (0..RUNS).map(|_| q4_run(&nocache).0).collect();
    let err = runs.iter().find_map(|r| r.4.clone());
    q.insert(
        "Q4".into(),
        json!({
            "ok": err.is_none(), "cold_ms": runs[0].0, "warm_ms": runs[1..].iter().map(|r| r.0).collect::<Vec<_>>(),
            "note": err.unwrap_or(format!(
                "each value = median ms per trace over {} traces; input+output bytes read over all traces = {}; run 1: first trace {:.3} ms, slowest trace {:.3} ms; warm runs hit tantivy's doc store block cache (default 100 blocks per segment); with that cache set to 1 block per segment: median per trace {:.3} ms (median of runs 2-8)",
                q4_traces.len(), runs[0].3, runs[0].1, runs[0].2, median(&nc[1..]))),
        }),
    );

    q.insert(
        "Q5".into(),
        bench(&reader, |s| newest50(s, &*all(vec![term(user_id, q5_user), term(span_type, "agent_run")]), "traceId"), |ids| {
            eq(ids, &strs(&truth["q5_newest50"]), "root spans only; traceId from fast field".into())
        }),
    );

    let want6: BTreeMap<String, u64> =
        truth["q6_tokens_by_model"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap())).collect();
    q.insert(
        "Q6".into(),
        bench(
            &reader,
            |s| {
                let agg: Aggregations = serde_json::from_value(json!({ "m": {
                    "terms": { "field": "model" },
                    "aggs": { "i": { "sum": { "field": "inputTokens" } }, "o": { "sum": { "field": "outputTokens" } } } } }))
                .unwrap();
                let c = AggregationCollector::from_aggs(agg, AggContextParams::new(Default::default(), index.tokenizers().clone()));
                let res = s.search(&*all(vec![term(span_type, "model_generation"), since()]), &c).unwrap();
                let v = serde_json::to_value(res).unwrap();
                v["m"]["buckets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| {
                        let sum = b["i"]["value"].as_f64().unwrap() + b["o"]["value"].as_f64().unwrap();
                        (b["key"].as_str().unwrap().to_string(), sum as u64)
                    })
                    .collect::<BTreeMap<String, u64>>()
            },
            |got| eq(got, &want6, "aggregation API: terms(model) + 2 sum sub-aggs on fast fields (f64 sums)".into()),
        ),
    );

    // Q7: no join in tantivy. Two filtered scans collect distinct traceIds, intersect in the client, then
    // one more query gets the newest 50 root spans of the matching traces.
    q.insert(
        "Q7".into(),
        bench(
            &reader,
            |s| {
                let side_a = all(vec![term(span_type, "tool_call"), Box::new(ExistsQuery::new("error".into(), false))]);
                let side_b = all(vec![term(span_type, "model_generation"), term(model, q7_model)]);
                let a = s.search(&*side_a, &DistinctStr("traceId")).unwrap();
                let b = s.search(&*side_b, &DistinctStr("traceId")).unwrap();
                let both: Vec<Term> = a.intersection(&b).map(|t| Term::from_field_text(trace_id, t)).collect();
                let n = both.len() as u64;
                let roots = all(vec![term(span_type, "agent_run"), Box::new(TermSetQuery::new(both))]);
                (n, newest50(s, &*roots, "traceId"))
            },
            |got| {
                eq(
                    got,
                    &(truth["q7_traces"].as_u64().unwrap(), strs(&truth["q7_newest50"])),
                    format!("count={}; 3 searches: 2 distinct-traceId scans (custom collector on fast field) + client intersect + TermSetQuery on roots", got.0),
                )
            },
        ),
    );

    q.insert(
        "Q8".into(),
        bench(&reader, |s| s.search(&*all(vec![word(&common), term(span_type, "tool_call"), since()]), &Count).unwrap() as u64, |n| {
            eq(n, &truth["q8_spans"].as_u64().unwrap(), format!("count={n}"))
        }),
    );

    let result = json!({
        "engine": "tantivy", "variant": variant, "profile": profile, "version": tantivy::version_string(),
        "settings": format!(
            "embedded Rust library, cargo --release (default profile). Ingest: {} indexing threads (JSON parse on 1 thread), writer heap {} bytes total, {} commits (one per 64 MiB of raw input + a final one), default LogMergePolicy, wait_merging_threads inside the timer{}. Doc store: LZ4, 16 KB blocks (tantivy default); all 14 span fields stored. input/output: default tokenizer with positions. Queries: 1 IndexReader (ReloadPolicy::Manual, doc store cache 100 blocks = default), fresh Searcher per run, single-threaded search (default executor), mmap directory. cold_ms = first run in a new process, OS file cache not cleared. Index open (not in any query time): {:.2} ms.",
            ing["threads"], ing["writer_heap_bytes"], ing["commits"],
            match variant {
                "merged1" => "; then force-merged to 1 segment inside the timer",
                "shuffled" => "; spans ingested in seeded random order (offset table scan not timed)",
                "ordered" => "; 1 indexing thread so stored doc order = file order (spans of a trace adjacent)",
                _ => "; no force merge",
            },
            open_ms),
        "ingest_seconds": ing["ingest_seconds"], "ingest_spans_per_sec": ing["ingest_spans_per_sec"],
        "disk_bytes": ing["disk_bytes"], "raw_bytes": ing["raw_bytes"], "segments": ing["segments"],
        "spans": ing["spans"], "open_ms": open_ms, "queries": q,
    });
    fs::write(out, serde_json::to_string_pretty(&result).unwrap())?;
    for (k, v) in result["queries"].as_object().unwrap() {
        let warm: Vec<f64> = v["warm_ms"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        println!("{k} ok={} cold={:.3} warm_med={:.3} {}", v["ok"], v["cold_ms"].as_f64().unwrap(), median(&warm), v["note"]);
    }
    assert_eq!(reader.searcher().num_docs(), truth["spans"].as_u64().unwrap(), "span count in index != truth");
    Ok(())
}

fn main() -> tantivy::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("ingest") => ingest(Path::new(&a[2]), Path::new(&a[3]), &a[4]),
        Some("query") => query(Path::new(&a[2]), Path::new(&a[3]), &a[4], &a[5], Path::new(&a[6])),
        _ => panic!("usage: ingest <data> <index> <variant> | query <data> <index> <variant> <profile> <out.json>"),
    }
}
