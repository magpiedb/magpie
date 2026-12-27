//! Where the bytes of a store go, and what other doc store settings would make of them (ANU-69).
//!
//! Ignored tests that measure a store that is already on disk. They print bytes and counts, never times.
//!
//! ```sh
//! DISK_STORE=<store> [DISK_DATA=<spans.ndjson>] [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture
//! DISK_STORE=<store> DISK_TRIES=3:16384,9:262144 [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::recompress -- --ignored --nocapture
//! DISK_STORE=<a COPY of a store> cargo test --release -p magpiedb --lib disk::merge_one -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORK=<new folder> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::reindex -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORK=<new folder> cargo test --release -p magpiedb --lib disk::docs -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORK=<new folder> cargo test --release -p magpiedb --lib disk::keys -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORK=<new folder> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::split -- --ignored --nocapture
//! DISK_STORE=<store> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::idlists -- --ignored --nocapture
//! DISK_STORE=<store> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::shared_w -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORD=<word> [DISK_BLOCKS=16384,262144,1048576] [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::page -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tantivy::directory::{AntiCallToken, TerminatingWrite};
use tantivy::schema::document::Document;
use tantivy::schema::{OwnedValue, Value as _};
use tantivy::space_usage::PerFieldSpaceUsage;
use tantivy::store::{Compressor, StoreWriter, ZstdCompressor};
use tantivy::{Searcher, TantivyDocument};

use crate::span::f;
use crate::{Options, Store};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn open() -> (String, Store) {
    let dir = env("DISK_STORE");
    let st = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
    (dir, st)
}

/// Prints the result, and writes it to `DISK_OUT` when that is set.
fn out(v: &Value) {
    let text = serde_json::to_string_pretty(v).unwrap();
    println!("{text}");
    if let Ok(path) = std::env::var("DISK_OUT") {
        std::fs::write(path, text + "\n").unwrap();
    }
}

/// Bytes of the files in a folder by the end of the file name (`store`, `idx`, `pos`, `term`, `fast`, ...).
fn files(dir: &Path) -> BTreeMap<String, u64> {
    let mut by = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let m = e.metadata().unwrap();
        if !m.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let (stem, ext) = name.split_once('.').unwrap_or((&name, ""));
        let segment_file = stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit());
        // `<segment>.<opstamp>.del`: the kind is the last part.
        let kind = if segment_file { ext.rsplit('.').next().unwrap_or(ext).to_string() } else { "other".to_string() };
        *by.entry(kind).or_insert(0) += m.len();
    }
    by
}

fn per_field(u: &PerFieldSpaceUsage, into: &mut BTreeMap<String, u64>) {
    for fu in u.fields() {
        *into.entry(fu.field_name().to_string()).or_insert(0) += fu.total().get_bytes();
    }
}

/// What Tantivy says of one index: bytes per kind of data and per field, summed over its segments.
fn usage(s: &Searcher) -> Value {
    let u = s.space_usage().unwrap();
    let mut kinds: [BTreeMap<String, u64>; 5] = Default::default();
    let (mut data, mut offsets, mut deletes) = (0, 0, 0);
    for seg in u.segments() {
        for (k, part) in [seg.termdict(), seg.postings(), seg.positions(), seg.fast_fields(), seg.fieldnorms()].into_iter().enumerate() {
            per_field(part, &mut kinds[k]);
        }
        data += seg.store().data_usage().get_bytes();
        offsets += seg.store().offsets_usage().get_bytes();
        deletes += seg.deletes().get_bytes();
    }
    let [word_lists, span_lists, positions, columns, fieldnorms] = kinds;
    let sum = |m: &BTreeMap<String, u64>| m.values().sum::<u64>();
    json!({
        "segments": s.segment_readers().len(),
        "docs": s.segment_readers().iter().map(|r| r.num_docs() as u64).sum::<u64>(),
        "deleted_docs": s.segment_readers().iter().map(|r| r.num_deleted_docs() as u64).sum::<u64>(),
        "total": u.total().get_bytes(),
        "stored_docs": {"blocks": data, "places_of_blocks": offsets},
        "span_lists_total": sum(&span_lists), "positions_total": sum(&positions), "word_lists_total": sum(&word_lists),
        "columns_total": sum(&columns), "fieldnorms_total": sum(&fieldnorms), "deletes": deletes,
        "span_lists": span_lists, "positions": positions, "word_lists": word_lists, "columns": columns, "fieldnorms": fieldnorms,
    })
}

/// The stored documents of one index before compression: bytes of each stored field's values, how many values
/// each field has (a text that is cut has one value of `input` or `output` for each piece), and the bytes of the
/// documents as the doc store holds them (values plus field numbers and lengths).
fn stored(s: &Searcher) -> Value {
    let schema = s.schema();
    let mut by: BTreeMap<String, u64> = BTreeMap::new();
    let mut values: BTreeMap<String, u64> = BTreeMap::new();
    let (mut docs, mut doc_bytes) = (0u64, 0u64);
    for seg in s.segment_readers() {
        let store = seg.get_store_reader(2).unwrap();
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            (docs, doc_bytes) = (docs + 1, doc_bytes + store.get_document_bytes(doc).unwrap().len() as u64);
            let d: TantivyDocument = store.get(doc).unwrap();
            for (field, v) in d.iter_fields_and_values() {
                let n = match v.as_str() {
                    Some(t) => t.len(),
                    None if v.as_object().is_some() => serde_json::to_string(&OwnedValue::from(v)).unwrap().len(),
                    None => 8,
                };
                *by.entry(schema.get_field_name(field).to_string()).or_insert(0) += n as u64;
                *values.entry(schema.get_field_name(field).to_string()).or_insert(0) += 1;
            }
        }
    }
    json!({"docs": docs, "doc_bytes": doc_bytes, "value_bytes_by_field": by, "values_by_field": values})
}

/// The texts of the span index with a recipe (ANU-72; a store written with `Options::pieces` has them, and from
/// change 3b-2 on only a text with a pointer has a recipe, docs/DESIGN-PIECES.md 2.2): for the input and for the
/// output, how many texts have a recipe, how many pieces they have, and how many of these texts are one piece. From
/// the columns `r_in` and `r_out`, of the live spans.
fn cut_texts(s: &Searcher) -> Value {
    let mut by = Map::new();
    for name in [f::PIECE_COLUMNS[4], f::PIECE_COLUMNS[5]] {
        let (mut texts, mut pieces, mut of_one_piece) = (0u64, 0u64, 0u64);
        for seg in s.segment_readers() {
            let col = seg.fast_fields().u64(name).unwrap();
            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                let n: u64 = col.values_for_doc(doc).map(|run| crate::cut::run_of(run).count() as u64).sum();
                (texts, pieces, of_one_piece) = (texts + (n > 0) as u64, pieces + n, of_one_piece + (n == 1) as u64);
            }
        }
        by.insert(name.to_string(), json!({"texts_with_a_recipe": texts, "pieces": pieces, "texts_of_one_piece": of_one_piece}));
    }
    Value::Object(by)
}

/// The text fields of the span index: words in the word lists, entries in the span lists (one per word and span),
/// and positions (one per word of the text).
fn text_counts(st: &Store) -> Value {
    let s = st.searcher();
    let mut by = Map::new();
    for (name, field) in [(f::INPUT, st.fields.input), (f::OUTPUT, st.fields.output), (f::ERROR, st.fields.error)] {
        let (mut words, mut entries, mut positions) = (0u64, 0u64, 0u64);
        for seg in s.segment_readers() {
            let inv = seg.inverted_index(field).unwrap();
            positions += inv.total_num_tokens().unwrap();
            let mut stream = inv.terms().stream().unwrap();
            while stream.advance() {
                (words, entries) = (words + 1, entries + stream.value().doc_freq as u64);
            }
        }
        by.insert(name.to_string(), json!({"words_of_all_segments": words, "span_list_entries": entries, "positions": positions}));
    }
    Value::Object(by)
}

/// The data file: the bytes of `input` and `output` (as text, after the JSON escapes are read), and the rest.
fn raw(path: &str) -> Value {
    let mut r = io::BufReader::with_capacity(8 << 20, std::fs::File::open(path).unwrap());
    let (mut spans, mut file, mut input, mut output) = (0u64, 0u64, 0u64, 0u64);
    let mut line = String::new();
    while r.read_line(&mut line).unwrap() > 0 {
        let v: Value = serde_json::from_str(&line).unwrap();
        let len = |k: &str| v[k].as_str().map_or(0, str::len) as u64;
        (spans, file, input, output) = (spans + 1, file + line.len() as u64, input + len("input"), output + len("output"));
        line.clear();
    }
    json!({"file": path, "spans": spans, "file_bytes": file, "input_text_bytes": input, "output_text_bytes": output, "all_other_bytes": file - input - output})
}

/// `DISK_STORE=<store> [DISK_DATA=<spans.ndjson>] [DISK_OUT=<file>]`: the bytes of a store by kind of file, by
/// index, and by field where Tantivy can say it.
#[test]
#[ignore]
fn parts() {
    let (dir, st) = open();
    let (spans, traces) = st.both();
    let live = crate::door::live(Path::new(&dir)).unwrap();
    let by_file = json!({"spans": files(&live), "traces": files(&live.join("traces"))});
    let disk = st.disk_bytes().unwrap();
    let raw = std::env::var("DISK_DATA").ok().map(|p| raw(&p));
    out(&json!({
        "what": "Bytes of a magpie store by part (crates/core/src/disk.rs, test `parts`). No times. `files`: sizes of the files, by the end of the file name. `tantivy`: Searcher::space_usage of each index, per kind of data and per field, summed over the segments. `stored_before_compression`: the stored documents as the doc store holds them before compression, and how many values each stored field has. `cut_texts`: the texts that are cut into pieces (only with the test switch of ANU-72 build step 2), from the recipe columns.",
        "store": dir, "disk_bytes": disk, "raw": raw,
        "disk_per_raw": raw.as_ref().map(|r| disk as f64 / r["file_bytes"].as_u64().unwrap() as f64),
        "files": by_file,
        "tantivy": {"spans": usage(&spans), "traces": usage(&traces)},
        "stored_before_compression": {"spans": stored(&spans), "traces": stored(&traces)},
        "text_fields": text_counts(&st),
        "cut_texts": cut_texts(&spans),
    }));
}

/// Counts what is written to it.
struct Count(Arc<AtomicU64>);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.fetch_add(b.len() as u64, Ordering::Relaxed);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl TerminatingWrite for Count {
    fn terminate_ref(&mut self, _: AntiCallToken) -> io::Result<()> {
        Ok(())
    }
}

/// Tantivy's rule for the blocks of a doc store (`StoreWriter::check_flush_block`), without the compression: which
/// spans share a block, and how many bytes each block has before compression.
struct Blocks {
    block_bytes: usize,
    /// (trace number, bytes) of the documents in the open block.
    open: Vec<(u64, u64)>,
    open_bytes: usize,
    blocks: u64,
    /// For each span: the bytes of its block (what a read of that one span decompresses).
    per_span: Vec<u64>,
    /// trace number -> (bytes of all blocks that hold a span of it, its last block, bytes of its own spans).
    per_trace: HashMap<u64, (u64, u64, u64)>,
}

impl Blocks {
    fn new(block_bytes: usize) -> Blocks {
        Blocks { block_bytes, open: Vec::new(), open_bytes: 0, blocks: 0, per_span: Vec::new(), per_trace: HashMap::new() }
    }

    fn add(&mut self, trace: u64, doc_bytes: usize) {
        self.open.push((trace, doc_bytes as u64));
        self.open_bytes += doc_bytes;
        if self.open_bytes + self.open.len() * 8 > self.block_bytes {
            self.end();
        }
    }

    /// Ends the open block. Also at the end of each segment.
    fn end(&mut self) {
        if self.open.is_empty() {
            return;
        }
        self.blocks += 1;
        // The block as it is compressed: the documents, then 4 bytes per document and 4 for their count.
        let bytes = (self.open_bytes + self.open.len() * 4 + 4) as u64;
        for (trace, own) in self.open.drain(..) {
            self.per_span.push(bytes);
            let t = self.per_trace.entry(trace).or_insert((0, 0, 0));
            if t.1 != self.blocks {
                (t.0, t.1) = (t.0 + bytes, self.blocks);
            }
            t.2 += own;
        }
        self.open_bytes = 0;
    }
}

fn spread(mut v: Vec<u64>) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    v.sort_unstable();
    let at = |per_mille: usize| v[((v.len() - 1) * per_mille).div_ceil(1000)];
    json!({"mean": v.iter().sum::<u64>() / v.len() as u64, "p50": at(500), "p99": at(990), "max": v[v.len() - 1]})
}

/// `DISK_STORE=<store> DISK_TRIES=<level>:<block bytes>,... [DISK_OUT=<file>]`: the size of the stored documents
/// of both indexes if they were written again with zstd at each level and block size (level 0: LZ4). Every
/// document goes through Tantivy's own `StoreWriter`, segment by segment, into a counter: the bytes are those of
/// the `.store` files that a load with these settings writes, but for the blocks at the ends of merged segments.
/// The rest of the store does not depend on these settings. Also the counted cost of a read: the bytes to
/// decompress for one span, and for all spans of one trace (each block once).
#[test]
#[ignore]
fn recompress() {
    let (dir, st) = open();
    let tries: Vec<(i32, usize)> = env("DISK_TRIES").split(',').map(|t| t.split_once(':').map(|(l, b)| (l.parse().unwrap(), b.parse().unwrap())).expect("level:bytes")).collect();
    let mut sizes: Vec<usize> = tries.iter().map(|t| t.1).collect();
    sizes.sort_unstable();
    sizes.dedup();
    let (spans, traces) = st.both();
    let live = crate::door::live(Path::new(&dir)).unwrap();
    let files_now = [files(&live), files(&live.join("traces"))];
    let store_now: u64 = files_now.iter().map(|f| f.get("store").copied().unwrap_or(0)).sum();
    let disk = st.disk_bytes().unwrap();
    // [spans, traces] bytes of each try
    let counts: Vec<[Arc<AtomicU64>; 2]> = tries.iter().map(|_| Default::default()).collect();
    let mut sims: Vec<Blocks> = sizes.iter().map(|b| Blocks::new(*b)).collect();
    let mut docs_bytes = [0u64; 2];
    for (i, s) in [&spans, &traces].into_iter().enumerate() {
        for seg in s.segment_readers() {
            let mut writers: Vec<StoreWriter> = tries
                .iter()
                .zip(&counts)
                .map(|((level, block), count)| {
                    let to: Box<dyn TerminatingWrite + Send + Sync> = Box::new(Count(count[i].clone()));
                    let compressor = if *level == 0 { Compressor::Lz4 } else { Compressor::Zstd(ZstdCompressor { compression_level: Some(*level) }) };
                    // Each writer compresses on a thread of its own.
                    StoreWriter::new(io::BufWriter::new(to), compressor, *block, true).unwrap()
                })
                .collect();
            let store = seg.get_store_reader(2).unwrap();
            let trace_num = (i == 0).then(|| seg.fast_fields().u64(f::TRACE_NUM).unwrap());
            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                let bytes = store.get_document_bytes(doc).unwrap();
                docs_bytes[i] += bytes.len() as u64;
                for w in &mut writers {
                    w.store_bytes(&bytes).unwrap();
                }
                if let Some(col) = &trace_num {
                    let trace = col.first(doc).expect("a span has a trace number");
                    sims.iter_mut().for_each(|b| b.add(trace, bytes.len()));
                }
            }
            writers.into_iter().for_each(|w| w.close().unwrap());
            sims.iter_mut().for_each(Blocks::end);
        }
    }
    let rows: Vec<Value> = tries
        .iter()
        .zip(&counts)
        .map(|((level, block), count)| {
            let (s, t) = (count[0].load(Ordering::Relaxed), count[1].load(Ordering::Relaxed));
            json!({"zstd_level": level, "block_bytes": block, "spans_store_bytes": s, "traces_store_bytes": t, "disk_bytes_with_it": disk - store_now + s + t})
        })
        .collect();
    let reads: Vec<Value> = sims
        .into_iter()
        .map(|b| {
            let (blocks, own): (Vec<u64>, Vec<u64>) = b.per_trace.values().map(|t| (t.0, t.2)).unzip();
            json!({
                "block_bytes": b.block_bytes, "blocks": b.blocks,
                "bytes_to_decompress_for_one_span": spread(b.per_span),
                "bytes_to_decompress_for_one_trace": spread(blocks),
                "stored_bytes_of_one_trace": spread(own),
            })
        })
        .collect();
    out(&json!({
        "what": "The stored documents of a magpie store written again with other doc store settings (crates/core/src/disk.rs, test `recompress`). No times. zstd_level 0 is LZ4. `disk_bytes_with_it` = the store's bytes now, minus its `.store` files, plus the new ones. `reads`: counted from Tantivy's block rule; a read of one span decompresses its whole block; a read of one trace decompresses each block that holds one of its spans once.",
        "store": dir, "disk_bytes_now": disk, "store_files_bytes_now": store_now,
        "stored_docs_before_compression": {"spans": docs_bytes[0], "traces": docs_bytes[1]},
        "tries": rows, "reads": reads,
    }));
}

/// `DISK_STORE=<store> DISK_WORK=<folder>`: the stored documents of both indexes as the doc store holds them before
/// compression, for the offline test of zstd with a trained dictionary (F71, `results/disk-nonrepeat/dict.py`).
/// Writes `<work>/spans.docs` and `<work>/traces.docs`: for each live document in the order of its segment, a u32
/// (LE) length, the trace number (u64, `u64::MAX` for a document of no trace), the hour of its start (i64,
/// `i64::MIN` when it has none), then the bytes; a u32 `u32::MAX` ends each segment. The files hold the TEXT of the
/// store: keep them out of `results/` and delete them after the run.
#[test]
#[ignore]
fn docs() {
    let (_, st) = open();
    let work = env("DISK_WORK");
    std::fs::create_dir_all(&work).unwrap();
    let (spans, traces) = st.both();
    for (name, s, start) in [("spans", &spans, f::STARTED_AT), ("traces", &traces, f::TR_STARTED_AT)] {
        let file = std::fs::File::create(Path::new(&work).join(format!("{name}.docs"))).unwrap();
        let mut w = io::BufWriter::with_capacity(8 << 20, file);
        for seg in s.segment_readers() {
            let store = seg.get_store_reader(2).unwrap();
            let num = seg.fast_fields().u64(f::TRACE_NUM).ok();
            let at = seg.fast_fields().i64(start).ok();
            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                let bytes = store.get_document_bytes(doc).unwrap();
                let num = num.as_ref().and_then(|c| c.first(doc)).unwrap_or(u64::MAX);
                let hour = at.as_ref().and_then(|c| c.first(doc)).map_or(i64::MIN, |t| t.div_euclid(3_600_000));
                w.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
                w.write_all(&num.to_le_bytes()).unwrap();
                w.write_all(&hour.to_le_bytes()).unwrap();
                w.write_all(&bytes).unwrap();
            }
            w.write_all(&u32::MAX.to_le_bytes()).unwrap();
        }
        w.flush().unwrap();
    }
}

/// `DISK_STORE=<store> DISK_WORK=<folder>`: the trace-hour of every document of the span index, for the offline
/// dictionary test on the REAL doc store blocks (F73, `results/dict-levels/dict_levels.py`, which reads the blocks
/// from the `.store` files itself). Writes `<work>/spans.keys`, numbers only: for each segment its id (u8 length,
/// then the 32 hex characters of the `.store` file name) and max_doc (u32 LE), then for each document 0..max_doc a u8
/// (1 = deleted), the trace number (u64 LE, `u64::MAX` for none) and the hour of its start (i64 LE, `i64::MIN`).
#[test]
#[ignore]
fn keys() {
    let (_, st) = open();
    let work = env("DISK_WORK");
    std::fs::create_dir_all(&work).unwrap();
    let mut w = io::BufWriter::new(std::fs::File::create(Path::new(&work).join("spans.keys")).unwrap());
    for seg in st.searcher().segment_readers() {
        let id = seg.segment_id().uuid_string();
        w.write_all(&[id.len() as u8]).unwrap();
        w.write_all(id.as_bytes()).unwrap();
        w.write_all(&seg.max_doc().to_le_bytes()).unwrap();
        let num = seg.fast_fields().u64(f::TRACE_NUM).ok();
        let at = seg.fast_fields().i64(f::STARTED_AT).ok();
        for doc in 0..seg.max_doc() {
            let num = num.as_ref().and_then(|c| c.first(doc)).unwrap_or(u64::MAX);
            let hour = at.as_ref().and_then(|c| c.first(doc)).map_or(i64::MIN, |t| t.div_euclid(3_600_000));
            w.write_all(&[seg.is_deleted(doc) as u8]).unwrap();
            w.write_all(&num.to_le_bytes()).unwrap();
            w.write_all(&hour.to_le_bytes()).unwrap();
        }
    }
    w.flush().unwrap();
}

/// `DISK_STORE=<store> DISK_WORK=<folder> [DISK_OUT=<file>]`: step 0 of `docs/DESIGN-TEXTSTORE.md`, the span index
/// split in two. For each segment, every live document is stored again through Tantivy's own `StoreWriter` (the
/// store's level and block size) twice, into counters: whole (the control), and without `input`, `output`,
/// `r_in_end`, `r_out_end` (the doc store of the design). The moved values go to `<work>/spans.texts` for
/// `results/textstore/step0.py`: for each segment its id (u8 length, the 32 hex characters) and max_doc (u32 LE),
/// then for each document a u8 (1 = deleted) and, for the input and the output, the count of values (u32 LE), each
/// value (u32 LE length, bytes) and the end bytes (u32 LE length, bytes). That file holds the TEXT of the store:
/// keep it out of `results/` and delete it after the run. The output: bytes and counts per segment.
#[test]
#[ignore]
fn split() {
    let (dir, st) = open();
    let work = env("DISK_WORK");
    std::fs::create_dir_all(&work).unwrap();
    let fs = st.fields;
    let spans = st.searcher();
    let schema = spans.schema().clone();
    let settings = spans.index().settings().clone();
    let moved = [fs.input, fs.output, fs.r_end[0], fs.r_end[1]];
    let mut w = io::BufWriter::with_capacity(8 << 20, std::fs::File::create(Path::new(&work).join("spans.texts")).unwrap());
    let mut rows = Vec::new();
    for seg in spans.segment_readers() {
        let id = seg.segment_id().uuid_string();
        w.write_all(&[id.len() as u8]).unwrap();
        w.write_all(id.as_bytes()).unwrap();
        w.write_all(&seg.max_doc().to_le_bytes()).unwrap();
        let counts: [Arc<AtomicU64>; 2] = Default::default();
        let mut writers: Vec<StoreWriter> = counts
            .iter()
            .map(|c| StoreWriter::new(io::BufWriter::new(Box::new(Count(c.clone())) as Box<dyn TerminatingWrite + Send + Sync>), settings.docstore_compression, settings.docstore_blocksize, true).unwrap())
            .collect();
        let store = seg.get_store_reader(2).unwrap();
        let (mut live, mut text_bytes, mut values) = (0u64, 0u64, 0u64);
        for doc in 0..seg.max_doc() {
            let deleted = seg.is_deleted(doc);
            w.write_all(&[deleted as u8]).unwrap();
            let d: TantivyDocument = if deleted { TantivyDocument::default() } else { store.get(doc).unwrap() };
            for which in 0..2 {
                let vals: Vec<&str> = d.get_all([fs.input, fs.output][which]).filter_map(|v| v.as_str()).collect();
                let end = d.get_first(fs.r_end[which]).and_then(|v| v.as_str()).unwrap_or("");
                w.write_all(&(vals.len() as u32).to_le_bytes()).unwrap();
                for v in &vals {
                    w.write_all(&(v.len() as u32).to_le_bytes()).unwrap();
                    w.write_all(str::as_bytes(v)).unwrap();
                }
                w.write_all(&(end.len() as u32).to_le_bytes()).unwrap();
                w.write_all(str::as_bytes(end)).unwrap();
                text_bytes += vals.iter().map(|v| v.len() as u64).sum::<u64>() + end.len() as u64;
                values += vals.len() as u64;
            }
            if deleted {
                continue;
            }
            live += 1;
            let mut rest = TantivyDocument::default();
            for (field, value) in d.field_values().filter(|(f, _)| !moved.contains(f)) {
                rest.add_field_value(field, value);
            }
            writers[0].store(&d, &schema).unwrap();
            writers[1].store(&rest, &schema).unwrap();
        }
        writers.into_iter().for_each(|x| x.close().unwrap());
        rows.push(json!({
            "segment": id, "max_doc": seg.max_doc(), "live_docs": live, "text_values": values, "text_bytes": text_bytes,
            "whole_docs_stored_again": counts[0].load(Ordering::Relaxed), "docs_without_texts_stored_again": counts[1].load(Ordering::Relaxed),
        }));
    }
    w.flush().unwrap();
    out(&json!({
        "what": "Step 0 of docs/DESIGN-TEXTSTORE.md (crates/core/src/disk.rs, test `split`): each live span document stored again through Tantivy's StoreWriter with the store's own settings, whole and without input, output, r_in_end, r_out_end, per segment. Bytes and counts; the moved values are in a work file that is not a result.",
        "store": dir, "zstd_and_block": format!("{:?} {}", settings.docstore_compression, settings.docstore_blocksize), "segments": rows,
    }));
}

/// One segment in memory made from `docs` with `schema` (zstd 9 in blocks of 1 MiB, as the span index), and
/// Tantivy's space usage of it (`usage`). For the byte tests of F74.
fn small_index(schema: &tantivy::schema::Schema, docs: Vec<TantivyDocument>) -> Value {
    let settings = tantivy::IndexSettings { docstore_compression: Compressor::Zstd(ZstdCompressor { compression_level: Some(9) }), docstore_blocksize: 1 << 20, ..Default::default() };
    let mut w = tantivy::Index::builder().schema(schema.clone()).settings(settings).single_segment_index_writer(tantivy::directory::RamDirectory::create(), 64 << 20).unwrap();
    for d in docs {
        w.add_document(d).unwrap();
    }
    usage(&w.finalize().unwrap().reader().unwrap().searcher())
}

/// A hash of 64 bits for the byte tests of F74 (std's SipHash with its fixed keys: the same in one build; a product
/// would need a hash named for ever). Only the SIZE of a word list of such numbers is measured with it.
fn hash64(parts: &[&str]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    parts.iter().for_each(|p| p.hash(&mut h));
    h.finish()
}

/// Sum of a per-field map of `usage` for some fields.
fn of_fields(u: &Value, kind: &str, names: &[&str]) -> u64 {
    names.iter().map(|n| u[kind][*n].as_u64().unwrap_or(0)).sum()
}

/// `DISK_STORE=<store> [DISK_OUT=<file>]`: F74, the word lists of the ids. For each segment of the span index, its
/// live documents' `trace_id`, `span_id` and `parent_span_id` are put into one segment in memory, in each of these
/// forms, and Tantivy says the bytes of each field: the terms as today (`raw`, Basic; the control of the store's own
/// word list and span list), the column alone (no terms), a term of a 64-bit hash, a term of a 64-bit hash of the
/// pair (trace id, span id), the span id as a number when it is 16 hex characters. Also the spans per trace (what a
/// look-up by the trace and a column costs), and the store's own bytes of every id field of both indexes. No text.
#[test]
#[ignore]
fn idlists() {
    use tantivy::schema::{IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions};
    let (dir, st) = open();
    let fs = st.fields;
    let (spans, traces) = st.both();
    let mut b = Schema::builder();
    let terms = TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic));
    let span_term = b.add_text_field("span_term", terms.clone());
    let span_col = b.add_text_field("span_col", TextOptions::default().set_fast("raw"));
    let span_hash = b.add_u64_field("span_hash", NumericOptions::default().set_indexed());
    let pair_hash = b.add_u64_field("pair_hash", NumericOptions::default().set_indexed());
    let span_hex = b.add_u64_field("span_hex", NumericOptions::default().set_indexed());
    let trace_term = b.add_text_field("trace_term", terms.clone());
    let trace_hash = b.add_u64_field("trace_hash", NumericOptions::default().set_indexed());
    let parent_term = b.add_text_field("parent_term", terms);
    let schema = b.build();
    let names = ["span_term", "span_col", "span_hash", "pair_hash", "span_hex", "trace_term", "trace_hash", "parent_term"];
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    let (mut not_hex, mut docs_all) = (0u64, 0u64);
    let mut per_trace: HashMap<String, u64> = HashMap::new();
    for seg in spans.segment_readers() {
        let store = seg.get_store_reader(2).unwrap();
        let mut docs = Vec::new();
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            let d: TantivyDocument = store.get(doc).unwrap();
            let text = |field| d.get_first(field).and_then(|v| v.as_str()).map(str::to_string);
            let (t, s, p) = (text(fs.trace_id).unwrap_or_default(), text(fs.span_id).unwrap_or_default(), text(fs.parent_span_id));
            let mut n = TantivyDocument::default();
            n.add_text(span_term, &s);
            n.add_text(span_col, &s);
            n.add_u64(span_hash, hash64(&[&s]));
            n.add_u64(pair_hash, hash64(&[&t, &s]));
            let hex = (s.len() == 16 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))).then(|| u64::from_str_radix(&s, 16).ok()).flatten();
            not_hex += hex.is_none() as u64;
            n.add_u64(span_hex, hex.unwrap_or_else(|| hash64(&[&s])));
            n.add_text(trace_term, &t);
            n.add_u64(trace_hash, hash64(&[&t]));
            if let Some(p) = p {
                n.add_text(parent_term, &p);
            }
            *per_trace.entry(t).or_insert(0) += 1;
            docs.push(n);
        }
        docs_all += docs.len() as u64;
        let u = small_index(&schema, docs);
        for name in names {
            for kind in ["word_lists", "span_lists", "columns", "positions"] {
                *totals.entry(format!("{name}.{kind}")).or_insert(0) += u[kind][name].as_u64().unwrap_or(0);
            }
        }
    }
    let mut sizes: Vec<u64> = per_trace.into_values().collect();
    let own = |s: &Searcher, names: &[&str]| -> Value {
        let u = usage(s);
        names.iter().map(|n| (n.to_string(), json!({"word_lists": of_fields(&u, "word_lists", &[n]), "span_lists": of_fields(&u, "span_lists", &[n]), "columns": of_fields(&u, "columns", &[n]), "positions": of_fields(&u, "positions", &[n])}))).collect::<Map<String, Value>>().into()
    };
    sizes.sort_unstable();
    out(&json!({
        "what": "F74 (crates/core/src/disk.rs, test `idlists`): the id fields of the span index in other forms, each segment's live documents in one segment in memory per real segment (Tantivy 0.27's bytes per field); and the store's own bytes of the id fields of both indexes. No text.",
        "store": dir, "live_spans": docs_all, "span_ids_not_16_hex": not_hex,
        "forms": totals,
        "spans_per_trace": {"traces": sizes.len(), "mean": docs_all as f64 / sizes.len().max(1) as f64, "p50": sizes.get(sizes.len() / 2), "p99": sizes.get(sizes.len() * 99 / 100), "max": sizes.last()},
        "store_span_index": own(&spans, &["span_id", "trace_id", "parent_span_id", "user_id", "session_id", "name", "kind", "model", "r_piece"]),
        "store_traces_index": own(&traces, &["tr_id", "trace_id", "tr_root_span_id", "tr_user", "tr_session", "tr_name", "tr_facts", "sc_span_id", "ss_id"]),
    }));
}

/// A VInt (7 bits a byte) into `out`.
fn vint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n as u8 & 0x7F) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// `DISK_STORE=<store with pieces> [DISK_OUT=<file>]`: F74, Experiment B offline: W (`w_in`, `w_out`) shared, against
/// today's W. Two exact forms, each built per real segment as one segment in memory (Tantivy's bytes):
/// H1, per trace and hour: one document per (trace number, hour of the start) of the spans with W in the segment, its
/// words the union of their W (`gw_in`, `gw_out`, Basic), and a stored blob: the members (VInt deltas of doc ids), then
/// for each word of the group in word order its members, as a bitmap or a VInt list, whichever is smaller.
/// H2, per pointed piece: one document per piece that a pointer names (`r_piece`), its words the words of the piece
/// (the plain analyzer on the owner's value), the piece number as a column; who points to it is `r_piece`, which
/// the store has already; the field of the pointer is in the recipe columns.
/// Checks: H2 covers W (every word of W of a span is a word of one of its pointed pieces of that field; counted).
/// Read counts for sample words (the 10 most common words of W, 10 in the middle, 10 rare; hashes only).
#[test]
#[ignore]
fn shared_w() {
    use std::collections::{HashSet};
    use tantivy::schema::{BytesOptions, IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions};
    use tantivy::{DocSet, TERMINATED};
    let (dir, st) = open();
    let fs = st.fields;
    let spans = st.searcher();
    let segs = spans.segment_readers();
    let mut an = crate::tokenizer::analyzer();
    // Words: one id each, over all segments.
    let mut ids: HashMap<Vec<u8>, u32> = HashMap::new();
    let id_of = |w: &[u8], ids: &mut HashMap<Vec<u8>, u32>| -> u32 {
        let n = ids.len() as u32;
        *ids.entry(w.to_vec()).or_insert(n)
    };
    // 1. The pointed pieces and how many spans point to each.
    let mut pointed: HashMap<u64, u64> = HashMap::new();
    for seg in segs {
        let inv = seg.inverted_index(fs.r_piece).unwrap();
        let mut s = inv.terms().stream().unwrap();
        while s.advance() {
            let n = u64::from_be_bytes(s.key().try_into().expect("a u64 term"));
            *pointed.entry(n).or_insert(0) += s.value().doc_freq as u64;
        }
    }
    // 2. The words of each pointed piece, from its owner's value; per segment the documents of H2.
    let mut piece_words: HashMap<u64, Vec<u32>> = HashMap::new();
    let mut piece_owner: HashMap<u64, (u32, u32)> = HashMap::new();
    let mut b = Schema::builder();
    let words = TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic));
    let pw = b.add_text_field("pw", words.clone());
    let pn = b.add_u64_field("pn", NumericOptions::default().set_fast());
    let gw = [b.add_text_field("gw_in", words.clone()), b.add_text_field("gw_out", words)];
    let gm = b.add_bytes_field("gm", BytesOptions::default().set_stored());
    let schema = b.build();
    let mut h2 = (0u64, 0u64, 0u64, 0u64); // word lists, span lists, columns, documents
    for (ord, seg) in segs.iter().enumerate() {
        let store = seg.get_store_reader(2).unwrap();
        let cols = [seg.fast_fields().u64(f::PIECE_COLUMNS[0]).unwrap(), seg.fast_fields().u64(f::PIECE_COLUMNS[1]).unwrap()];
        let mut docs = Vec::new();
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            let own: [Vec<u64>; 2] = [0, 1].map(|w| cols[w].values_for_doc(doc).flat_map(crate::cut::run_of).collect());
            if !own.iter().flatten().any(|n| pointed.contains_key(n)) {
                continue;
            }
            let d: TantivyDocument = store.get(doc).unwrap();
            for which in 0..2 {
                if own[which].is_empty() {
                    continue; // a whole text: it owns no piece
                }
                let vals: Vec<&str> = d.get_all([fs.input, fs.output][which]).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).collect();
                assert_eq!(vals.len(), own[which].len(), "a value for each own piece");
                for (v, n) in vals.iter().zip(&own[which]) {
                    if !pointed.contains_key(n) {
                        continue;
                    }
                    let mut set: Vec<u32> = Vec::new();
                    let mut joined = String::new();
                    let mut ts = an.token_stream(v);
                    let mut seen = HashSet::new();
                    while ts.advance() {
                        let t = ts.token().text.clone();
                        if seen.insert(t.clone()) {
                            set.push(id_of(t.as_bytes(), &mut ids));
                            joined.push_str(&t);
                            joined.push(' ');
                        }
                    }
                    piece_words.insert(*n, set);
                    piece_owner.insert(*n, (ord as u32, doc));
                    let mut p = TantivyDocument::default();
                    p.add_text(pw, &joined);
                    p.add_u64(pn, *n);
                    docs.push(p);
                }
            }
        }
        h2.3 += docs.len() as u64;
        let u = small_index(&schema, docs);
        (h2.0, h2.1, h2.2) = (h2.0 + of_fields(&u, "word_lists", &["pw"]), h2.1 + of_fields(&u, "span_lists", &["pw"]), h2.2 + of_fields(&u, "columns", &["pn"]));
    }
    // 3. Today's W, H1, and the check that H2 covers W.
    let mut today = (0u64, 0u64, 0u64); // word lists, span lists, postings entries
    let mut h1 = (0u64, 0u64, 0u64, 0u64, 0u64); // word lists, span lists, stored, groups, blob bytes before packing
    let mut not_covered = 0u64;
    let mut df: HashMap<(usize, u32), u64> = HashMap::new(); // (field, word) -> spans with it in W
    let mut groups_of: HashMap<(usize, u32), u64> = HashMap::new(); // (field, word) -> groups with it
    let mut members_read: HashMap<(usize, u32), u64> = HashMap::new(); // (field, word) -> members of those groups
    let u_store = usage(&spans);
    today.0 = of_fields(&u_store, "word_lists", &["w_in", "w_out"]);
    today.1 = of_fields(&u_store, "span_lists", &["w_in", "w_out"]);
    for seg in segs {
        let num = seg.fast_fields().u64(f::TRACE_NUM).unwrap();
        let at = seg.fast_fields().i64(f::STARTED_AT).unwrap();
        let p_cols = [seg.fast_fields().u64(f::PIECE_COLUMNS[0]).unwrap(), seg.fast_fields().u64(f::PIECE_COLUMNS[1]).unwrap()];
        let r_cols = [seg.fast_fields().u64(f::PIECE_COLUMNS[4]).unwrap(), seg.fast_fields().u64(f::PIECE_COLUMNS[5]).unwrap()];
        // doc -> words of its W, per field
        let mut w_of: HashMap<u32, [Vec<u32>; 2]> = HashMap::new();
        for which in 0..2 {
            let inv = seg.inverted_index(fs.w[which]).unwrap();
            let mut s = inv.terms().stream().unwrap();
            while s.advance() {
                let id = id_of(s.key(), &mut ids);
                let mut p = inv.read_postings_from_terminfo(s.value(), IndexRecordOption::Basic).unwrap();
                let mut doc = p.doc();
                while doc != TERMINATED {
                    if !seg.is_deleted(doc) {
                        w_of.entry(doc).or_default()[which].push(id);
                        today.2 += 1;
                        *df.entry((which, id)).or_insert(0) += 1;
                    }
                    doc = p.advance();
                }
            }
        }
        // H2 covers W: each word of W(E, field) is a word of a pointed piece of E's recipe of that field.
        for (doc, ws) in &w_of {
            for which in 0..2 {
                if ws[which].is_empty() {
                    continue;
                }
                let own: HashSet<u64> = p_cols[which].values_for_doc(*doc).flat_map(crate::cut::run_of).collect();
                let mut cover: HashSet<u32> = HashSet::new();
                for n in r_cols[which].values_for_doc(*doc).flat_map(crate::cut::run_of).filter(|n| !own.contains(n)) {
                    cover.extend(piece_words.get(&n).into_iter().flatten().copied());
                }
                not_covered += ws[which].iter().filter(|w| !cover.contains(w)).count() as u64;
            }
        }
        // H1: the groups of this segment.
        let mut groups: BTreeMap<(u64, i64), Vec<u32>> = BTreeMap::new();
        for doc in w_of.keys() {
            let key = (num.first(*doc).unwrap_or(u64::MAX), at.first(*doc).map_or(i64::MIN, |t| t.div_euclid(3_600_000)));
            groups.entry(key).or_default().push(*doc);
        }
        let mut word_text: HashMap<u32, Vec<u8>> = HashMap::new();
        for (w, id) in &ids {
            word_text.insert(*id, w.clone());
        }
        let mut docs = Vec::new();
        for members in groups.values_mut() {
            members.sort_unstable();
            let m = members.len();
            let mut blob = Vec::new();
            vint(m as u64, &mut blob);
            let mut last = 0u32;
            for d in members.iter() {
                vint((d - last) as u64, &mut blob);
                last = *d;
            }
            let mut g = TantivyDocument::default();
            for which in 0..2 {
                let mut by_word: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
                for (i, d) in members.iter().enumerate() {
                    for w in &w_of[d][which] {
                        by_word.entry(*w).or_default().push(i as u32);
                    }
                }
                let mut joined = Vec::new();
                for (w, list) in &by_word {
                    joined.extend_from_slice(&word_text[w]);
                    joined.push(b' ');
                    *groups_of.entry((which, *w)).or_insert(0) += 1;
                    *members_read.entry((which, *w)).or_insert(0) += m as u64;
                    let mut l = Vec::new();
                    let mut prev = 0u32;
                    for i in list {
                        vint((i - prev) as u64, &mut l);
                        prev = *i;
                    }
                    let bitmap = m.div_ceil(8);
                    if bitmap < l.len() {
                        blob.push(1);
                        let mut bits = vec![0u8; bitmap];
                        list.iter().for_each(|i| bits[*i as usize / 8] |= 1 << (i % 8));
                        blob.extend(bits);
                    } else {
                        blob.push(0);
                        vint(list.len() as u64, &mut blob);
                        blob.extend(l);
                    }
                }
                if !joined.is_empty() {
                    g.add_text(gw[which], String::from_utf8(joined).unwrap());
                }
            }
            h1.4 += blob.len() as u64;
            g.add_bytes(gm, &blob);
            docs.push(g);
        }
        h1.3 += docs.len() as u64;
        let u = small_index(&schema, docs);
        h1.0 += of_fields(&u, "word_lists", &["gw_in", "gw_out"]);
        h1.1 += of_fields(&u, "span_lists", &["gw_in", "gw_out"]);
        h1.2 += u["stored_docs"]["blocks"].as_u64().unwrap() + u["stored_docs"]["places_of_blocks"].as_u64().unwrap();
    }
    // 4. Read counts for sample words.
    let mut by_df: Vec<((usize, u32), u64)> = df.iter().map(|(k, v)| (*k, *v)).collect();
    by_df.sort_by_key(|(k, v)| (std::cmp::Reverse(*v), *k));
    let n = by_df.len();
    let pick = |range: std::ops::Range<usize>| -> Vec<(usize, u32)> { by_df[range.start.min(n)..range.end.min(n)].iter().map(|x| x.0).collect() };
    let classes = [("most_common", pick(0..10)), ("middle", pick(n / 2..n / 2 + 10)), ("rare", pick(n.saturating_sub(10)..n))];
    let mut text_of: HashMap<u32, Vec<u8>> = HashMap::new();
    for (w, id) in &ids {
        text_of.insert(*id, w.clone());
    }
    let mut samples = Map::new();
    for (name, words) in classes {
        let (mut t_today, mut t_groups, mut t_members, mut t_pieces, mut t_rpiece, mut t_owners) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        let mut hashes = Vec::new();
        for key in &words {
            hashes.push(format!("{:016x}", hash64(&[&String::from_utf8_lossy(&text_of[&key.1])])));
            t_today += df[key];
            t_groups += groups_of.get(key).copied().unwrap_or(0);
            t_members += members_read.get(key).copied().unwrap_or(0);
            let mut owners = HashSet::new();
            for (p, ws) in &piece_words {
                if ws.contains(&key.1) {
                    t_pieces += 1;
                    t_rpiece += pointed[p];
                    owners.insert(piece_owner[p]);
                }
            }
            t_owners += owners.len() as u64;
        }
        samples.insert(name.into(), json!({
            "words": words.len(), "word_hashes": hashes,
            "today_w_entries": t_today,
            "h1_groups": t_groups, "h1_members_decoded": t_members,
            "h2_piece_documents": t_pieces, "h2_r_piece_entries": t_rpiece,
            "no_w_owner_documents_to_read_positions": t_owners,
        }));
    }
    out(&json!({
        "what": "F74, Experiment B offline (crates/core/src/disk.rs, test `shared_w`): W shared per trace and hour (H1, exact membership in a stored blob) and per pointed piece (H2, membership by r_piece), each built per real segment as one segment in memory with zstd 9 / 1 MiB (Tantivy 0.27's bytes); today's W from the store. Read counts per class of sample words (sums over the class; hashes, not words). No text.",
        "store": dir,
        "today_w": {"word_lists": today.0, "span_lists": today.1, "bytes": today.0 + today.1, "entries": today.2},
        "h1_per_trace_hour": {"groups": h1.3, "word_lists": h1.0, "span_lists": h1.1, "stored_membership": h1.2, "membership_before_packing": h1.4, "bytes": h1.0 + h1.1 + h1.2},
        "h2_per_pointed_piece": {"pointed_pieces": pointed.len(), "piece_documents": h2.3, "word_lists": h2.0, "span_lists": h2.1, "columns": h2.2, "bytes": h2.0 + h2.1 + h2.2},
        "h2_covers_w": {"words_of_w_not_in_a_pointed_piece": not_covered},
        "samples": samples,
    }));
}

/// The blocks of the live documents of one segment, by Tantivy's rule (as `Blocks`): for each document, in order,
/// the number of its block; and the bytes of each block before compression.
fn blocks_of(doc_bytes: &[usize], block_bytes: usize) -> (Vec<usize>, Vec<u64>) {
    let (mut of, mut sizes) = (Vec::with_capacity(doc_bytes.len()), Vec::new());
    let (mut bytes, mut docs) = (0usize, 0usize);
    for b in doc_bytes {
        of.push(sizes.len());
        (bytes, docs) = (bytes + b, docs + 1);
        if bytes + docs * 8 > block_bytes {
            sizes.push((bytes + docs * 4 + 4) as u64);
            (bytes, docs) = (0, 0);
        }
    }
    if docs > 0 {
        sizes.push((bytes + docs * 4 + 4) as u64);
    }
    (of, sizes)
}

/// What a read of these stored documents of one index unpacks, for each block size: the blocks that hold them
/// (each once), and their bytes before compression.
pub(crate) fn unpacked(s: &Searcher, rows: &[tantivy::DocAddress], block_sizes: &[usize]) -> Vec<Value> {
    let mut by_segment: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for a in rows {
        by_segment.entry(a.segment_ord).or_default().push(a.doc_id);
    }
    by_segment.values_mut().for_each(|d| {
        d.sort_unstable();
        d.dedup();
    });
    let docs: usize = by_segment.values().map(Vec::len).sum();
    // Per block size: (blocks, their bytes). And the bytes of the documents themselves.
    let mut totals = vec![(0u64, 0u64); block_sizes.len()];
    let mut own = 0u64;
    for (ord, wanted) in &by_segment {
        let seg = s.segment_reader(*ord);
        let store = seg.get_store_reader(2).unwrap();
        // The live documents in order, and the place of each wanted one among them.
        let (mut sizes, mut places) = (Vec::new(), Vec::new());
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            if wanted.binary_search(&doc).is_ok() {
                places.push(sizes.len());
            }
            sizes.push(store.get_document_bytes(doc).unwrap().len());
        }
        own += places.iter().map(|p| sizes[*p] as u64).sum::<u64>();
        for (total, block_bytes) in totals.iter_mut().zip(block_sizes) {
            let (of, bytes) = blocks_of(&sizes, *block_bytes);
            let mut blocks: Vec<usize> = places.iter().map(|p| of[*p]).collect();
            blocks.dedup(); // in order already
            total.0 += blocks.len() as u64;
            total.1 += blocks.iter().map(|b| bytes[*b]).sum::<u64>();
        }
    }
    block_sizes
        .iter()
        .zip(totals)
        .map(|(b, t)| json!({"block_bytes": b, "stored_documents_read": docs, "blocks_unpacked": t.0, "bytes_unpacked": t.1, "bytes_of_the_documents": own}))
        .collect()
}

/// `DISK_STORE=<store> DISK_WORD=<a word of the spans> [DISK_BLOCKS=<bytes>,...] [DISK_OUT=<file>]`: what a page of
/// 50 rows with previews reads and unpacks (ANU-71). Three pages: the 50 newest spans with the word, the 50 newest
/// traces, the 50 newest sessions. For each: the stored documents that the page reads now, and for the last two
/// also what it read before (the stored span that gives each preview; a list read at least those). The blocks are
/// counted by Tantivy's block rule on the documents of this store, for each block size of `DISK_BLOCKS`: the store
/// as it would be with that size. The traces index always has blocks of 16,384 bytes. No times.
#[test]
#[ignore]
fn page() {
    use crate::{Filter, SearchQuery, SessionQuery, Text, TraceFilter, TraceQuery};
    use tantivy::collector::DocSetCollector;
    use tantivy::query::{BooleanQuery, Query, TermQuery};
    use tantivy::schema::IndexRecordOption;
    use tantivy::{DocAddress, Term};

    let (dir, st) = open();
    let word = env("DISK_WORD");
    let sizes: Vec<usize> = std::env::var("DISK_BLOCKS").unwrap_or_else(|_| "16384,262144,1048576".into()).split(',').map(|b| b.parse().unwrap()).collect();
    let (spans, ts) = st.both();
    let fs = st.fields;
    let n = crate::KEPT_PREVIEW_CHARS;
    // The address of a span: the first one with these ids.
    let span_at = |trace: &str, span: &str| -> DocAddress {
        let term = |field, v: &str| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic)) };
        let q = BooleanQuery::intersection(vec![term(fs.trace_id, trace), term(fs.span_id, span)]);
        spans.search(&q, &DocSetCollector).unwrap().into_iter().min().expect("the span of a row is in the store")
    };
    // The summaries of these traces, and the stored spans that give their previews (`which`: 0 the input, 1 the
    // output, 2 both).
    let of_traces = |traces: &[(String, usize)]| -> (Vec<DocAddress>, Vec<DocAddress>) {
        let ids: Vec<&str> = traces.iter().map(|t| t.0.as_str()).collect();
        let addrs = st.summary_addrs(&ts, &ids).unwrap();
        let mut sources = Vec::new();
        for (id, which) in traces {
            let d: TantivyDocument = ts.doc(addrs[id]).unwrap();
            let root = st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some(id.clone()), ..Default::default() }, limit: 1, ..Default::default() }).unwrap().traces[0].root_span_id.clone();
            for w in (0..2).filter(|w| *which == 2 || which == w) {
                if d.get_first(fs.tr_texts[w]).and_then(|v| v.as_str()).is_some_and(|t| !t.is_empty()) {
                    let from = d.get_first(fs.tr_from[w]).and_then(|v| v.as_str()).unwrap_or(&root).to_string();
                    sources.push(span_at(id, &from));
                }
            }
        }
        (ids.iter().map(|id| addrs[*id]).collect(), sources)
    };
    let reads = || crate::testing::PREVIEW_READS.get();

    // 1. A page of spans.
    let before = reads();
    let page = st.search_query(&SearchQuery { filter: Filter { text: Some(Text::words(&word)), ..Default::default() }, limit: 50, preview_chars: Some(n), ..Default::default() }).unwrap();
    let span_reads = reads()[0] - before[0];
    let rows: Vec<DocAddress> = page.spans.iter().map(|r| span_at(&r.trace_id, &r.span_id)).collect();
    let span_page = json!({"rows": page.spans.len(), "stored_spans_read_by_the_call": span_reads, "span_index": unpacked(&spans, &rows, &sizes)});

    // 2. A page of traces.
    let before = reads();
    let page = st.find_traces(&TraceQuery { limit: 50, preview_chars: Some(n), ..Default::default() }).unwrap();
    let read = reads();
    let (summaries, sources) = of_traces(&page.traces.iter().map(|t| (t.trace_id.clone(), 2)).collect::<Vec<_>>());
    let trace_page = json!({
        "rows": page.traces.len(), "stored_spans_read_by_the_call": read[0] - before[0], "summaries_read_by_the_call": read[1] - before[1],
        "now_the_summaries_in_the_traces_index": unpacked(&ts, &summaries, &[16_384]),
        "before_the_spans_that_give_the_previews_in_the_span_index": unpacked(&spans, &sources, &sizes),
    });

    // 3. A page of sessions: the input of the first trace and the output of the last trace of each.
    let before = reads();
    let page = st.find_sessions(&SessionQuery { limit: 50, ..Default::default() }).unwrap();
    let read = reads();
    let mut ends: Vec<(String, usize)> = Vec::new();
    for s in &page.sessions {
        if s.first_trace_id == s.last_trace_id {
            ends.push((s.first_trace_id.clone(), 2));
        } else {
            ends.extend([(s.first_trace_id.clone(), 0), (s.last_trace_id.clone(), 1)]);
        }
    }
    let (summaries, sources) = of_traces(&ends);
    let session_page = json!({
        "rows": page.sessions.len(), "stored_spans_read_by_the_call": read[0] - before[0], "summaries_read_by_the_call": read[1] - before[1],
        "now_the_summaries_in_the_traces_index": unpacked(&ts, &summaries, &[16_384]),
        "before_the_spans_that_give_the_previews_in_the_span_index": unpacked(&spans, &sources, &sizes),
    });
    out(&json!({
        "what": "What a page of 50 rows with previews of 200 characters reads (crates/core/src/disk.rs, test `page`, ANU-71). No times. `stored_spans_read_by_the_call` and `summaries_read_by_the_call`: counted in the store call (testing::PREVIEW_READS). `blocks_unpacked` and `bytes_unpacked`: the doc store blocks that hold the documents of the page, each once, and their bytes before compression, by Tantivy's block rule on the live documents of this store with each block size (the store as a load with that size writes it, but for the blocks at the ends of merged segments); what the page unpacks when no block is in the cache. A trace page and a session page read summaries now (the traces index: blocks of 16,384 bytes whatever the span index has); before ANU-71 they read at least the stored span that gives each preview.",
        "store": dir, "word": word, "preview_chars": n,
        "span_page": span_page, "trace_page": trace_page, "session_page": session_page,
    }));
}

/// `DISK_STORE=<a COPY of a store>`: merges all segments of each index into one. CHANGES the store, and is not
/// how the engine merges (no size limit): only to see what one segment does to the size. Run `parts` after it.
#[test]
#[ignore]
fn merge_one() {
    let dir = env("DISK_STORE");
    // It writes: one writer at a time, as the bench's `merge_to_one` (`internals::open_index` asks the door).
    let _lock = crate::store::WriterLock::acquire(Path::new(&dir)).unwrap();
    let live = crate::door::live(Path::new(&dir)).unwrap();
    for path in [live.clone(), live.join("traces")] {
        let index = crate::internals::open_index(&path).unwrap();
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20).unwrap();
        w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        let ids = index.searchable_segment_ids().unwrap();
        if ids.len() > 1 {
            w.merge(&ids).wait().unwrap();
        }
        w.garbage_collect_files().wait().unwrap();
        w.wait_merging_threads().unwrap();
        println!("{{\"index\": {:?}, \"segments_before\": {}, \"segments_after\": {}}}", path.display().to_string(), ids.len(), index.searchable_segment_ids().unwrap().len());
    }
}

/// `DISK_STORE=<store> DISK_WORK=<new folder> [DISK_OUT=<file>]`: what the word positions and the word counts cost
/// in the index. The `input` and `output` of every span go into three small Tantivy indexes in `DISK_WORK`, with
/// the store's tokenizer: words only, words with their count per span, and words with counts and positions (what
/// the store has). Each index is merged into one segment, so compare the three with each other, and with a store
/// after `merge_one`. Delete `DISK_WORK` after it.
#[test]
#[ignore]
fn reindex() {
    use tantivy::schema::{IndexRecordOption, Schema, TextFieldIndexing, TextOptions};
    let (dir, st) = open();
    let work = env("DISK_WORK");
    let s = st.searcher();
    let kinds = [("words", IndexRecordOption::Basic), ("words_and_counts", IndexRecordOption::WithFreqs), ("words_counts_and_positions", IndexRecordOption::WithFreqsAndPositions)];
    let rows: Vec<(String, Value)> = std::thread::scope(|scope| {
        let threads: Vec<_> = kinds
            .iter()
            .map(|(name, option)| {
                let (s, st, work) = (&s, &st, &work);
                scope.spawn(move || {
                    let mut b = Schema::builder();
                    let text = TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer(crate::tokenizer::NAME).set_fieldnorms(false).set_index_option(*option));
                    let (input, output) = (b.add_text_field(f::INPUT, text.clone()), b.add_text_field(f::OUTPUT, text));
                    let path = Path::new(work).join(name);
                    std::fs::create_dir_all(&path).unwrap();
                    let index = tantivy::Index::create_in_dir(&path, b.build()).unwrap();
                    index.tokenizers().register(crate::tokenizer::NAME, crate::tokenizer::analyzer());
                    let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 512 << 20).unwrap();
                    w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
                    for seg in s.segment_readers() {
                        let store = seg.get_store_reader(2).unwrap();
                        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                            let d: TantivyDocument = store.get(doc).unwrap();
                            let mut n = TantivyDocument::default();
                            for (field, v) in d.iter_fields_and_values() {
                                match v.as_str() {
                                    Some(t) if field == st.fields.input => n.add_text(input, t),
                                    Some(t) if field == st.fields.output => n.add_text(output, t),
                                    _ => {}
                                }
                            }
                            w.add_document(n).unwrap();
                        }
                    }
                    w.commit().unwrap();
                    let ids = index.searchable_segment_ids().unwrap();
                    if ids.len() > 1 {
                        w.merge(&ids).wait().unwrap();
                    }
                    w.garbage_collect_files().wait().unwrap();
                    w.wait_merging_threads().unwrap();
                    (name.to_string(), json!(files(&path)))
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    out(&json!({
        "what": "The `input` and `output` of every span of a store, indexed again into one segment with three index options (crates/core/src/disk.rs, test `reindex`). No times. Bytes by kind of file: idx = span lists, pos = positions, term = word lists. Nothing is stored (`store` holds only empty documents).",
        "store": dir, "spans": st.span_count(),
        "index_options": rows.into_iter().collect::<Map<String, Value>>(),
    }));
}

/// `DISK_DATA=<spans.ndjson> DISK_WORK=<new folder> [DISK_OUT=<file>]`: the spans of a data set in one Tantivy index
/// with the doc mapping of our Quickwit harness (`bench/quickwit/index.yaml`), built with this crate's Tantivy 0.27
/// (F71). It is NOT Quickwit: Quickwit 0.9.3 builds Tantivy with its `quickwit` feature (word lists as sstable; here
/// FST) and adds a split footer and a hot cache. The settings, read in Quickwit's source at v0.9.3: the tokenizer
/// `default` is SimpleTokenizer + RemoveLongFilter(255) + LowerCaser (quickwit-query tokenizers/mod.rs); a text field
/// is stored, `record: basic` unless set, no fieldnorms (doc_mapper/field_mapping_entry.rs); numbers and dates
/// `set_indexed()` (no fieldnorms), stored, a date with the precision of its column (doc_mapper/mapping_tree.rs);
/// `_field_presence` is a u64 field with `INDEXED` (so with fieldnorms) and one term for each field that is indexed
/// and not fast and that the span has (doc_mapper_impl.rs, field_presence.rs); the doc store is zstd level 8 in
/// blocks of 1,000,000 bytes (quickwit-config index_config/mod.rs). Merged into one segment, as the one split of the
/// Quickwit run on `small` (`results/quickwit-default-small.json`). `DISK_TOKENIZER=magpie`: `input`, `output` and `error`
/// with this store's analyzer (`tokenizer::analyzer`) in place of Quickwit's `default`. Delete DISK_WORK after it.
#[test]
#[ignore]
fn rival() {
    use tantivy::schema::{DateOptions, DateTimePrecision, IndexRecordOption as R, NumericOptions, Schema, TextFieldIndexing, TextOptions, INDEXED};
    use tantivy::tokenizer::{LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer};
    let (data, work) = (env("DISK_DATA"), env("DISK_WORK"));
    let mut b = Schema::builder();
    let presence = b.add_u64_field("_field_presence", INDEXED);
    let indexing = |tokenizer: &str, record| TextFieldIndexing::default().set_tokenizer(tokenizer).set_fieldnorms(false).set_index_option(record);
    let raw = TextOptions::default().set_indexing_options(indexing("raw", R::Basic)).set_stored();
    let text = |record| TextOptions::default().set_indexing_options(indexing("default", record)).set_stored();
    // (key in the data, field, has a term in `_field_presence`: indexed and not fast)
    let mut texts = Vec::new();
    for (key, opts, presence) in [
        ("traceId", raw.clone().set_fast("raw"), false),
        ("spanId", raw.clone().set_fast("raw"), false),
        ("parentSpanId", raw.clone(), true),
        ("userId", raw.clone().set_fast("raw"), false),
        ("spanType", raw.clone().set_fast("raw"), false),
        ("model", raw.clone().set_fast("raw"), false),
        ("name", raw.clone(), true),
        ("error", text(R::Basic), true),
        ("input", text(R::WithFreqsAndPositions), true),
        ("output", text(R::WithFreqsAndPositions), true),
    ] {
        texts.push((key, b.add_text_field(key, opts), presence));
    }
    let date = DateOptions::default().set_indexed().set_stored().set_precision(DateTimePrecision::Milliseconds);
    let (started, ended) = (b.add_date_field("startedAt", date.clone().set_fast()), b.add_date_field("endedAt", date));
    let tokens = NumericOptions::default().set_indexed().set_stored().set_fast();
    let (input_tokens, output_tokens) = (b.add_u64_field("inputTokens", tokens.clone()), b.add_u64_field("outputTokens", tokens));
    std::fs::create_dir_all(&work).unwrap();
    let mut index = tantivy::Index::create_in_dir(&work, b.build()).unwrap();
    // DISK_TOKENIZER=magpie: the text fields with this store's analyzer instead (the cost of the tokenizer alone).
    let ours = std::env::var("DISK_TOKENIZER").is_ok_and(|t| t == "magpie");
    let quickwit = TextAnalyzer::builder(SimpleTokenizer::default()).filter(RemoveLongFilter::limit(255)).filter(LowerCaser).build();
    index.tokenizers().register("default", if ours { crate::tokenizer::analyzer() } else { quickwit });
    index.settings_mut().docstore_compression = Compressor::Zstd(ZstdCompressor { compression_level: Some(8) });
    index.settings_mut().docstore_blocksize = 1_000_000;
    // One thread: the spans stay in the order of the file in one run of segments (two threads take every other
    // batch, and a trace is then cut over two segments: its repeats are no longer in one block). One process of
    // Quickwit's indexer reads its file in order.
    let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 1 << 30).unwrap();
    w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
    let mut r = io::BufReader::with_capacity(8 << 20, std::fs::File::open(&data).unwrap());
    let (mut line, mut spans) = (String::new(), 0u64);
    while r.read_line(&mut line).unwrap() > 0 {
        let v: Value = serde_json::from_str(&line).unwrap();
        let mut d = TantivyDocument::default();
        for (i, (key, field, has_presence)) in texts.iter().enumerate() {
            if let Some(t) = v[*key].as_str() {
                d.add_text(*field, t);
                if *has_presence {
                    d.add_u64(presence, i as u64);
                }
            }
        }
        d.add_date(started, tantivy::DateTime::from_timestamp_millis(v["startedAt"].as_i64().unwrap()));
        if let Some(t) = v["endedAt"].as_i64() {
            d.add_date(ended, tantivy::DateTime::from_timestamp_millis(t));
            d.add_u64(presence, 100);
        }
        d.add_u64(input_tokens, v["inputTokens"].as_u64().unwrap_or(0));
        d.add_u64(output_tokens, v["outputTokens"].as_u64().unwrap_or(0));
        w.add_document(d).unwrap();
        spans += 1;
        line.clear();
    }
    w.commit().unwrap();
    let ids = index.searchable_segment_ids().unwrap();
    if ids.len() > 1 {
        w.merge(&ids).wait().unwrap();
    }
    w.garbage_collect_files().wait().unwrap();
    w.wait_merging_threads().unwrap();
    let searcher = index.reader().unwrap().searcher();
    let by_file = files(Path::new(&work));
    out(&json!({
        "what": "The spans of a data set in one Tantivy 0.27 index with the doc mapping of bench/quickwit/index.yaml and Quickwit 0.9.3's settings (crates/core/src/disk.rs, test `rival`, F71). Not Quickwit: word lists are FST here, sstable in Quickwit; no split footer or hot cache. No times.",
        "data": data, "spans": spans, "segments_merged": ids.len(), "tokenizer": if ours { "magpie" } else { "quickwit default" },
        "disk_bytes": by_file.values().sum::<u64>(), "files": by_file,
        "tantivy": usage(&searcher),
    }));
}

/// `DISK_STORE=<store> DISK_CONTROL=<store> [DISK_OUT=<file>]`: the export of a store and the export of its control
/// store (the same spans with `Options::pieces` off) hold the same lines (ANU-72 change 3b-2: every text reads back
/// whole). Each line is known by a hash and its length; the lists are sorted (copies with one start come in no
/// promised order, D144). Counts and the verdict only: no text.
#[test]
#[ignore]
fn same_export() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let lines = |dir: &str| -> Vec<(u64, usize)> {
        let st = Store::open(dir, Options { read_only: true, ..Default::default() }).unwrap();
        let mut out = Vec::new();
        for chunk in st.export(&crate::ExportQuery::default()).unwrap() {
            for line in chunk.unwrap().lines() {
                let mut h = DefaultHasher::new(); // fixed keys: the same in both lists
                line.hash(&mut h);
                out.push((h.finish(), line.len()));
            }
        }
        out.sort_unstable();
        out
    };
    let (a, b) = (lines(&env("DISK_STORE")), lines(&env("DISK_CONTROL")));
    let same = a == b;
    let differ = a.iter().zip(&b).filter(|(x, y)| x != y).count() + a.len().abs_diff(b.len());
    out(&json!({
        "what": "The export of a store with pieces and of its control store with none: the same lines (crates/core/src/disk.rs, test `same_export`). Lines compared by a hash and their length, sorted. No text.",
        "lines": [a.len(), b.len()], "bytes": [a.iter().map(|x| x.1 as u64).sum::<u64>(), b.iter().map(|x| x.1 as u64).sum::<u64>()],
        "same": same, "places_that_differ": differ,
    }));
    assert!(same, "the exports differ in {differ} places");
}
