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
            positions += inv.total_num_tokens();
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
    let by_file = json!({"spans": files(Path::new(&dir)), "traces": files(&Path::new(&dir).join("traces"))});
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
    let files_now = [files(Path::new(&dir)), files(&Path::new(&dir).join("traces"))];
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
    for path in [Path::new(&dir).to_path_buf(), Path::new(&dir).join("traces")] {
        let index = tantivy::Index::open_in_dir(&path).unwrap();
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
