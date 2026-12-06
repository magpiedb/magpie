// Tantivy (as a Rust library) harness for bench/SPEC.md.
//   tantivy-bench ingest <data_dir> <index_dir> <variant>
//   tantivy-bench query  <data_dir> <index_dir> <variant> <profile> <result.json>
// variants: default | shuffled (random ingest order) | merged1 (force-merge to 1 segment)
//           | ordered (1 indexing thread, so doc order = file order)
//           | fair-lz4 | fair-zstd: the documented best settings for these queries (ANU-70), see `Fair` below
// RESULTS=<absolute dir> (run.sh): where the result file goes; the binary takes the full path.
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::ops::Bound;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;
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
    Field, IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions, Value as _, FAST,
    INDEXED, STORED, TEXT,
};
use tantivy::index::SegmentComponent;
use tantivy::store::{Compressor, ZstdCompressor};
use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer};
use tantivy::{
    DocId, Index, IndexReader, IndexSettings, IndexWriter, Order, ReloadPolicy, Score, Searcher, SegmentOrdinal,
    SegmentReader, TantivyDocument, Term,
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

// ---- the fair variants (ANU-70) ----
// Tantivy 0.27.0 has knobs but names no best values. What the fair variants set, each from the pinned source:
// - input/output: positions kept (IndexRecordOption::WithFreqsAndPositions, needed by PhraseQuery for Q3), field norms
//   OFF: they only feed BM25 scores, and no query here scores (Count, DocSetCollector, TopDocs ordered by fast fields,
//   aggregations, a custom collector with requires_scoring = false). Same for the field norms of startedAt.
//   https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/schema/text_options.rs (set_fieldnorms)
// - tokenizer "spans", named explicitly: SimpleTokenizer (runs of char::is_alphanumeric) + RemoveLongFilter::limit(256)
//   + LowerCaser. The default analyzer ("default") is the same with RemoveLongFilter::limit(40): it drops every word of
//   40 bytes or more, so a long id or hash in a prompt cannot be found. 256 = the word rule of Magpie
//   (crates/core/src/tokenizer.rs MAX_WORD_BYTES: words up to 255 bytes kept), so both index the same long words.
//   No stemmer, no stop words, in both. https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/tokenizer/tokenizer_manager.rs
// - doc store: IndexSettings.docstore_compression / docstore_blocksize
//   (https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/index/index_meta.rs; zstd needs the cargo feature
//   `zstd-compression`, Cargo.toml; it does not change the default, which stays LZ4: src/store/compressors.rs).
//   fair-lz4:  LZ4, 16,384-byte blocks (tantivy's defaults, written out): less to decompress per span read (Q4).
//   fair-zstd: zstd level 8, 1,000,000-byte blocks: the defaults of Quickwit, the search engine built on tantivy by its
//              maintainers (https://github.com/quickwit-oss/quickwit/blob/v0.9.0/docs/configuration/index-config.md,
//              docstore_compression_level / docstore_blocksize): smaller store, more to decompress per span read.
struct Fair {
    compressor: Compressor,
    blocksize: usize,
    label: &'static str,
}
fn fair(variant: &str) -> Option<Fair> {
    match variant {
        "fair-lz4" => Some(Fair { compressor: Compressor::Lz4, blocksize: 16_384, label: "LZ4, 16,384-byte blocks" }),
        "fair-zstd" => Some(Fair {
            compressor: Compressor::Zstd(ZstdCompressor { compression_level: Some(8) }),
            blocksize: 1_000_000,
            label: "zstd level 8, 1,000,000-byte blocks (Quickwit's defaults)",
        }),
        "default" | "shuffled" | "merged1" | "ordered" => None,
        v => panic!("unknown variant {v}"),
    }
}
const SPANS_TOKENIZER: &str = "spans";
fn register_tokenizer(index: &Index) {
    index.tokenizers().register(
        SPANS_TOKENIZER,
        TextAnalyzer::builder(SimpleTokenizer::default()).filter(RemoveLongFilter::limit(256)).filter(LowerCaser).build(),
    );
}

fn schema(fair: bool) -> Schema {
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
    if fair {
        // fieldnorms off: the default of NumericOptions (INDEXED turns them on)
        b.add_i64_field("startedAt", NumericOptions::default().set_indexed().set_fast().set_stored());
    } else {
        b.add_i64_field("startedAt", INDEXED | FAST | STORED);
    }
    b.add_i64_field("endedAt", STORED);
    b.add_u64_field("inputTokens", FAST | STORED);
    b.add_u64_field("outputTokens", FAST | STORED);
    if fair {
        let text = TextOptions::default()
            .set_indexing_options(
                TextFieldIndexing::default()
                    .set_tokenizer(SPANS_TOKENIZER)
                    .set_fieldnorms(false)
                    .set_index_option(IndexRecordOption::WithFreqsAndPositions),
            )
            .set_stored();
        b.add_text_field("input", text.clone());
        b.add_text_field("output", text);
    } else {
        b.add_text_field("input", TEXT | STORED); // default tokenizer, freqs + positions
        b.add_text_field("output", TEXT | STORED);
    }
    b.build()
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum()
}

/// The peak resident set of this process (getrusage ru_maxrss, bytes on macOS): the engine runs in it. It counts mapped
/// file pages too (the index is mmap'ed), so it is not the engine's own heap (docs/agents/lessons.md).
fn peak_rss_bytes() -> u64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let m = ru.ru_maxrss as u64;
    if cfg!(target_os = "macos") { m } else { m * 1024 }
}

/// L of the disk contract: the files that meta.json names for its segments (IndexMeta::list_segment_files, tantivy
/// 0.27.0 src/index/index_meta.rs), less the delete file of a segment with no deletes (it is listed but never written),
/// as absolute paths. bench/fair-disk.mjs measures them at rest, each inode once; a missing one gives null. Not by the
/// prefix of a file name: a file of a merged-away segment has a segment id too.
fn named_files(index: &Index, dir: &Path) -> tantivy::Result<Vec<PathBuf>> {
    let metas = index.load_metas()?;
    let none: HashSet<PathBuf> = metas.segments.iter().filter(|s| !s.has_deletes()).map(|s| s.relative_path(SegmentComponent::Delete)).collect();
    Ok(metas.list_segment_files().into_iter().filter(|f| !none.contains(f)).map(|f| dir.join(f)).collect())
}

/// One implementation of the disk walk for every harness: node bench/fair-disk.mjs (snapshot | fields), JSON out.
fn disk_cli(args: &[&str]) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fair-disk.mjs");
    let out = Command::new("node").arg(&script).args(args).output().expect("node bench/fair-disk.mjs");
    assert!(out.status.success(), "bench/fair-disk.mjs {:?} failed: {}", args.first(), String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn ingest(data: &Path, dir: &Path, variant: &str) -> tantivy::Result<()> {
    // A load makes its folder and never deletes one (review RB1): a folder that exists is refused. bench/tantivy/run.sh
    // gives a path in its own fresh run root.
    if dir.exists() {
        return Err(tantivy::TantivyError::InvalidArgument(format!("{} exists: refused (a load never deletes a folder; run bench/tantivy/run.sh)", dir.display())));
    }
    fs::create_dir_all(dir)?;
    let fv = fair(variant);
    let sc = schema(fv.is_some());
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
    let index = match &fv {
        None => Index::create_in_dir(dir, sc.clone())?, // default IndexSettings: LZ4 doc store, 16 KB blocks
        Some(fv) => {
            let settings = IndexSettings { docstore_compression: fv.compressor, docstore_blocksize: fv.blocksize, ..Default::default() };
            let index = Index::builder().schema(sc.clone()).settings(settings).create_in_dir(dir)?;
            register_tokenizer(&index);
            index
        }
    };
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
    // The disk is measured at rest by `rest` (bench/fair-disk.mjs), once this process has exited (the writer is closed
    // already: wait_merging_threads consumed it). W and A of the whole index folder; L = the segment files meta.json names.
    let rest = json!({ "engine": "tantivy", "roots": [dir], "published": { "named_files": named_files(&index, dir)?,
        "method": "st_size of the segment files meta.json names (IndexMeta::list_segment_files; the delete file only for a segment with deletes), each inode once" } });

    let stats = json!({
        "ingest_seconds": secs, "ingest_spans_per_sec": spans as f64 / secs, "spans": spans,
        "disk_bytes": dir_bytes(dir), "raw_bytes": raw_bytes, "segments": index.searchable_segment_metas()?.len(),
        "threads": threads, "writer_heap_bytes": WRITER_HEAP, "commits": commits, "shuffle_offset_scan_seconds": scan_seconds,
        "ingest_peak_rss_bytes": peak_rss_bytes(), "rest": rest, "load_pid": std::process::id(),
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

// Q4, strong check, value by value (the same rule as checkQ4Trace in bench/fair.mjs and Q4Ref in bench/magpie; keep
// them the same). bench/q4-ref.mjs writes <data>/q4-ref.ndjson: the data lines of the traces in truth.q4_traces,
// checked against the truth's counts and bytes (run.sh makes it). Each stored doc read back becomes a serde_json Value
// object of the 14 fields (an absent field is null); Value equality is exact for strings, integers and null, so every
// value is compared, not only a length. Runs OUTSIDE the timed part.
struct SpanFields([(&'static str, Field); 14], BTreeMap<String, (u64, BTreeMap<String, Value>)>);
impl SpanFields {
    fn new(sc: &Schema, data: &Path) -> Self {
        let n = [
            "traceId", "userId", "spanId", "parentSpanId", "name", "spanType", "model", "startedAt", "endedAt",
            "inputTokens", "outputTokens", "error", "input", "output",
        ];
        // An empty sample would let Q4 pass with nothing checked (a loop over no traces): refuse it (bench/fair.mjs useQ4Ref).
        let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json")).unwrap()).unwrap();
        assert!(truth["q4_traces"].as_array().is_some_and(|a| !a.is_empty()), "{}: truth.q4_traces is empty, Q4 cannot be checked", data.display());
        let f = data.join("q4-ref.ndjson");
        let text = fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e} (run.sh makes it: node bench/q4-ref.mjs <profile>)", f.display()));
        let mut m: BTreeMap<String, (u64, BTreeMap<String, Value>)> = BTreeMap::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            let e = m.entry(v["traceId"].as_str().unwrap().to_string()).or_default();
            e.0 += line.len() as u64 + 1;
            e.1.insert(v["spanId"].as_str().unwrap().to_string(), v);
        }
        SpanFields(n.map(|k| (k, sc.get_field(k).unwrap())), m)
    }
    fn value(&self, d: &TantivyDocument) -> Value {
        let obj: serde_json::Map<String, Value> = self
            .0
            .iter()
            .map(|&(k, f)| {
                let v = match d.get_first(f) {
                    None => Value::Null, // an absent field is a null of the span
                    Some(v) => match (v.as_str(), v.as_i64(), v.as_u64()) {
                        (Some(s), _, _) => json!(s),
                        (_, Some(i), _) => json!(i),
                        (_, _, Some(u)) => json!(u),
                        _ => panic!("field {k}: unexpected stored value {v:?}"),
                    },
                };
                (k.to_string(), v)
            })
            .collect();
        Value::Object(obj)
    }
    fn check_trace(&self, docs: &[TantivyDocument], tr: &Value) -> Result<(), String> {
        let tid = tr["traceId"].as_str().unwrap();
        let (want_n, want_bytes) = (tr["spans"].as_u64().unwrap(), tr["bytes"].as_u64().unwrap());
        let Some((_, refs)) = self.1.get(tid).filter(|(b, r)| r.len() as u64 == want_n && *b == want_bytes) else {
            return Err(format!("q4-ref.ndjson does not fit the truth for trace {tid}: delete it and run again"));
        };
        if docs.len() as u64 != want_n {
            return Err(format!("MISMATCH trace {tid}: {} spans, truth {want_n}", docs.len()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for d in docs {
            let got = self.value(d);
            let sid = got["spanId"].as_str().unwrap_or_default().to_string();
            let (Some(want), true) = (refs.get(&sid), seen.insert(sid.clone())) else {
                return Err(format!("MISMATCH trace {tid}: span {sid} is not in the trace or comes twice"));
            };
            for (k, w) in want.as_object().unwrap() {
                if &got[k] != w {
                    return Err(format!("MISMATCH trace {tid} span {sid}: {k} differs from the data"));
                }
            }
        }
        Ok(())
    }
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

/// Every record says its status, as bench/fair.mjs: "ok" or "fail" (bench/report.mjs reads it, never the text of a
/// note; a record of a new result file without a status shows FAIL). No query of this harness is declared unsupported.
fn set_status(q: &mut serde_json::Map<String, Value>) {
    for v in q.values_mut() {
        v["status"] = json!(if v["ok"] == true { "ok" } else { "fail" });
    }
}

fn query(data: &Path, dir: &Path, variant: &str, profile: &str, out: &Path) -> tantivy::Result<()> {
    let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json"))?).unwrap();
    let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json"))?).unwrap();
    let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
    let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
    let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    let q5_user = truth["params"]["Q5_USER"].as_str().unwrap();
    let q7_model = truth["params"]["Q7_MODEL"].as_str().unwrap();

    let fv = fair(variant);
    let t_open = Instant::now();
    let index = Index::open_in_dir(dir)?;
    if fv.is_some() {
        register_tokenizer(&index); // tokenizers are not saved in the index; no query below tokenizes, but keep it whole
    }
    let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
    let open_ms = ms(t_open);
    let sc = index.schema();
    let span_fields = SpanFields::new(&sc, data);
    let dir_s = dir.to_str().unwrap();
    let snap_load = ing["snap"].clone(); // the at-rest snapshot of `rest`, run by run.sh between the load and this process
    assert!(snap_load.is_object(), "no at-rest snapshot: run through bench/tantivy/run.sh");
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
    // The decoded docs are returned and dropped after the timer stops, as bench/magpie drops the spans of get_trace.
    let fetch = |s: &Searcher, tid: &str| -> (Vec<TantivyDocument>, usize) {
        let mut addrs: Vec<_> = s.search(&*term(trace_id, tid), &DocSetCollector).unwrap().into_iter().collect();
        addrs.sort();
        if std::env::var("Q4_DEBUG").is_ok() {
            eprintln!("Q4 doc addresses {tid}: {:?}", addrs.iter().map(|a| (a.segment_ord, a.doc_id)).collect::<Vec<_>>());
        }
        let (mut bytes, mut docs) = (0, Vec::with_capacity(addrs.len()));
        for a in &addrs {
            let d: TantivyDocument = s.doc(*a).unwrap();
            let i: String = d.get_first(input).unwrap().as_str().unwrap().to_owned();
            let o: String = d.get_first(output).unwrap().as_str().unwrap().to_owned();
            bytes += std::hint::black_box(&i).len() + std::hint::black_box(&o).len();
            docs.push(d);
        }
        (docs, bytes)
    };
    let q4_traces = truth["q4_traces"].as_array().unwrap();
    // one run = fetch every q4 trace once; returns (median ms per trace, first trace ms, max ms, total bytes, error)
    let q4_run = |r: &IndexReader| {
        let (mut t, mut total, mut err) = (Vec::new(), 0, None);
        for tr in q4_traces {
            let t0 = Instant::now();
            let s = r.searcher();
            let (docs, b) = fetch(&s, tr["traceId"].as_str().unwrap());
            t.push(ms(t0));
            total += b;
            if let Err(e) = span_fields.check_trace(&docs, tr) {
                err = Some(e);
            }
        }
        (median(&t), t[0], t.iter().cloned().fold(0.0, f64::max), total, err)
    };
    let runs: Vec<_> = (0..RUNS).map(|_| q4_run(&reader)).collect();
    let err = runs.iter().find_map(|r| r.4.clone());
    q.insert(
        "Q4".into(),
        json!({
            "ok": err.is_none(), "cold_ms": runs[0].0, "warm_ms": runs[1..].iter().map(|r| r.0).collect::<Vec<_>>(),
            "note": err.unwrap_or(format!(
                "each value = median ms per trace over {} traces; every trace checked outside the timer: span count, traceId of each span, all 14 fields as JSON = truth bytes; input+output bytes read over all traces = {}; run 1: first trace {:.3} ms, slowest trace {:.3} ms; warm runs hit tantivy's doc store block cache (default 100 blocks per segment); the time with that cache at 1 block is in q4_doc_cache_1_block (measured after Q8, outside the query sequence)",
                q4_traces.len(), runs[0].3, runs[0].1, runs[0].2)),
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

    // A diagnostic, AFTER every query so it cannot change the warmth of a later one: Q4 again with a doc store cache of
    // 1 block per segment (spans that share a block still decompress it once, nothing is left from earlier runs). This
    // is what a fetch of a trace not seen before costs. Not a cache-off run of the table.
    let nocache: IndexReader =
        index.reader_builder().reload_policy(ReloadPolicy::Manual).doc_store_cache_num_blocks(1).try_into()?;
    let nc: Vec<f64> = (0..RUNS).map(|_| q4_run(&nocache).0).collect();
    let snap_queries = disk_cli(&["snapshot", "tantivy", "after-queries", r#"{"bytes":null,"reason":"not measured after the queries"}"#, dir_s]);
    let disk = disk_cli(&["fields", &json!({
        "snapshots": [snap_load, snap_queries],
        "legacy": { "bytes": ing["disk_bytes"], "note": "lengths of every file of the index folder at the end of the ingest process" },
    }).to_string()]);

    let doc_store = match &fv {
        None => "Doc store: LZ4, 16 KB blocks (tantivy default); all 14 span fields stored. input/output: default tokenizer (SimpleTokenizer + RemoveLongFilter 40 bytes + LowerCaser) with freqs, positions and field norms; startedAt indexed with field norms (INDEXED).".to_string(),
        Some(fv) => format!("Fair settings (ANU-70, sources in bench/tantivy/src/main.rs): doc store {} via IndexSettings (https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/index/index_meta.rs); all 14 span fields stored. input/output: explicit tokenizer SimpleTokenizer + RemoveLongFilter 256 bytes (the word length rule of Magpie; tantivy's default drops words of 40+ bytes) + LowerCaser, no stemmer or stop words; WithFreqsAndPositions; field norms off on input, output and startedAt (no query scores; https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/schema/text_options.rs).", fv.label),
    };
    // Every Q1..Q8 has a record; a missing one is a FAIL (bench/fair.mjs finishQueries).
    for id in ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8"] {
        if !q.contains_key(id) {
            q.insert(id.into(), json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": "missing: the harness has no such query" }));
        }
    }
    set_status(&mut q);
    let result = json!({
        "engine": "tantivy", "variant": variant, "profile": profile, "version": tantivy::version_string(),
        "settings": format!(
            "embedded Rust library, cargo --release (default profile). Ingest: {} indexing threads (JSON parse on 1 thread), writer heap {} bytes total (split over the threads), {} commits (one per 64 MiB of raw input + a final one), default LogMergePolicy, wait_merging_threads inside the timer{}. {doc_store} Queries: 1 IndexReader (ReloadPolicy::Manual, doc store cache 100 blocks = default), fresh Searcher per run, single-threaded search (default executor), mmap directory. cold_ms = first run in a new process, OS file cache not cleared. Index open (not in any query time): {:.2} ms.",
            ing["threads"], ing["writer_heap_bytes"], ing["commits"],
            match variant {
                "merged1" => "; then force-merged to 1 segment inside the timer",
                "shuffled" => "; spans ingested in seeded random order (offset table scan not timed)",
                "ordered" => "; 1 indexing thread so stored doc order = file order (spans of a trace adjacent)",
                _ => "; no force merge",
            },
            open_ms),
        "ingest_seconds": ing["ingest_seconds"], "ingest_spans_per_sec": ing["ingest_spans_per_sec"],
        "raw_bytes": ing["raw_bytes"], "segments": ing["segments"],
        "spans": ing["spans"], "open_ms": open_ms,
        "q4_doc_cache_1_block": { "median_ms_per_trace_runs_2_8": median(&nc[1..]), "note": "diagnostic after Q8: Q4 with a doc store cache of 1 block per segment; not in any query time" },
        // bench/fair.mjs fairFields: same keys and meanings
        "durability": "disk-synced",
        "durability_note": format!("Load acknowledged by IndexWriter::commit (one per 64 MiB of input + a final one). tantivy 0.27.0 MmapDirectory: every segment file is closed with File::sync_data (SafeFileWriter::terminate_ref), save_metas syncs the directory, then meta.json is written by atomic_write: temp file + sync_data + rename (https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/directory/mmap_directory/mod.rs, src/indexer/segment_updater.rs save_metas). {} Limit: the directory is not synced again after the rename of meta.json, so a machine crash right after the ack can come back at the commit before (no torn index; the files of the last commit are synced)", if cfg!(target_os = "macos") { "On macOS Rust's sync_data is fcntl(F_FULLFSYNC) (https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/fs/unix.rs os_datasync; rustc 1.99.1 built this)." } else { "On Linux Rust's sync_data is fdatasync(2) (https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/fs/unix.rs os_datasync; F_FULLFSYNC exists only on macOS)." }),

        "caches_off": "nothing to turn off: tantivy 0.27.0 has no answer cache or query result cache (searcher and collectors compute each search; https://github.com/quickwit-oss/tantivy/blob/0.27.0/src/collector/mod.rs). Data caches stay on: the doc store block cache (100 blocks per segment, default; q4_doc_cache_1_block gives the time with 1 block) and the OS page cache of the mmap files.",
        "caches_checked": "nothing to read back: no answer cache exists in tantivy 0.27.0 (the harness builds every search itself)",
        "runtime": { "host": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            "memory": { "ingest_peak_rss_bytes": ing["ingest_peak_rss_bytes"], "query_peak_rss_bytes": peak_rss_bytes(),
                "method": "getrusage ru_maxrss of the harness process, the engine runs in it; counts mapped file pages, not the engine heap; no memory cap is set (macOS has none per process)" } },
        "queries": q,
        // the run this result belongs to (bench/fair-manifest.mjs checks it: review B4)
        "fair_run": { "run_id": std::env::var("FAIR_RUN_ID").ok(), "config_sha256": std::env::var("FAIR_CONFIG_SHA256").ok() },
    });
    let mut result = result;
    for (k, v) in disk.as_object().unwrap() {
        result[k] = v.clone();
    }
    fs::write(out, serde_json::to_string_pretty(&result).unwrap())?;
    for (k, v) in result["queries"].as_object().unwrap() {
        let warm: Vec<f64> = v["warm_ms"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let shown = if warm.is_empty() { "-".to_string() } else { format!("{:.3}", median(&warm)) };
        println!("{k} ok={} cold={} warm_med={shown} {}", v["ok"], v["cold_ms"], v["note"]);
    }
    assert_eq!(reader.searcher().num_docs(), truth["spans"].as_u64().unwrap(), "span count in index != truth");
    if result["queries"].as_object().unwrap().values().any(|v| v["ok"] != true) {
        eprintln!("FAIL: a query answer is not correct (result file written: {})", out.display());
        std::process::exit(1);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The test's own folder (review FB1): made at once with a random name (tempfile: mkdir that fails when the name
    /// exists), and only that folder is removed, when it drops, also after a panic. A folder that exists is never
    /// reused or deleted.
    fn own_dir(case: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("tantivy-bench-{case}-")).tempdir().unwrap()
    }

    /// Review RB5: the load measures nothing itself: it leaves a rest plan (the named files, its pid), and
    /// bench/fair-disk.mjs `rest` measures the index only after this process has exited.
    #[test]
    fn the_load_leaves_a_rest_plan_and_measures_nothing_itself() {
        let own = own_dir("rest");
        let base = own.path();
        let data = base.join("data");
        fs::create_dir_all(&data).unwrap();
        let lines: Vec<String> = (0..3).map(|i| json!({
            "traceId": "t1", "userId": "u1", "spanId": format!("s{i}"), "parentSpanId": if i == 0 { Value::Null } else { json!("s0") },
            "name": "n", "spanType": if i == 0 { "agent_run" } else { "tool_call" }, "model": Value::Null,
            "startedAt": 1_700_000_000_000i64 + i, "endedAt": 1_700_000_000_100i64 + i, "inputTokens": 1, "outputTokens": 1,
            "error": Value::Null, "input": "hello world", "output": "bye" }).to_string()).collect();
        fs::write(data.join("spans.ndjson"), lines.join("\n") + "\n").unwrap();
        let dir = base.join("store");
        ingest(&data, &dir, "fair-lz4").unwrap();
        let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json")).unwrap()).unwrap();
        assert!(ing.get("disk_snapshot").is_none() && ing.get("snap").is_none(), "the load measured its own index while it held it");
        assert_eq!(ing["load_pid"], json!(std::process::id()));
        let named = ing["rest"]["published"]["named_files"].as_array().expect("a rest plan with the named files");
        assert!(!named.is_empty() && named.iter().all(|f| Path::new(f.as_str().unwrap()).is_file()));
    }

    /// Review RB1: a load never deletes a folder it did not make: a folder that exists is refused and its files stay.
    #[test]
    fn a_load_never_deletes_a_folder_it_did_not_make() {
        let own = own_dir("fresh");
        let base = own.path();
        let dir = base.join("store");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sentinel"), "not yours").unwrap();
        assert!(ingest(&base.join("no-data"), &dir, "fair-lz4").is_err(), "ingest must refuse a folder that exists");
        assert!(dir.join("sentinel").is_file(), "ingest deleted a folder it did not make");
    }

    /// Review FB1: a test never deletes a folder it did not make. Folders at the names an earlier test run could have
    /// left (the old `tantivy-bench-<case>-<pid>`, here with this process's pid) are made by this control, with a
    /// marker; the two tests run, and every marker is still there after their own cleanup. The control removes only
    /// what it made.
    #[test]
    fn the_tests_never_delete_a_folder_they_did_not_make() {
        struct Planted(Vec<PathBuf>);
        impl Drop for Planted {
            fn drop(&mut self) { for p in &self.0 { let _ = fs::remove_dir_all(p); } }
        }
        let mut planted = Planted(Vec::new());
        for case in ["rest", "fresh"] {
            let p = std::env::temp_dir().join(format!("tantivy-bench-{case}-{}", std::process::id()));
            fs::create_dir(&p).expect("the control makes its own folder; a folder of that name exists already: remove it by hand");
            planted.0.push(p.clone());
            fs::write(p.join("FOREIGN"), "left by an earlier run").unwrap();
        }
        the_load_leaves_a_rest_plan_and_measures_nothing_itself();
        a_load_never_deletes_a_folder_it_did_not_make();
        for p in &planted.0 {
            assert!(p.join("FOREIGN").is_file(), "a test deleted {}, a folder it did not make", p.display());
        }
    }
}
