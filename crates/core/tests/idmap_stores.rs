//! The id maps of whole stores (disk step I, part 1): a store made by this test, and the real data sets.
//!
//! A store of today has the word lists of `trace_id`, `span_id` and `tr_id`. This test builds the id map of every
//! segment of both indexes from the segment's column file, and compares every id and every list of documents with
//! the word list. It also shows that `tr_id` holds nothing that the map cannot give: the documents of a `tr_id` term
//! are the documents of that trace id whose `doc_type` is 1 (a trace summary).
//!
//! The real data sets are not in the repo. Their test is ignored without a path:
//!
//! ```sh
//! MAGPIE_IDMAP_DATA=<folder with spans.ndjson> MAGPIE_IDMAP_NAME=small MAGPIE_IDMAP_OUT=results/disk-i/equal-small.json \
//!   cargo test --release -p magpiedb --test idmap_stores real -- --ignored --nocapture
//! ```
//!
//! The result file holds counts, sizes and hashes only: no id and no text of a data set.

#[allow(dead_code)]
#[path = "../src/idmap_build.rs"]
mod idmap_build;
#[allow(dead_code)]
#[path = "../src/idmap_format.rs"]
mod idmap_format;
mod idmap_support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::path::Path;

use idmap_build::MIN_BUDGET;
use idmap_format::{IdMap, Mem, Sha256, MODE_DUPLICATE, MODE_EMPTY, MODE_UNIQUE};
use idmap_support::{compare, fields_of, hex, lookup, map_of_segment, Rng, Scratch};
use magpiedb::{DeleteTraces, Durability, Options, Score, Span, Store};
use tantivy::schema::IndexRecordOption;
use tantivy::{DocSet, Index, SegmentReader, TERMINATED};

const DOC_TRACE: u64 = 1;

/// The segments of one index of a store that no writer has open, read with Tantivy alone. No searcher: a searcher
/// takes a lock file in the folder, and this test changes no byte of a store.
fn segments(dir: &Path) -> (Index, Vec<SegmentReader>) {
    let index = Index::open_in_dir(dir).unwrap();
    let readers = index.searchable_segments().unwrap().iter().map(|segment| SegmentReader::open(segment).unwrap()).collect();
    (index, readers)
}

#[derive(Default)]
struct FieldTotal {
    keys: u64,
    pairs: u64,
    longest: u32,
    long_lists: u64,
    modes: BTreeMap<u32, u64>,
    /// The bytes of the map's streams of this field, with the checksums of their pages.
    map_bytes: u64,
    digest: Sha256,
}

#[derive(Default)]
struct IndexTotal {
    segments: u64,
    docs: u64,
    deleted: u64,
    /// All bytes of the map files: headers, descriptors, streams, trailers.
    map_bytes: u64,
    spill_files: u64,
    fields: BTreeMap<String, FieldTotal>,
    /// `tr_id`: its terms and their documents, all found again as trace ids of type 1.
    tr_keys: u64,
    tr_docs: u64,
}

/// `tr_id` against the map of `trace_id` and the `doc_type` column, in one segment of the traces index.
fn summaries_are_trace_ids_of_type_one<T: AsRef<[u8]>>(reader: &SegmentReader, trace_field: u32, map: &IdMap<Mem<T>>) -> Result<(u64, u64), String> {
    let tr_id = reader.schema().get_field("tr_id").unwrap();
    let inverted = reader.inverted_index(tr_id).unwrap();
    let doc_type = reader.fast_fields().u64("doc_type").unwrap();
    let Some(column) = reader.fast_fields().str("trace_id").unwrap() else {
        let n = inverted.terms().num_terms();
        return if n == 0 { Ok((0, 0)) } else { Err(format!("{n} tr_id terms in a segment with no trace id column")) };
    };
    let mapped = map.field(trace_field).unwrap();
    // 1. Each `tr_id` term: its documents are the documents of that trace id with type 1, in the same order.
    let (mut keys, mut docs) = (0u64, 0u64);
    let mut terms = inverted.terms().stream().unwrap();
    while terms.advance() {
        let Some(ord) = column.dictionary().term_ord(terms.key()).unwrap() else {
            return Err(format!("tr_id term {keys} is no trace id of the column"));
        };
        let mut list = mapped.list(ord).unwrap();
        let mut of_type_one = Vec::new();
        while let Some(doc) = list.next().unwrap() {
            if doc_type.first(doc) == Some(DOC_TRACE) {
                of_type_one.push(doc);
            }
        }
        let mut postings = inverted.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic).unwrap();
        let mut native = Vec::new();
        let mut doc = postings.doc();
        while doc != TERMINATED {
            native.push(doc);
            doc = postings.advance();
        }
        if native != of_type_one {
            return Err(format!("tr_id term {keys}: {} documents in its word list, {} trace ids of type 1 in the map", native.len(), of_type_one.len()));
        }
        keys += 1;
        docs += native.len() as u64;
    }
    // 2. No summary is missing from `tr_id`: every document of type 1 with a trace id was counted in 1.
    let mut type_one = 0u64;
    for ord in 0..mapped.num_terms() {
        let mut list = mapped.list(ord).unwrap();
        while let Some(doc) = list.next().unwrap() {
            type_one += u64::from(doc_type.first(doc) == Some(DOC_TRACE));
        }
    }
    if type_one != docs {
        return Err(format!("{type_one} documents of type 1 have a trace id, tr_id finds {docs}"));
    }
    Ok((keys, docs))
}

/// Every segment of one index: the map from the column file, the whole check, the comparison with the word lists.
/// `budgets`: the map is built once with each, and the bytes must be the same.
fn check_index(dir: &Path, traces: bool, budgets: &[usize], scratch: &Scratch) -> IndexTotal {
    let (index, readers) = segments(dir);
    let fields = fields_of(&index.schema(), &["trace_id", "span_id"]);
    let mut total = IndexTotal::default();
    for reader in &readers {
        let (bytes, summary) = map_of_segment(reader, &fields, &scratch.options(budgets[0]));
        total.spill_files += summary.spill_files;
        for budget in &budgets[1..] {
            let (again, summary) = map_of_segment(reader, &fields, &scratch.options(*budget));
            assert!(again == bytes, "{}: a budget of {budget} bytes gives other bytes", dir.display());
            total.spill_files += summary.spill_files;
        }
        let map = IdMap::open(Mem(&bytes)).unwrap();
        map.verify().unwrap();
        map.expect(reader.max_doc(), &fields.iter().map(|(id, _)| *id).collect::<Vec<_>>()).unwrap();
        total.segments += 1;
        total.docs += u64::from(reader.max_doc());
        total.deleted += u64::from(reader.num_deleted_docs());
        total.map_bytes += bytes.len() as u64;
        for ((id, name), d) in fields.iter().zip(&summary.fields) {
            let equal = compare(reader, name, *id, &map).unwrap_or_else(|e| panic!("{}: segment {}: {e}", dir.display(), reader.segment_id().short_uuid_string()));
            let t = total.fields.entry(name.clone()).or_default();
            t.keys += equal.keys;
            t.pairs += equal.pairs;
            t.longest = t.longest.max(equal.longest);
            t.long_lists += equal.long_lists;
            *t.modes.entry(equal.mode).or_default() += 1;
            t.map_bytes += [d.a.len, d.b.len, d.c.len].iter().map(|len| idmap_format::physical_len(*len).unwrap()).sum::<u64>();
            t.digest.update(&equal.digest);
        }
        if traces {
            let (keys, docs) = summaries_are_trace_ids_of_type_one(reader, fields[0].0, &map).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            total.tr_keys += keys;
            total.tr_docs += docs;
        }
    }
    total
}

fn json_of(total: IndexTotal) -> serde_json::Value {
    let fields: serde_json::Map<String, serde_json::Value> = total
        .fields
        .into_iter()
        .map(|(name, t)| {
            let mode = |m: u32| t.modes.get(&m).copied().unwrap_or(0);
            let value = serde_json::json!({
                "ids_equal": t.keys, "pairs_equal": t.pairs, "longest_list": t.longest, "lists_with_a_table": t.long_lists,
                "segments_empty": mode(MODE_EMPTY), "segments_unique": mode(MODE_UNIQUE), "segments_lists": mode(MODE_DUPLICATE),
                "map_stream_bytes": t.map_bytes, "sha256_of_the_word_lists": hex(&t.digest.finish()),
            });
            (name, value)
        })
        .collect();
    serde_json::json!({
        "segments": total.segments, "documents": total.docs, "deleted_documents": total.deleted, "map_file_bytes": total.map_bytes,
        "scratch_files_of_the_small_budget": total.spill_files, "fields": fields, "tr_id_terms_equal": total.tr_keys, "tr_id_documents_equal": total.tr_docs,
    })
}

fn span(trace: &str, id: &str, at: i64) -> Span {
    let mut s = Span::new(trace, id, "tool_call", at);
    s.user_id = Some(format!("user-{}", at % 3));
    s.session_id = Some(format!("session-{}", at % 4));
    s.input = format!("question {at}");
    s.output = format!("answer {at}");
    s.ended_at = Some(at + 7);
    s
}

#[test]
fn maps_of_a_generated_store_equal_its_word_lists() -> magpiedb::Result<()> {
    let scratch = Scratch::new("store");
    let dir = scratch.path().join("store");
    let mut rng = Rng(77);
    let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() })?;
    // Trace ids and span ids of many forms. A span id is used in two traces; a trace id is used as a span id.
    let forms = ["plain", "UPPER", "caf\u{e9}", "\u{4e2d}\u{6587}", "\u{1f600}\u{200d}\u{1f680}", "a b\tc", "quote\"back\\slash", "e\u{301}", "\u{5d0}\u{627}", "0000", "00000"];
    let trace_ids: Vec<String> = (0..80).map(|i| format!("{}-{}", forms[i % forms.len()], hex(&rng.bytes(1 + i % 16)))).collect();
    let mut at = 1_700_000_000_000i64;
    let mut expect: BTreeMap<String, BTreeSet<String>> = BTreeMap::new(); // trace id -> its span ids
    let mut scored = BTreeSet::new();
    for round in 0..4 {
        for (i, trace) in trace_ids.iter().enumerate() {
            if (i + round) % 3 == 0 && round > 0 {
                continue; // not every trace gets spans in every commit
            }
            let mut batch = Vec::new();
            for n in 0..1 + (i + round) % 6 {
                at += 13;
                let id = match n {
                    0 => "shared-span-id".to_string(),
                    1 => trace_ids[(i + 1) % trace_ids.len()].clone(),
                    _ => format!("{}-{round}-{n}-{}", forms[(i + n) % forms.len()], hex(&rng.bytes(4))),
                };
                expect.entry(trace.clone()).or_default().insert(id.clone());
                batch.push(span(trace, &id, at));
            }
            if i % 9 == 0 {
                store.write(batch.clone())?; // copies: the same (trace, span) twice
            }
            if i % 2 == 0 {
                store.upsert(batch)?; // replaces the version of an earlier commit: a delete by (trace, span)
            } else {
                store.write(batch)?;
            }
            if i % 5 == round {
                let mut on_span = Score::new(trace, "quality", 0.5, at);
                on_span.span_id = Some("shared-span-id".into());
                store.write_scores([Score::new(trace, "helpful", 1.0, at), on_span])?;
                scored.insert(trace.clone());
            }
        }
        // Scores on a trace that has no span, and on a session.
        let mut on_session = Score::new("", "csat", 4.0, at);
        on_session.session_id = Some(format!("session-{round}"));
        store.write_scores([Score::new(format!("only-scores-{round}"), "helpful", 0.0, at), on_session])?;
        store.commit()?;
    }
    // A long trace: its list of documents has a table.
    let long: Vec<Span> = (0..700).map(|n| span("long-trace", &format!("long-{n:04}"), at + n)).collect();
    expect.insert("long-trace".into(), long.iter().map(|s| s.span_id.clone()).collect());
    store.write(long)?;
    store.commit()?;
    // Deletes in the last commit: the deleted documents are still in their segments.
    let gone: Vec<String> = trace_ids.iter().step_by(7).cloned().chain(["only-scores-1".to_string()]).collect();
    let report = store.delete_traces(&DeleteTraces::TraceIds(gone.clone()))?;
    assert!(report.traces_deleted >= 11 && report.scores_deleted >= 1, "{report:?}");
    for trace in &gone {
        expect.remove(trace);
    }
    let dead: u32 = store.segments()?.iter().map(|s| s.deleted_docs).sum();
    assert!(dead > 30, "{dead} deleted documents are in the segments");
    store.close()?;

    // Every id and every list, in both indexes, with two budgets.
    let spans = check_index(&dir, false, &[8 << 20, MIN_BUDGET], &scratch);
    let traces = check_index(&dir.join("traces"), true, &[8 << 20, MIN_BUDGET], &scratch);
    assert!(spans.deleted > 30 && traces.deleted > 10, "deleted documents: {} of spans, {} of the traces index", spans.deleted, traces.deleted);
    let (t, s) = (&spans.fields["trace_id"], &spans.fields["span_id"]);
    assert!(t.keys >= 80 && s.keys > 500 && t.pairs == s.pairs && t.pairs > 1_500, "spans: {} trace ids, {} span ids, {} and {} pairs", t.keys, s.keys, t.pairs, s.pairs);
    assert!(t.long_lists >= 1 && t.longest >= 700, "the long trace has a table");
    assert!(s.modes.get(&MODE_DUPLICATE).is_some_and(|n| *n >= 1), "a span id in two traces: lists of span ids");
    // The traces index: trace ids of summaries and scores; no document has a `span_id` there, so no column.
    let (t, s) = (&traces.fields["trace_id"], &traces.fields["span_id"]);
    assert!(t.keys >= 80 && s.keys == 0 && s.modes.keys().eq([&MODE_EMPTY]), "traces index: {} trace ids, span id modes {:?}", t.keys, s.modes);
    assert!(traces.tr_keys >= 80 && traces.tr_docs >= traces.tr_keys, "{} tr_id terms, {} documents", traces.tr_keys, traces.tr_docs);
    assert!(t.pairs > traces.tr_docs, "the trace id finds scores too: {} documents, {} of them summaries", t.pairs, traces.tr_docs);

    // The alive documents of each trace, through the maps, against the store's own answer.
    let store = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
    let (index, readers) = segments(&dir);
    let fields = fields_of(&index.schema(), &["trace_id", "span_id"]);
    let maps: Vec<Vec<u8>> = readers.iter().map(|reader| map_of_segment(reader, &fields, &scratch.options(8 << 20)).0).collect();
    let maps: Vec<IdMap<Mem<&Vec<u8>>>> = maps.iter().map(|bytes| IdMap::open(Mem(bytes)).unwrap()).collect();
    let alive = |name: &str, id: u32, key: &str| -> usize { readers.iter().zip(&maps).map(|(reader, map)| lookup(reader, name, id, map, key.as_bytes()).len()).sum() };
    for trace in trace_ids.iter().chain(&gone).chain(&["long-trace".to_string(), "no such trace".to_string()]) {
        let got = store.get_trace(trace)?;
        assert_eq!(alive("trace_id", fields[0].0, trace), got.len(), "the alive spans of trace {trace:?}");
        let ids: BTreeSet<String> = got.iter().map(|s| s.span_id.clone()).collect();
        assert_eq!(ids, expect.get(trace).cloned().unwrap_or_default(), "the span ids of trace {trace:?}");
    }
    // A span id that many traces have, some of them twice (`write` twice): every alive document of it.
    let mut want = 0;
    for trace in expect.keys() {
        want += store.get_trace(trace)?.iter().filter(|s| s.span_id == "shared-span-id").count();
    }
    assert!(want > expect.len() / 2, "{want} documents with the shared span id");
    assert_eq!(alive("span_id", fields[1].0, "shared-span-id"), want);
    Ok(())
}

/// One line of `spans.ndjson` of a data set of the bench (`bench/magpie/src/main.rs`, `In`).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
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

/// Loads a data set as the bench does (batches of 1,000 spans, a commit every 64 MiB of lines), then compares.
#[test]
#[ignore = "needs a real data set: MAGPIE_IDMAP_DATA"]
fn maps_of_a_real_store_equal_its_word_lists() -> magpiedb::Result<()> {
    let data = std::path::PathBuf::from(std::env::var("MAGPIE_IDMAP_DATA").expect("MAGPIE_IDMAP_DATA: the folder of a data set"));
    let name = std::env::var("MAGPIE_IDMAP_NAME").expect("MAGPIE_IDMAP_NAME: the name of the data set");
    let scratch = Scratch::new("real");
    let dir = scratch.path().join("store");
    let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let file = std::fs::File::open(data.join("spans.ndjson"))?;
    let mut input_sha = Sha256::new();
    let (mut spans, mut commits, mut waiting) = (0u64, 0u64, 0u64);
    let mut batch = Vec::with_capacity(1000);
    for line in std::io::BufReader::with_capacity(8 << 20, file).lines() {
        let line = line?;
        input_sha.update(line.as_bytes());
        input_sha.update(b"\n");
        waiting += line.len() as u64 + 1;
        let l: Line = serde_json::from_str(&line).expect("a span line");
        let mut s = Span::new(l.trace_id, l.span_id, l.span_type, l.started_at);
        (s.parent_span_id, s.name, s.model, s.user_id, s.input, s.output) = (l.parent_span_id, l.name, l.model, Some(l.user_id), l.input, l.output);
        (s.ended_at, s.input_tokens, s.output_tokens, s.error) = (Some(l.ended_at), l.input_tokens, l.output_tokens, l.error);
        batch.push(s);
        if batch.len() == 1000 {
            spans += store.write(std::mem::take(&mut batch))? as u64;
            if waiting >= 64 << 20 {
                store.commit()?;
                (commits, waiting) = (commits + 1, 0);
            }
        }
    }
    spans += store.write(batch)? as u64;
    store.commit()?;
    assert_eq!(store.span_count(), spans);
    let traces = store.trace_count();
    store.close()?;

    // The default budget (no scratch file for these segments) and 1 MiB (scratch files): the same bytes.
    let budgets = [idmap_build::DEFAULT_BUDGET, 1 << 20];
    let span_index = check_index(&dir, false, &budgets, &scratch);
    let traces_index = check_index(&dir.join("traces"), true, &budgets, &scratch);
    // The lists hold deleted documents too: a `write` deletes no span; a trace whose spans came in two commits has
    // an old summary that is deleted and can still be in its segment.
    assert_eq!(span_index.fields["trace_id"].pairs, spans + span_index.deleted, "every span is in the list of its trace id");
    assert_eq!(span_index.fields["span_id"].pairs, spans + span_index.deleted, "every span is in the list of its span id");
    assert!(traces_index.tr_docs >= traces && traces_index.tr_docs <= traces + traces_index.deleted, "{} summaries for {traces} traces", traces_index.tr_docs);
    let result = serde_json::json!({
        "data_set": name, "spans": spans, "traces": traces, "commits": commits + 1,
        "sha256_of_spans_ndjson": hex(&input_sha.finish()),
        "what": "every id and every list of documents of the id maps, made from the column file of each segment, against the word list of the field (deleted documents too); tr_id against the trace ids of type 1",
        "budgets_bytes": budgets, "span_index": json_of(span_index), "traces_index": json_of(traces_index), "equal": true,
    });
    println!("{result}");
    if let Ok(out) = std::env::var("MAGPIE_IDMAP_OUT") {
        std::fs::write(out, format!("{}\n", serde_json::to_string_pretty(&result).unwrap()))?;
    }
    Ok(())
}
