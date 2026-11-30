//! Where the bytes of a store go, and what other doc store settings would make of them (ANU-69).
//!
//! Four ignored tests that measure a store that is already on disk. They print bytes and counts, never times.
//!
//! ```sh
//! DISK_STORE=<store> [DISK_DATA=<spans.ndjson>] [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::parts -- --ignored --nocapture
//! DISK_STORE=<store> DISK_TRIES=3:16384,9:262144 [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::recompress -- --ignored --nocapture
//! DISK_STORE=<a COPY of a store> cargo test --release -p magpiedb --lib disk::merge_one -- --ignored --nocapture
//! DISK_STORE=<store> DISK_WORK=<new folder> [DISK_OUT=<file>] cargo test --release -p magpiedb --lib disk::reindex -- --ignored --nocapture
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

/// The stored documents of one index before compression: bytes of each stored field's values, and of the
/// documents as the doc store holds them (values plus field numbers and lengths).
fn stored(s: &Searcher) -> Value {
    let schema = s.schema();
    let mut by: BTreeMap<String, u64> = BTreeMap::new();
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
            }
        }
    }
    json!({"docs": docs, "doc_bytes": doc_bytes, "value_bytes_by_field": by})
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
        "what": "Bytes of a magpie store by part (crates/core/src/disk.rs, test `parts`). No times. `files`: sizes of the files, by the end of the file name. `tantivy`: Searcher::space_usage of each index, per kind of data and per field, summed over the segments. `stored_before_compression`: the stored documents as the doc store holds them before compression.",
        "store": dir, "disk_bytes": disk, "raw": raw,
        "disk_per_raw": raw.as_ref().map(|r| disk as f64 / r["file_bytes"].as_u64().unwrap() as f64),
        "files": by_file,
        "tantivy": {"spans": usage(&spans), "traces": usage(&traces)},
        "stored_before_compression": {"spans": stored(&spans), "traces": stored(&traces)},
        "text_fields": text_counts(&st),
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
