//! F71: a copy of `disk::rival` (crates/core/src/disk.rs) and its helpers `files`, `per_field`, `usage`, built with
//! Tantivy's `quickwit` feature (word lists as sstable). Keep the mapping the same as `disk::rival`.
//! DISK_DATA=<spans.ndjson> DISK_WORK=<new folder> DISK_OUT=<file> cargo run --release
use std::collections::BTreeMap;
use std::io::{self, BufRead};
use std::path::Path;

use serde_json::{json, Value};
use tantivy::space_usage::PerFieldSpaceUsage;
use tantivy::store::{Compressor, ZstdCompressor};
use tantivy::{Searcher, TantivyDocument};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn out(v: &Value) {
    let text = serde_json::to_string_pretty(v).unwrap();
    println!("{text}");
    std::fs::write(env("DISK_OUT"), text + "\n").unwrap();
}

fn main() {
    rival();
}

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
    index.tokenizers().register("default", TextAnalyzer::builder(SimpleTokenizer::default()).filter(RemoveLongFilter::limit(255)).filter(LowerCaser).build());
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
        "what": "SSTABLE word lists (Tantivy feature `quickwit`, results/disk-nonrepeat/sstable-rival). The spans of a data set in one Tantivy 0.27 index with the doc mapping of bench/quickwit/index.yaml and Quickwit 0.9.3's settings (crates/core/src/disk.rs, test `rival`, F71). Not Quickwit: word lists are sstable here, as in Quickwit; no split footer or hot cache. No times.",
        "data": data, "spans": spans, "segments_merged": ids.len(),
        "disk_bytes": by_file.values().sum::<u64>(), "files": by_file,
        "tantivy": usage(&searcher),
    }));
}
