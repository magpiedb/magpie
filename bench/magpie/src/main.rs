// magpiedb harness for bench/SPEC.md. Uses ONLY the public magpiedb API.
//   magpie-bench ingest <data_dir> <store_dir> <variant>
//   magpie-bench query  <data_dir> <store_dir> <variant> <profile> <result.json>
//   magpie-bench live   <data_dir> <store_dir> <variant>   (M1.5 scenario: interleaved traces, start+end upserts, late scores;
//       MAGPIE_BENCH_REOPEN_AT=<n>: after n upserts the store commits, closes and opens again: a restart in the middle)
//   magpie-bench reimport <data_dir> <store_dir> <variant>   (every span upserted in time order, a reopen, then again:
//       the counts of the writer of a second import, docs/DESIGN-PIECES.md 4.3)
//   magpie-bench hours <store_dir>   (the trace hours of a store: with a piece, ending whole; one JSON line)
//   magpie-bench extra  <data_dir> <store_dir> <variant>   (after query: loads extra.ndjson, SPEC "Extra data")
//   magpie-bench query-extra <data_dir> <store_dir> <variant> <profile> <result.json>   (Q12..Q23, added to the result of query)
// variants: lz4 | zstd (Options default) | zstd-cluster (cluster_by_trace) | zstd-t4 (4 indexing threads)
//   | zstd<level>-b<block bytes> (doc store settings, for example zstd9-b262144)
//   magpie-bench repeats <spans.ndjson> <out.json> [full-history]   (how much of the text is a repeat: repeats.rs)
//   magpie-bench pieces <spans.ndjson> <work dir> <out.json> [options]   (the design of docs/DESIGN-PIECES.md measured: pieces.rs)
//       with `stay`: step 1d, a new piece stays in the span that brings it (pieces/stay.rs)
//   magpie-bench pieces-count <work dir> <out.json>   (the counted queries of `pieces` again, on indexes it kept)
//   magpie-bench pieces-time <work dir> <out.json>    (the queries of `pieces` with a clock: pieces/time.rs)
//   magpie-bench pieces-classes <spans.ndjson> <out.json>   (step 1f: the pointers and the seams by class, counts only: pieces/classes.rs)
//   magpie-bench pieces-words <work dir> <out.json>   (step 1f: one word and letters inside a word, with a clock: pieces/time.rs)
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use magpiedb::{
    AggregateQuery, Compression, Filter, GroupBy, GroupKey, GroupSort, GroupSortBy, Metric, NumRange, Options, Order, Percentile, ScoreAggregateQuery, ScoreFilter, ScoreGroupBy, Score, SessionFilter,
    SessionQuery,
    SearchQuery, Sort, Span, StrField, Store, Text, TraceFilter, TraceQuery, TraceRef, SESSION_PREVIEW_CHARS,
};
use serde::Deserialize;
use serde_json::{json, Value};

mod gate6;
mod pieces;
mod repeats;

const COMMIT_EVERY_BYTES: u64 = 64 << 20; // same as bench/tantivy
const BATCH: usize = 1000;
const RUNS: usize = 8;
/// The runs of each query: 8, or `MAGPIE_BENCH_RUNS` for a run that checks answers only (a store whose text queries
/// take minutes; never for a timed result: its times are then of fewer runs, and the result file says how many).
fn runs() -> usize {
    std::env::var("MAGPIE_BENCH_RUNS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(RUNS)
}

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

/// A span line of extra.ndjson: a base line plus the fields that the base data does not have.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InExtra {
    #[serde(flatten)]
    base: In,
    session_id: Option<String>,
    environment: Option<String>,
    cost: Option<f64>,
    #[serde(default)]
    tags: Vec<String>,
    attributes: Option<Value>,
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

/// The doc store settings of a variant: the compression and the block bytes. `zstd<level>-b<bytes>` names both.
fn doc_store(variant: &str) -> (Compression, usize) {
    // `lz4` and `zstd` keep the settings of the result files made with these names (zstd 3 and 16 KB blocks were
    // the default of the core until F50). The default of the core now is the variant `zstd9-b1048576`.
    match one_segment(variant).0 {
        "lz4" => (Compression::Lz4, 16_384),
        "zstd" | "zstd-cluster" | "zstd-t4" => (Compression::Zstd(3), 16_384),
        v => match v.strip_prefix("zstd").and_then(|v| v.split_once("-b")).map(|(l, b)| (l.parse(), b.parse())) {
            Some((Ok(level), Ok(bytes))) => (Compression::Zstd(level), bytes),
            _ => panic!("unknown variant {v}"),
        },
    }
}

/// A variant that ends with `-one` (`zstd19-b1048576-one`; F72, D212): after each load (`ingest`, `live`, `extra`) the
/// two indexes of the store are merged into one segment each, the way `disk::merge_one` made the stores of F71
/// ("one segment"): Tantivy's `merge` of every segment, with no merge rule. The rest of the name is the doc store. A
/// timing of what one segment costs and gives, NOT a rule that a store keeps while it is written: the next commit
/// of a writer adds segments again, and the store's merge rule (`merge.rs`) takes it from there.
fn one_segment(variant: &str) -> (&str, bool) {
    variant.strip_suffix("-one").map_or((variant, false), |v| (v, true))
}

/// The merge of `one_segment`, on a store that no writer has open (its writer lock is held for it). The payload of
/// the last commit stays: a merge keeps it (Tantivy 0.27 `segment_updater.rs`, `end_merge`). None for a variant
/// without `-one`.
fn merge_to_one(dir: &Path, variant: &str) -> magpiedb::Result<Option<Value>> {
    if !one_segment(variant).1 {
        return Ok(None);
    }
    let _lock = magpiedb::internals::writer_lock(dir)?;
    let t0 = Instant::now();
    let mut before = Vec::new();
    for path in [dir.to_path_buf(), dir.join("traces")] {
        let index = magpiedb::internals::open_index(&path)?;
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20)?;
        w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
        let ids = index.searchable_segment_ids()?;
        if ids.len() > 1 {
            w.merge(&ids).wait()?;
        }
        w.garbage_collect_files().wait()?;
        w.wait_merging_threads()?;
        before.push(ids.len());
    }
    Ok(Some(json!({"segments_before": {"spans": before[0], "traces": before[1]}, "merge_seconds": t0.elapsed().as_secs_f64()})))
}

/// MAGPIE_BENCH_PIECES=1 (`PIECES=1 bench/magpie/run.sh` sets it; only this binary reads it): the stores of this
/// process open with `Options::pieces`, so a repeated piece of a long text is kept once, as a pointer (ANU-72).
/// Strict (gate 6): unset or "0" is off, "1" is on, any other value stops the process, so a typo can never run a
/// "pieces on" side with the option off.
fn pieces() -> bool {
    match std::env::var("MAGPIE_BENCH_PIECES").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => false,
        Ok("1") => true,
        v => panic!("MAGPIE_BENCH_PIECES must be 0 or 1, not {v:?}"),
    }
}

/// MAGPIE_BENCH_WRITER_BYTES=<bytes> (the gate 6 window, rows F3 and F4; bench/gate6/README.md): the byte budget W of
/// the writer's pieces of every store this process opens, through the hidden hook `magpiedb::testing::WRITER_BYTES`
/// (D357: W has no option at launch; this is a measurement of a writer cache too small for its traces, never a setting
/// of a store). Unset: the constant (128 MiB). Strict: a value that is not a whole number above 0 stops the process.
fn writer_bytes() -> Option<usize> {
    match std::env::var("MAGPIE_BENCH_WRITER_BYTES") {
        Err(std::env::VarError::NotPresent) => None,
        Ok(v) => match v.parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            _ => panic!("MAGPIE_BENCH_WRITER_BYTES must be a number of bytes above 0, not {v:?}"),
        },
        Err(e) => panic!("MAGPIE_BENCH_WRITER_BYTES: {e}"),
    }
}

/// The ledger of the byte budgets of a store (gate 6, G6-BUDGET; `magpiedb::testing::ledger`): W and its sublimits,
/// R and S, each with its limit, high water, refusals, `late` and `forced`. Read after the work, outside every clock.
fn ledger(store: &Store) -> Value {
    magpiedb::testing::ledger(store)
}

/// MAGPIE_MASK=<file>: the mask policy of the loads (`bench/magpie/run.sh` sets it from `MASK`). Not set: no mask.
fn mask_policy() -> Option<magpiedb::MaskPolicy> {
    let file = std::env::var("MAGPIE_MASK").ok().filter(|f| !f.is_empty())?;
    let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("MAGPIE_MASK {file}: {e}"));
    Some(serde_json::from_str(&text).unwrap_or_else(|e| panic!("MAGPIE_MASK {file}: {e}")))
}

fn opts(variant: &str, read_only: bool) -> Options {
    let (compression, docstore_block_bytes) = doc_store(variant);
    Options {
        compression,
        docstore_block_bytes,
        read_only,
        mask: if read_only { None } else { mask_policy() },
        cluster_by_trace: one_segment(variant).0 == "zstd-cluster",
        pieces: pieces(),
        trace_cache_spans: number("MAGPIE_BENCH_CACHE", Options::default().trace_cache_spans as u64) as usize,
        indexing_threads: if one_segment(variant).0 == "zstd-t4" { 4 } else { Options::default().indexing_threads },
        // The harness commits by itself. MAGPIE_DURABILITY=none|os|disk; "none" (no write log) is the default
        // here, so the numbers compare with the earlier rounds and with engines loaded in bulk.
        commit_interval: None,
        durability: match std::env::var("MAGPIE_DURABILITY").as_deref() {
            Ok("os") => magpiedb::Durability::Os,
            Ok("disk") => magpiedb::Durability::Disk,
            _ => magpiedb::Durability::None,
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

/// L of the disk contract (bench/fair-disk.mjs measures them at rest, each inode once; a missing one gives null): the
/// segment files that the two `meta.json` of the store name (`CommitPoint::files`: the list an uploader copies), as
/// absolute paths. Not in L (they are in W, as metadata or wal): store.json, both meta.json, .managed.json, the locks,
/// wal/ and spool/.
fn named_files(dir: &Path) -> magpiedb::Result<Vec<std::path::PathBuf>> {
    let cp = magpiedb::CommitPoint {
        wal_seq: 0,
        spans_meta: fs::read(dir.join("meta.json"))?,
        traces_meta: fs::read(dir.join("traces").join("meta.json"))?,
    };
    Ok(cp.files()?.into_iter().map(|f| dir.join(f)).collect())
}

/// The rest plan of the disk contract (bench/fair-disk.mjs `rest`, review RB5): the store is measured at rest, by
/// another process once this one has exited; L = the files both meta.json name, measured in that same walk.
fn rest_plan(dir: &Path) -> magpiedb::Result<Value> {
    Ok(json!({
        "engine": "magpie", "roots": [dir],
        "published": { "named_files": named_files(dir)?, "method": "st_size of the segment files that meta.json and traces/meta.json name (CommitPoint::files: the delete file only for a segment with deletes), each inode once" },
    }))
}

/// A load makes its store and never deletes a folder (review RB1): a folder that exists is refused. bench/magpie/run.sh
/// gives a path in its own fresh run root.
fn fresh_dir(dir: &Path) -> magpiedb::Result<()> {
    if dir.exists() {
        return Err(magpiedb::Error::from(std::io::Error::new(std::io::ErrorKind::AlreadyExists,
            format!("{} exists: refused (a load never deletes a folder; run it through bench/magpie/run.sh, which makes a fresh run root)", dir.display()))));
    }
    Ok(())
}

/// One implementation of the disk walk for every harness: node bench/fair-disk.mjs (snapshot | fields), JSON out.
fn disk_cli(args: &[&str]) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fair-disk.mjs");
    let out = Command::new("node").arg(&script).args(args).output().expect("node bench/fair-disk.mjs");
    assert!(out.status.success(), "bench/fair-disk.mjs {:?} failed: {}", args.first(), String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The durability fields of the fair re-run (bench/fair.mjs fairFields) for the tier the load ran with.
fn durability_fields(d: &str) -> (&'static str, String) {
    let commit = if cfg!(target_os = "macos") {
        "A Store::commit puts every segment file on stable storage before meta.json names it (fsync per file, F_FULLFSYNC of the folder, meta.json written with F_FULLFSYNC and renamed: crates/core/src/dir.rs)."
    } else {
        "A Store::commit puts every segment file on stable storage before meta.json names it (fdatasync per file, fdatasync of the folder (Tantivy's MmapDirectory), meta.json written with fdatasync and renamed: crates/core/src/dir.rs; Linux has no F_FULLFSYNC)."
    };
    match d {
        "os" => ("OS-buffered", format!("MAGPIE_DURABILITY=os (Durability::Os): each write is in the write log in the OS's memory when write returns: it survives a crash of the process, not of the machine. {commit}")),
        "disk" => ("disk-synced", format!("MAGPIE_DURABILITY=disk (Durability::Disk): each write is in the write log on disk ({}) before write returns. {commit}", if cfg!(target_os = "macos") { "F_FULLFSYNC on macOS" } else { "fdatasync on Linux" })),
        _ => ("disk-synced", format!("Durability::None (no write log, the bench default): the load is acknowledged by the Store::commit at its end (the store commits in between by itself, F155). {commit} A write that no commit holds is in memory only.")),
    }
}

/// What the writer of the store did in this process (ANU-72 change 3b-2, docs/DESIGN-PIECES.md 4.3): the counts of the
/// pointer writer, of the rebuilds and of the resolver of owners, by name. Counts, not times. (Test hooks of the crate:
/// `magpiedb::testing` is public and hidden from the docs; they count and change nothing.)
fn writer_counts(store: &Store) -> Value {
    let named = |names: &[&str], values: &[u64]| -> Value { names.iter().zip(values).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>().into() };
    json!({
        "pieces": named(&magpiedb::testing::PIECE_NAMES, &magpiedb::testing::piece_counts(store)),
        "rebuilds": named(&magpiedb::testing::REBUILD_NAMES, &magpiedb::testing::rebuild_counts(store)),
        "owners": named(&magpiedb::testing::OWNER_NAMES, &magpiedb::testing::owner_counts(store)),
    })
}

/// A second import (docs/DESIGN-PIECES.md 4.3, 4.1 "the import"): every span of the data set `upsert`-ed into a new
/// store in time order, in batches of `BATCH` (the store commits by its own byte limit, and once at the end), the
/// store closed and opened again, then every span again: no trace is in the writer's cache. The counts of the writer
/// and the bytes after each pass, in `<store>.reimport.json`. The calls of `magpie-server import` (`upsert` in time
/// order, D53), not its batches or its memory limit. Counts, not times.
fn reimport(data: &Path, dir: &Path, variant: &str) -> magpiedb::Result<()> {
    fresh_dir(dir)?;
    let mut spans: Vec<Span> = Vec::new();
    for line in BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?).lines() {
        spans.push(to_span(serde_json::from_str::<In>(&line?).expect("bad span line")));
    }
    spans.sort_by_key(|s| s.started_at);
    let text_bytes: u64 = spans.iter().map(|s| (s.input.len() + s.output.len()) as u64).sum();
    let mut passes = Vec::new();
    for _ in 0..2 {
        let t0 = Instant::now();
        let store = Store::open(dir, opts(variant, false))?;
        for chunk in spans.chunks(BATCH) {
            store.upsert(chunk.to_vec())?;
        }
        store.commit()?;
        let counts = writer_counts(&store);
        let budget = ledger(&store);
        store.close()?;
        // Direction only (other work shares the machine): the open, every upsert, the commit, the close.
        let seconds = t0.elapsed().as_secs_f64();
        let ro = Store::open(dir, opts(variant, true))?;
        assert_eq!(ro.span_count(), spans.len() as u64, "stored span count != the spans of the data set");
        let segs = ro.segments()?;
        let of = |index: &str| {
            let s: Vec<&magpiedb::SegmentInfo> = segs.iter().filter(|s| s.index == index).collect();
            json!({"segments": s.len(), "docs": s.iter().map(|s| s.docs as u64).sum::<u64>(), "deleted_docs": s.iter().map(|s| s.deleted_docs as u64).sum::<u64>()})
        };
        // Gate 6 (MAGPIE_BENCH_DIGEST=1): the export of each pass as a digest (lines and a multiset digest, any
        // order), outside the pass's clock; bench/gate6/run.py compares it with the export of the off store of verify.
        let digest = if std::env::var("MAGPIE_BENCH_DIGEST").as_deref() == Ok("1") { gate6::export_digest(&ro)? } else { Value::Null };
        passes.push(json!({"writer_counts": counts, "budget": budget, "disk_bytes": ro.disk_bytes()?, "spans": ro.span_count(), "segments": ro.segment_count(), "seconds": seconds,
            "segment_files": {"spans": of("spans"), "traces": of("traces")}, "export_digest": digest}));
    }
    let stats = json!({"reimport": true, "spans": spans.len(), "text_bytes": text_bytes, "pieces": pieces(), "writer_bytes": writer_bytes(), "passes": passes});
    println!("reimport {stats}");
    fs::write(dir.with_extension("reimport.json"), stats.to_string())?;
    Ok(())
}

/// The trace hours of a store and how their texts are held (gate 3d, F79; docs/DESIGN-PIECES.md 4.3): an hour "ends
/// whole" when a live span of it has a text of 256 bytes or more written whole (one value, no piece) and no span of it
/// has a piece. From the index (`testing::pieces_of`: every stored span is read). Counts only; prints one JSON line.
fn hours(dir: &Path) -> magpiedb::Result<()> {
    let st = Store::open(dir, Options { read_only: true, ..Options::default() })?;
    let mut by: BTreeMap<(String, i64), (bool, bool)> = BTreeMap::new(); // (has a piece, has a long whole text)
    for p in magpiedb::testing::pieces_of(&st)? {
        let e = by.entry((p.trace_id.clone(), p.started_at.div_euclid(3_600_000))).or_default();
        for t in &p.texts {
            let piece = !t.own.is_empty() || t.has_recipe;
            e.0 |= piece;
            e.1 |= !piece && t.values.len() == 1 && t.values[0] + t.end.len() >= 256;
        }
    }
    let n = by.len();
    let with_pieces = by.values().filter(|v| v.0).count();
    let whole = by.values().filter(|v| v.1 && !v.0).count();
    let mixed = by.values().filter(|v| v.1 && v.0).count();
    println!("{}", json!({"trace_hours": n, "with_a_piece": with_pieces, "whole": whole, "whole_share": whole as f64 / n.max(1) as f64, "a_piece_and_a_long_whole_text": mixed}));
    Ok(())
}

fn ingest(data: &Path, dir: &Path, variant: &str) -> magpiedb::Result<()> {
    fresh_dir(dir)?;
    let raw_bytes = fs::metadata(data.join("spans.ndjson"))?.len();
    let o = opts(variant, false);
    let heap = o.writer_heap_bytes;
    let durability = match o.durability { magpiedb::Durability::Os => "os", magpiedb::Durability::Disk => "disk", _ => "none" };
    // A restart in the middle of a bulk load (gate 6, row F): MAGPIE_BENCH_REOPEN_AT=<n> commits, closes and opens the
    // store again after the batch that brings the n-th span. The writer's counts before it are kept apart.
    let reopen_at: Option<u64> = std::env::var("MAGPIE_BENCH_REOPEN_AT").ok().map(|v| v.parse().expect("MAGPIE_BENCH_REOPEN_AT: a number"));
    let mut before_reopen: Option<Value> = None;
    let t0 = Instant::now();
    let mut store = Store::open(dir, o)?;
    let mut r = BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?);
    let (mut spans, mut commits) = (0u64, 0u64);
    let (mut batch, mut line) = (Vec::with_capacity(BATCH), String::new());
    // As a user loads (crates/core/README.md "Load a lot"): one caller, batches, and one commit at the end. In between
    // the store commits by itself, where it costs least (Options::load_memory_bytes). Until F155 this harness
    // committed every 64 MiB.
    while r.read_line(&mut line)? > 0 {
        batch.push(to_span(serde_json::from_str::<In>(&line).expect("bad span line")));
        line.clear();
        if batch.len() == BATCH {
            spans += store.write(std::mem::take(&mut batch))? as u64;
            if before_reopen.is_none() && reopen_at.is_some_and(|n| spans >= n) {
                store.commit()?;
                commits += 1;
                before_reopen = Some(json!({"at_spans": spans, "writer_counts": writer_counts(&store), "budget": ledger(&store)}));
                store.close()?;
                store = Store::open(dir, opts(variant, false))?;
            }
        }
    }
    spans += store.write(batch)? as u64;
    store.commit()?;
    commits += 1;
    let masked = store.mask_counts(); // with MAGPIE_MASK: what the policy replaced in this load
    let counts = writer_counts(&store);
    let budget = ledger(&store);
    let groups = magpiedb::testing::bulk_counts(&store);
    store.close()?; // waits for the merges that run; those of a bulk load start at the next open
    let secs = t0.elapsed().as_secs_f64();
    let rss = peak_rss_bytes();
    let one = merge_to_one(dir, variant)?; // not in `ingest_seconds`: its own time
    let ro = Store::open(dir, opts(variant, true))?;
    assert_eq!(ro.span_count(), spans, "stored span count != ingested");
    let rest = rest_plan(dir)?; // measured at rest by `rest` once this process has exited (the writer is closed already)
    let stats = json!({
        "ingest_seconds": secs, "ingest_spans_per_sec": spans as f64 / secs, "spans": spans,
        "disk_bytes": ro.disk_bytes()?, "raw_bytes": raw_bytes, "segments": ro.segment_count(),
        "commits": commits, "bulk_load": {"groups": groups[0], "segments": groups[1], "most_groups_at_once": groups[5]}, "texts_from_earlier": magpiedb::testing::texts_from_earlier(), "writer_heap_bytes": heap, "peak_rss_bytes": rss, "mask": masked, "pieces": pieces(),
        "writer_counts": counts, "one_segment": one, "durability": durability, "rest": rest, "load_pid": std::process::id(),
        // true: a test feature of the engine changed the default of the option (both loads)
        "reopened": before_reopen, "pieces_default_build": magpiedb::testing::PIECES_OFF_DEFAULT,
        "writer_bytes": writer_bytes(), "budget": budget,
    });
    println!("ingest {stats}");
    fs::write(dir.with_extension("ingest.json"), stats.to_string())?;
    Ok(())
}

/// The merges after a bulk load (F155): `ingest` closes its store and does not wait for them; the next process that
/// writes starts them by itself. Opens the store, waits until they are done, closes. One line of JSON.
fn merge(dir: &Path, variant: &str) -> magpiedb::Result<()> {
    let t0 = Instant::now();
    let store = Store::open(dir, opts(variant, false))?; // after a hard stop: with the write log applied again
    let open = t0.elapsed().as_secs_f64();
    let (t0, before, spans) = (Instant::now(), store.segment_count(), store.span_count());
    std::thread::sleep(std::time::Duration::from_millis(200)); // its writer thread runs
    while magpiedb::testing::joining(&store) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let secs = t0.elapsed().as_secs_f64();
    let after = store.segment_count();
    store.close()?;
    let published: u64 = named_files(dir)?.iter().map(|f| Ok(fs::metadata(f)?.len())).sum::<std::io::Result<u64>>()?;
    println!("{}", json!({"open_seconds": open, "spans": spans, "merge_seconds": secs, "segments_before": before, "segments_after": after, "published_file_bytes": published, "peak_rss_bytes": peak_rss_bytes()}));
    Ok(())
}

/// Q4 over many traces (F155): the 20 traces of `truth.q4_traces` say little of two stores whose blocks lie in another
/// place. Reads up to `n` traces, spread evenly over the ids, in 8 rounds. One line of JSON, counts and times only.
fn many_traces(dir: &Path, variant: &str, n: usize) -> magpiedb::Result<()> {
    let store = Store::open(dir, opts(variant, true))?;
    let mut ids: Vec<String> = store.find_traces(&TraceQuery { limit: 10_000, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort_unstable();
    let ids: Vec<&String> = ids.iter().step_by((ids.len() / n).max(1)).take(n).collect();
    let mut rounds: Vec<Vec<f64>> = Vec::new();
    for _ in 0..8 {
        let mut t = Vec::with_capacity(ids.len());
        for id in &ids {
            let t0 = Instant::now();
            std::hint::black_box(store.get_trace(id)?);
            t.push(ms(t0));
        }
        rounds.push(t);
    }
    // One time per trace: its median of the rounds after the first. Then the traces by 20, as Q4 takes them.
    let per: Vec<f64> = (0..ids.len()).map(|i| median(&rounds[1..].iter().map(|r| r[i]).collect::<Vec<_>>())).collect();
    let twenties: Vec<f64> = per.chunks_exact(20).map(median).collect();
    println!("{}", json!({
        "traces": ids.len(), "segments": store.segment_count(), "median_ms": median(&per), "mean_ms": per.iter().sum::<f64>() / per.len() as f64,
        "first_round_median_ms": median(&rounds[0]), "medians_of_20": {"n": twenties.len(), "least": twenties.iter().cloned().fold(f64::MAX, f64::min),
        "most": twenties.iter().cloned().fold(0.0, f64::max)},
    }));
    Ok(())
}

const SCORE_NAME: &str = "quality";
const SCORE_OLD: f64 = 0.9; // first value of every scored trace
const SCORE_NEW: f64 = 0.1; // overwrite of every second scored trace
const SCORE_MIN: f64 = 0.5; // the any_score check: min filter

/// A number of the environment: `live` with more traces open at once (MAGPIE_BENCH_WINDOW) or smaller commits
/// (MAGPIE_BENCH_COMMIT_EVERY: upserts) than its scenario has, and a smaller cache of facts (MAGPIE_BENCH_CACHE:
/// `Options::trace_cache_spans`), to see a store with ten times the traces (F173.3).
fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |v| v.parse().unwrap_or_else(|_| panic!("{name}: a number, not {v:?}")))
}

/// The M1.5 scenario. `window` traces open at once, spans interleaved round-robin; each span upserted as a
/// "start" version and, 2 spans later in its own trace (so many upserts later overall), as the "end" version.
fn live(data: &Path, dir: &Path, variant: &str, window: usize, commit_every: u64) -> magpiedb::Result<()> {
    fresh_dir(dir)?;
    let raw_bytes = fs::metadata(data.join("spans.ndjson"))?.len();
    let o = opts(variant, false);
    let heap = o.writer_heap_bytes;
    let t0 = Instant::now();
    let mut store = Store::open(dir, o)?;
    // Every segment that a `meta.json` of the store names during the load, with the documents it was written with,
    // per index (spans, traces). Counts, to see what the merge rule writes (ANU-65): the span documents in them,
    // minus the upserts, were written by merges of committed segments.
    let named: std::sync::Arc<std::sync::Mutex<[std::collections::HashMap<String, u64>; 2]>> = Default::default();
    let hook = |store: &Store| {
        let for_hook = named.clone();
        store.on_commit(move |cp| {
            let mut named = for_hook.lock().unwrap();
            for (i, meta) in [&cp.spans_meta, &cp.traces_meta].into_iter().enumerate() {
                let Ok(v) = serde_json::from_slice::<Value>(meta) else { continue };
                for seg in v["segments"].as_array().into_iter().flatten() {
                    if let (Some(id), Some(docs)) = (seg["segment_id"].as_str(), seg["max_doc"].as_u64()) {
                        named[i].entry(id.to_string()).or_insert(docs);
                    }
                }
            }
        })
    };
    hook(&store)?;
    // A restart in the middle (docs/DESIGN-PIECES.md 4.3): after this many upserts the store commits, closes and
    // opens again. The counts of the writer before it are kept apart (a store counts from its open).
    let reopen_at: Option<u64> = std::env::var("MAGPIE_BENCH_REOPEN_AT").ok().and_then(|v| v.parse().ok());
    let mut before_reopen: Option<Value> = None;
    let mut budget_before_reopen: Option<Value> = None;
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
    let commit = |store: &Store, commit_ms: &mut Vec<f64>| -> magpiedb::Result<()> {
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
                commit(&store, &mut commit_ms)?;
                since_commit = 0;
            }
        }
        if reopen_at == Some(upserts) {
            if !buf.is_empty() {
                store.upsert(std::mem::take(&mut buf))?;
            }
            commit(&store, &mut commit_ms)?;
            since_commit = 0;
            before_reopen = Some(writer_counts(&store));
            budget_before_reopen = Some(ledger(&store));
            store.close()?;
            store = Store::open(dir, opts(variant, false))?;
            hook(&store)?;
        }
    }
    commit(&store, &mut commit_ms)?;
    // late scores: one per 10th trace, then half of them overwritten
    let scored: Vec<&String> = trace_ids.iter().step_by(10).collect();
    let at = 1_700_000_000_000;
    store.write_scores(scored.iter().map(|t| Score::new(t.as_str(), SCORE_NAME, SCORE_OLD, at)))?;
    commit(&store, &mut commit_ms)?;
    store.write_scores(scored.iter().enumerate().filter(|(k, _)| k % 2 == 0).map(|(_, t)| Score::new(t.as_str(), SCORE_NAME, SCORE_NEW, at + 1)))?;
    commit(&store, &mut commit_ms)?;
    let masked = store.mask_counts();
    let counts = writer_counts(&store);
    let budget = ledger(&store);
    store.close()?;
    let secs = t0.elapsed().as_secs_f64();
    let rss = peak_rss_bytes();
    let one = merge_to_one(dir, variant)?;
    let ro = Store::open(dir, opts(variant, true))?;
    let finals: Vec<Value> = scored.iter().enumerate().map(|(k, t)| json!([t, if k % 2 == 0 { SCORE_NEW } else { SCORE_OLD }])).collect();
    let q = commit_ms.len() / 4;
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let segs = ro.segments()?;
    let named = named.lock().unwrap();
    let of = |i: usize, index: &str| {
        let end: Vec<&magpiedb::SegmentInfo> = segs.iter().filter(|s| s.index == index).collect();
        json!({"segments_named": named[i].len(), "docs_in_them": named[i].values().sum::<u64>(), "segments_at_the_end": end.len(),
            "docs_at_the_end": end.iter().map(|s| s.docs as u64).sum::<u64>(), "deleted_docs_at_the_end": end.iter().map(|s| s.deleted_docs as u64).sum::<u64>()})
    };
    let stats = json!({
        "segment_files": {"spans": of(0, "spans"), "traces": of(1, "traces")},
        "live": true, "ingest_seconds": secs, "ingest_spans_per_sec": ro.span_count() as f64 / secs, "upserts": upserts,
        "upserts_per_sec": upserts as f64 / secs, "spans": ro.span_count(), "traces": ro.trace_count(),
        "disk_bytes": ro.disk_bytes()?, "raw_bytes": raw_bytes, "segments": ro.segment_count(),
        "commits": commit_ms.len(), "writer_heap_bytes": heap, "peak_rss_bytes": rss,
        "window": window, "commit_every": commit_every, "scores": finals, "mask": masked, "pieces": pieces(),
        "writer_counts": counts, "one_segment": one, "reopened_at_upserts": reopen_at, "writer_counts_before_the_reopen": before_reopen,
        "pieces_default_build": magpiedb::testing::PIECES_OFF_DEFAULT,
        "writer_bytes": writer_bytes(), "budget": budget, "budget_before_the_reopen": budget_before_reopen,
        "commit_ms": { "first_quarter_avg": avg(&commit_ms[..q.max(1)]), "last_quarter_avg": avg(&commit_ms[commit_ms.len() - q.max(1)..]),
                       "max": commit_ms.iter().cloned().fold(0.0, f64::max), "all": commit_ms },
    });
    let mut stats = stats;
    stats["rest"] = rest_plan(dir)?; // measured at rest by `rest` once this process has exited
    stats["load_pid"] = json!(std::process::id());
    let mut brief = stats.clone();
    brief.as_object_mut().unwrap().remove("scores");
    println!("live {brief}");
    fs::write(dir.with_extension("ingest.json"), stats.to_string())?;
    Ok(())
}

/// Loads extra.ndjson (bench/SPEC.md, "Extra data") into a store made by `ingest`, after its queries ran: span lines
/// with `upsert` (they replace spans of the base load, or a span of an earlier extra line), score lines with
/// `write_scores`, in file order.
fn extra(data: &Path, dir: &Path, variant: &str) -> magpiedb::Result<()> {
    let file = data.join("extra.ndjson");
    let raw_bytes = fs::metadata(&file)?.len();
    let t0 = Instant::now();
    let store = Store::open(dir, opts(variant, false))?;
    let mut r = BufReader::with_capacity(8 << 20, File::open(&file)?);
    let (mut spans, mut scores): (Vec<Span>, Vec<Score>) = (Vec::with_capacity(BATCH), Vec::new());
    let (mut n_spans, mut n_scores, mut commits, mut uncommitted) = (0u64, 0u64, 0u64, 0u64);
    // One kind is waiting at a time, so the file order holds: a later version of a span or score comes later.
    let flush = |spans: &mut Vec<Span>, scores: &mut Vec<Score>, n_spans: &mut u64, n_scores: &mut u64| -> magpiedb::Result<()> {
        *n_spans += store.upsert(std::mem::take(spans))? as u64;
        *n_scores += store.write_scores(std::mem::take(scores))? as u64;
        Ok(())
    };
    let mut line = String::new();
    while r.read_line(&mut line)? > 0 {
        uncommitted += line.len() as u64;
        let v: Value = serde_json::from_str(&line).expect("bad extra line");
        line.clear();
        match v["op"].as_str() {
            Some("span") => {
                if !scores.is_empty() {
                    flush(&mut spans, &mut scores, &mut n_spans, &mut n_scores)?;
                }
                let e: InExtra = serde_json::from_value(v).expect("bad span line");
                let mut s = to_span(e.base);
                (s.session_id, s.environment, s.cost, s.tags, s.attributes) = (e.session_id, e.environment, e.cost, e.tags, e.attributes);
                spans.push(s);
            }
            Some("score") => {
                if !spans.is_empty() {
                    flush(&mut spans, &mut scores, &mut n_spans, &mut n_scores)?;
                }
                let g = |k: &str| v[k].as_str().expect("bad score line").to_string();
                scores.push(Score::new(g("traceId"), g("name"), v["value"].as_f64().unwrap(), v["at"].as_i64().unwrap()));
            }
            op => panic!("unknown op {op:?}"),
        }
        if spans.len() == BATCH || scores.len() == BATCH {
            flush(&mut spans, &mut scores, &mut n_spans, &mut n_scores)?;
        }
        if uncommitted >= COMMIT_EVERY_BYTES {
            flush(&mut spans, &mut scores, &mut n_spans, &mut n_scores)?;
            store.commit()?;
            (commits, uncommitted) = (commits + 1, 0);
        }
    }
    flush(&mut spans, &mut scores, &mut n_spans, &mut n_scores)?;
    store.commit()?;
    let masked = store.mask_counts();
    // What the writer did in the extra load (the store was opened for it): the upserts of spans of committed traces.
    let counts = writer_counts(&store);
    let budget = ledger(&store);
    store.close()?;
    let secs = t0.elapsed().as_secs_f64();
    let one = merge_to_one(dir, variant)?;
    let ro = Store::open(dir, opts(variant, true))?;
    let stats = json!({
        "extra_seconds": secs, "span_upserts": n_spans, "scores": n_scores, "raw_bytes": raw_bytes, "commits": commits + 1,
        "spans": ro.span_count(), "traces": ro.trace_count(), "disk_bytes": ro.disk_bytes()?, "segments": ro.segment_count(),
        "mask": masked, "pieces": pieces(), "writer_counts": counts, "one_segment": one, "writer_bytes": writer_bytes(), "budget": budget,
    });
    println!("extra {stats}");
    fs::write(dir.with_extension("extra.json"), stats.to_string())?;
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
/// 8 timed runs of `run` (API call + decoding; `runs()`), each result checked outside the timer.
fn bench<T>(run: impl Fn() -> T, check: impl Fn(&T) -> Result<String, String>) -> Value {
    let (mut times, mut note, mut ok) = (Vec::new(), String::new(), true);
    for _ in 0..runs() {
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

/// Q4, strong check, value by value: the same rule as `checkQ4Trace` in bench/fair.mjs (keep the two the same).
/// bench/q4-ref.mjs writes `<data>/q4-ref.ndjson`: the data lines of the traces in truth.q4_traces (run.sh makes it).
/// Form: each line and each span read back become a serde_json `Value` object of the 14 fields of the data line
/// (strings, integer numbers, null). `Value` equality is exact for these (a string is equal only byte for byte, a
/// number only by its integer value), so it compares every value, not only the byte count: stronger than the old count
/// check and than a compare of lengths, and the same as fair.mjs, which compares the same 14 values with ===.
struct Q4Ref(BTreeMap<String, (u64, BTreeMap<String, Value>)>); // traceId -> (line bytes, spanId -> the data's span)
impl Q4Ref {
    fn load(data: &Path) -> Q4Ref {
        // An empty sample would let Q4 pass with nothing checked (a loop over no traces): refuse it (bench/fair.mjs useQ4Ref).
        let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json")).unwrap()).unwrap();
        assert!(truth["q4_traces"].as_array().is_some_and(|a| !a.is_empty()), "{}: truth.q4_traces is empty, Q4 cannot be checked", data.display());
        let f = data.join("q4-ref.ndjson");
        let text = fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e} (bench/magpie/run.sh makes it: node bench/q4-ref.mjs <profile>)", f.display()));
        let mut m: BTreeMap<String, (u64, BTreeMap<String, Value>)> = BTreeMap::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            let e = m.entry(v["traceId"].as_str().unwrap().to_string()).or_default();
            e.0 += line.len() as u64 + 1;
            e.1.insert(v["spanId"].as_str().unwrap().to_string(), v);
        }
        Q4Ref(m)
    }
    fn span_value(s: &Span) -> Value {
        json!({
            "traceId": s.trace_id, "userId": s.user_id, "spanId": s.span_id, "parentSpanId": s.parent_span_id,
            "name": s.name, "spanType": s.kind, "model": s.model, "startedAt": s.started_at, "endedAt": s.ended_at,
            "inputTokens": s.input_tokens, "outputTokens": s.output_tokens, "error": s.error, "input": s.input, "output": s.output,
        })
    }
    /// Ok, or why the spans of trace `tr` (an entry of truth.q4_traces) are not the data's spans.
    fn check(&self, spans: &[Span], tr: &Value) -> Result<(), String> {
        let tid = tr["traceId"].as_str().unwrap();
        let (want_n, want_bytes) = (tr["spans"].as_u64().unwrap(), tr["bytes"].as_u64().unwrap());
        let Some((_, refs)) = self.0.get(tid).filter(|(b, r)| r.len() as u64 == want_n && *b == want_bytes) else {
            return Err(format!("q4-ref.ndjson does not fit the truth for trace {tid}: delete it and run again"));
        };
        if spans.len() as u64 != want_n {
            return Err(format!("MISMATCH trace {tid} got {} spans want {want_n}", spans.len()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in spans {
            let (Some(want), true) = (refs.get(&s.span_id), seen.insert(s.span_id.as_str())) else {
                return Err(format!("MISMATCH trace {tid}: span {} is not in the trace or comes twice", s.span_id));
            };
            let got = Self::span_value(s);
            for (k, w) in want.as_object().unwrap() {
                if &got[k] != w {
                    return Err(format!("MISMATCH trace {tid} span {}: {k} differs from the data", s.span_id));
                }
            }
        }
        Ok(())
    }
}

/// Every record says its status, as bench/fair.mjs: "ok" or "fail" (bench/report.mjs reads it, never the text of a
/// note; a record of a new result file without a status shows FAIL). No query of this harness is declared unsupported.
fn set_status(q: &mut serde_json::Map<String, Value>) {
    for v in q.values_mut() {
        v["status"] = json!(if v["ok"] == true { "ok" } else { "fail" });
    }
}

fn query(data: &Path, dir: &Path, variant: &str, profile: &str, out: &Path) -> magpiedb::Result<()> {
    let truth: Value = serde_json::from_slice(&fs::read(data.join("truth.json"))?).unwrap();
    let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json"))?).unwrap();
    let needle = |k: &str| truth["needles"][k].as_str().unwrap().to_string();
    let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
    let agg_from = truth["params"]["AGG_FROM"].as_i64().unwrap();
    let q5_user = truth["params"]["Q5_USER"].as_str().unwrap().to_string();
    let q7_model = truth["params"]["Q7_MODEL"].as_str().unwrap().to_string();

    // Gate 6: a query process that was told a side (MAGPIE_BENCH_PIECES set) must run on a store loaded with it.
    if std::env::var_os("MAGPIE_BENCH_PIECES").is_some() && ing["pieces"] != json!(pieces()) {
        panic!("MAGPIE_BENCH_PIECES={} but the store was loaded with pieces={}", pieces() as u8, ing["pieces"]);
    }
    let q4_ref = Q4Ref::load(data); // read before any timer starts
    let t_open = Instant::now();
    let store = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t_open);
    // The disk at rest (bench/fair-disk.mjs `rest`, run by run.sh between the load process and this one).
    let dir_s = dir.to_str().unwrap();
    let snap_load = ing["snap"].clone();
    assert!(snap_load.is_object(), "no at-rest snapshot in {}: run through bench/magpie/run.sh", dir.with_extension("ingest.json").display());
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
            t.push(ms(t0)); // the timer of this trace stops here; the check below is not timed
            if let Err(e) = q4_ref.check(&spans, tr) {
                err = Some(e);
            }
        }
        (median(&t), t[0], t.iter().cloned().fold(0.0, f64::max), bytes, err)
    };
    let runs: Vec<_> = (0..runs()).map(|_| q4_run()).collect();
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
    // Every Q1..Q8 has a record; a missing one is a FAIL (bench/fair.mjs finishQueries).
    for id in ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8"] {
        if !q.contains_key(id) {
            q.insert(id.into(), json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": "missing: the harness has no such query" }));
        }
    }
    let label = if is_live { format!("live-{variant}") } else { variant.to_string() };
    // A load with a mask policy (MAGPIE_MASK) is a row of its own in the tables.
    let label = if ing["mask"].is_null() { label } else { format!("{label}+mask") };
    // So is a load with `Options::pieces` (ANU-72).
    let label = if ing["pieces"] == true { format!("{label}+pieces") } else { label };
    set_status(&mut q);
    let snap_queries = disk_cli(&["snapshot", "magpie", "after-queries", r#"{"bytes":null,"reason":"not measured after the queries"}"#, dir_s]);
    let disk = disk_cli(&["fields", &json!({
        "snapshots": [snap_load, snap_queries],
        "legacy": { "bytes": ing["disk_bytes"], "note": "Store::disk_bytes() after the load: lengths of the files directly in the store folder and in traces/, plus the write log's bytes (not spool/)" },
    }).to_string()]);
    let dur = ing["durability"].as_str().map(str::to_string).unwrap_or_else(|| std::env::var("MAGPIE_DURABILITY").unwrap_or_default());
    let (tier, tier_note) = durability_fields(&dur);
    let result = json!({
        "engine": "magpie", "variant": label, "profile": profile, "version": env!("CARGO_PKG_VERSION"),
        "settings": format!(
            "embedded Rust library magpiedb (Tantivy 0.27), cargo --release. Only the public API is used. Ingest: {}, {} commits, Store::close (waits for merges) inside the timer; JSON parse on the same thread. Writer: {} (variant {variant}), heap {} bytes (core default). Doc store: {}. Queries: read-only Store opened in a new process, reader reloaded on open, single-threaded search. cold_ms = first run in a new process, OS file cache not cleared. Store open (not in any query time): {:.2} ms. Peak RSS of the ingest process: {} bytes.",
            if is_live { format!("LIVE: {} traces open at once, round-robin; every span Store::upsert-ed twice (start version, then end version 2 spans later in its trace); commit every {} upserts; then one score per 10th trace, commit, overwrite half, commit", ing["window"], ing["commit_every"]) }
            else { "Store::write in batches of 1000 spans from one thread, one Store::commit at the end".to_string() },
            ing["commits"],
            format!("{} indexing thread(s), cluster_by_trace={}{}", if one_segment(variant).0 == "zstd-t4" { 4 } else { 1 }, one_segment(variant).0 == "zstd-cluster",
                if one_segment(variant).1 { "; after each load both indexes merged into one segment (variant -one, not in the ingest time)" } else { "" }),
            ing["writer_heap_bytes"],
            match doc_store(variant) {
                (Compression::Lz4, _) => "LZ4, 16 KB blocks".to_string(),
                (Compression::Zstd(3), 16_384) => "zstd level 3, 16 KB blocks".to_string(),
                (Compression::Zstd(9), 1_048_576) => "zstd level 9, 1 MB blocks (default)".to_string(),
                (Compression::Zstd(level), bytes) => format!("zstd level {level}, blocks of {bytes} bytes"),
            },
            open_ms, ing["peak_rss_bytes"]),
        "ingest_seconds": ing["ingest_seconds"], "ingest_spans_per_sec": ing["ingest_spans_per_sec"],
        "live": if is_live { json!({
            "upserts": ing["upserts"], "upserts_per_sec": ing["upserts_per_sec"], "traces": ing["traces"], "window": ing["window"],
            "commit_every": ing["commit_every"], "commits": ing["commits"], "commit_ms": ing["commit_ms"],
            "checks": checks.iter().map(|(n, ok, note)| json!({"name": n, "ok": ok, "note": note})).collect::<Vec<_>>(),
        }) } else { Value::Null },
        "raw_bytes": ing["raw_bytes"], "segments": ing["segments"], "one_segment": ing["one_segment"],
        "spans": ing["spans"], "peak_rss_bytes": ing["peak_rss_bytes"], "open_ms": open_ms, "runs_per_query": self::runs(), "queries": q,
        // bench/fair.mjs fairFields: the same keys and meanings as every rival harness
        "durability": tier, "durability_note": tier_note,
        "caches_off": "nothing to turn off: magpiedb has no answer or intermediate-result cache (a read-only store computes every query). Data caches stay on: the doc store block cache and the OS page cache of the mmap files. The saved sums of the traces index are written at load time: an index, counted in the store's sizes.",
        "caches_checked": "nothing to read back: no answer cache exists in magpiedb",
        "runtime": { "host": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            "memory": { "ingest_peak_rss_bytes": ing["peak_rss_bytes"], "query_peak_rss_bytes": peak_rss_bytes(),
                "method": "getrusage ru_maxrss of the harness process, the engine runs in it; counts mapped file pages, not the engine heap; no memory cap is set (macOS has none per process)" } },
        // null: no mask policy. Else the rules of the policy and how many matches each replaced in the load.
        "mask": ing["mask"],
        // true: the stores were opened with `Options::pieces` (PIECES=1): a repeated piece of a long text is kept once.
        "pieces": ing["pieces"],
        "writer_counts": ing["writer_counts"],
        // gate 6 (G6-BUDGET): the byte budgets of the load (its ledger, from the state file) and of this query process
        "budget_of_the_load": ing["budget"],
        "budget": ledger(&store),
        // The test switch of ANU-72 build step 2 (CUT=1) is gone: always false, kept for the readers of old files.
        "cut_texts": false,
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

/// The checks Q12..Q23 on the store after `extra`, added to the result file that `query` wrote.
fn query_extra(data: &Path, dir: &Path, variant: &str, out: &Path) -> magpiedb::Result<()> {
    let t: Value = serde_json::from_slice(&fs::read(data.join("truth-extra.json"))?).unwrap();
    let ext: Value = serde_json::from_slice(&fs::read(dir.with_extension("extra.json"))?).unwrap();
    let p = |k: &str| t["params"][k].clone();
    let ps = |k: &str| p(k).as_str().unwrap().to_string();
    let n = |k: &str| t[k].as_u64().unwrap();
    let (from, to) = (p("FROM").as_i64().unwrap(), p("TO").as_i64().unwrap());
    let store = Store::open(dir, opts(variant, true))?;
    assert_eq!(store.span_count(), n("spans"), "span count in store != truth-extra (upserts must replace, not add)");
    let mut q = serde_json::Map::new();

    // Q12: Text::contains (ANU-42). The store reads the word list of each segment for the words that have SUBSTRING
    // in them, then the span lists of those words. A span list has no count, so one timed run is two store calls:
    // count, then the 50 newest. The side check stays: as a word, SUBSTRING is in no span.
    let sub = ps("SUBSTRING");
    let words = store.count(&Filter { text: Some(Text::words(&sub)), ..Default::default() }).unwrap();
    let inside = Filter { text: Some(Text::contains(&sub)), ..Default::default() };
    q.insert("Q12".into(), if words == n("q12_word_spans") {
        bench(
            || (store.count(&inside).unwrap(), store.search(&inside, Sort::Newest, 50).unwrap().into_iter().map(|h| h.span_id).collect::<Vec<_>>()),
            |got| eq(got, &(n("q12_spans"), strs(&t["q12_newest50"])), format!(
                "count={}; Text::contains({sub:?}): count and search(Newest, 50), two store calls in one timed run. Checked too: the word search for it finds {words} spans", got.0)))
    } else {
        json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": format!("MISMATCH the word search for {sub:?} finds {words} spans, want {}", n("q12_word_spans")) })
    });

    // Q13: one find_sessions call (ANU-39). The engine's previews are SESSION_PREVIEW_CHARS long; the truth has the
    // first PREVIEW_CHARS of them.
    let chars = p("PREVIEW_CHARS").as_u64().unwrap() as usize;
    assert!(chars <= SESSION_PREVIEW_CHARS, "truth previews ({chars}) are longer than the engine's ({SESSION_PREVIEW_CHARS})");
    let cut = |s: &str| s.chars().take(chars).collect::<String>();
    let q13 = SessionQuery { filter: SessionFilter { from: Some(from), to: Some(to), ..Default::default() }, limit: 50, ..Default::default() };
    let want13 = (n("q13_sessions"), t["q13_newest50"].as_array().unwrap().clone());
    q.insert("Q13".into(), bench(
        || {
            let l = store.find_sessions(&q13).unwrap();
            let rows = l.sessions.into_iter().map(|s| json!([s.session_id, s.started_at, s.trace_count, cut(&s.first_input), cut(&s.last_output),
                s.input_tokens + s.output_tokens, s.cost_nanos, s.error_count])).collect::<Vec<_>>();
            (l.count, rows)
        },
        |got| eq(got, &want13, format!("count={}; one find_sessions (from, to, limit 50); previews cut to {chars} characters here", got.0))));

    // Q14: one aggregate call, exact percentiles (nearest rank), grouped by model.
    let mut want14: Vec<(String, u64, u64, u64, u64)> = t["q14_duration_ms"].as_object().unwrap().iter()
        .map(|(m, v)| (m.clone(), v["n"].as_u64().unwrap(), v["p50"].as_u64().unwrap(), v["p95"].as_u64().unwrap(), v["p99"].as_u64().unwrap())).collect();
    want14.sort();
    let q14 = AggregateQuery {
        filter: Filter { kind: Some("model_generation".into()), from: Some(from), ..Default::default() },
        group_by: GroupBy::Field(StrField::Model),
        percentiles: [50.0, 95.0, 99.0].map(|p| Percentile { p, ..Default::default() }).to_vec(),
        ..Default::default()
    };
    q.insert("Q14".into(), bench(
        || store.aggregate_query(&q14).unwrap().into_iter().filter_map(|r| match (r.key, r.percentiles.as_slice()) {
            (GroupKey::Str(m), [Some(a), Some(b), Some(c)]) => Some((m, r.count, *a, *b, *c)),
            _ => None,
        }).collect::<Vec<_>>(),
        |got| eq(got, &want14, format!("{} models; one aggregate_query: GroupBy::Field(Model), exact p50/p95/p99 of duration (nearest rank)", got.len()))));

    let any15 = vec![
        Filter { root_only: true, attributes: vec![("env".into(), p("ENV"))], tag: Some(ps("TAG")), ..Default::default() },
        Filter { text: Some(Text::words(ps("WORD"))), ..Default::default() },
    ];
    let ids = |l: Vec<TraceRef>| l.into_iter().map(|t| t.trace_id).collect::<Vec<_>>();
    q.insert("Q15".into(), bench(
        || {
            let l = store.find_traces(&TraceQuery { any_span: any15.clone(), limit: 50, ..Default::default() }).unwrap();
            (l.count, ids(l.traces))
        },
        |got| eq(got, &(n("q15_traces"), strs(&t["q15_newest50"])), format!("count={}; find_traces, any_span [root_only + attributes env + tag] and [text]", got.0))));

    let below = p("SCORE_BELOW").as_f64().unwrap();
    q.insert("Q16a".into(), bench(
        || {
            let any_score = vec![ScoreFilter { name: ps("SCORE"), max: Some(below), ..Default::default() }];
            let l = store.find_traces(&TraceQuery { any_score, limit: 50, ..Default::default() }).unwrap();
            (l.count, ids(l.traces))
        },
        |got| eq(got, &(n("q16a_traces"), strs(&t["q16a_newest50"])), format!("count={}; find_traces(any_score max {below}): max is <=, and no value is {below} (SPEC)", got.0))));

    // Q16b: one aggregate_scores call: the scores named SCORE with `at` in the 7 days from FROM, per day of the
    // score's own time. A bucket of a day is a UTC day, and FROM is the start of one (checked). A day with no score
    // has no row: it is count 0 and no average.
    let day = p("DAY_MS").as_i64().unwrap();
    let want16b: Vec<(i64, u64, Option<f64>)> = t["q16b_days"].as_array().unwrap().iter().map(|r| (r[0].as_i64().unwrap(), r[1].as_u64().unwrap(), r[2].as_f64())).collect();
    let q16b = ScoreAggregateQuery {
        score: ScoreFilter { name: ps("SCORE"), from: Some(from), to: Some(from + 7 * day), ..Default::default() },
        group_by: ScoreGroupBy::Time { bucket_ms: day },
        ..Default::default()
    };
    q.insert("Q16b".into(), if from.rem_euclid(day) != 0 {
        json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": format!("MISMATCH FROM {from} is not the start of a UTC day: the day buckets of aggregate_scores do not fit the days of the check") })
    } else {
        bench(
            || {
                let rows = store.aggregate_scores(&q16b).unwrap();
                let days: Vec<(i64, u64, Option<f64>)> = (0..7).map(|d| from + d * day).map(|start| rows.iter().find(|r| r.key == GroupKey::Time(start)).map_or((start, 0, None), |r| (start, r.count, r.avg))).collect();
                (rows.len(), days)
            },
            |(rows, got)| {
                // the count exactly, the average within 1e-9 (SPEC); and no row outside the 7 days
                let same = |g: &(i64, u64, Option<f64>), w: &(i64, u64, Option<f64>)| (g.0, g.1) == (w.0, w.1) && match (g.2, w.2) {
                    (Some(a), Some(b)) => (a - b).abs() <= 1e-9,
                    (a, b) => a.is_none() && b.is_none(),
                };
                let with_scores = want16b.iter().filter(|w| w.1 > 0).count();
                if *rows == with_scores && got.len() == want16b.len() && got.iter().zip(&want16b).all(|(g, w)| same(g, w)) {
                    Ok(format!("7 days, {} scores; one aggregate_scores call: score name and `at` in [FROM, FROM + 7 days), per day of the score's own time; count exact, average within 1e-9", got.iter().map(|g| g.1).sum::<u64>()))
                } else {
                    Err(format!("MISMATCH got {rows} rows {got:?} want {want16b:?}"))
                }
            },
        )
    });

    // Q17: find_traces with the engine cursor: page k + 1 starts after the cursor of page k (no offset).
    let size = p("PAGE_SIZE").as_u64().unwrap() as usize;
    let page = |cursor: Option<&String>| -> (Vec<String>, Option<String>) {
        let l = store.find_traces(&TraceQuery { limit: size, cursor: cursor.cloned(), ..Default::default() }).unwrap();
        (ids(l.traces), l.next_cursor)
    };
    let pages: Vec<usize> = p("PAGES").as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect();
    // one walk, not timed, for the cursors: cursor of page k = next_cursor of page k - 1; none after the last page
    let mut cursors: BTreeMap<usize, Option<String>> = BTreeMap::new();
    let (mut cur, mut walked) = (None, 0);
    for k in 1..=*pages.iter().max().unwrap() {
        if pages.contains(&k) {
            cursors.insert(k, cur.clone());
        }
        walked = k;
        match page(cur.as_ref()).1 {
            Some(c) => cur = Some(c),
            None => break, // pages after k have no cursor: empty, not fetched
        }
    }
    let want17: Vec<Vec<String>> = pages.iter().map(|k| strs(&t["q17_pages"][k.to_string()])).collect();
    q.insert("Q17".into(), bench(
        || pages.iter().map(|k| cursors.get(k).map_or(vec![], |c| page(c.as_ref()).0)).collect::<Vec<_>>(),
        |got| eq(got, &want17, format!(
            "pages {pages:?} of {size}, each one find_traces call from its cursor (TraceQuery::cursor, no offset); cursors from one walk of {walked} pages (not timed)"))));

    let want18: Vec<(String, u64)> = t["q18_top10"].as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_u64().unwrap())).collect();
    // Q18: one aggregate call with top-N (sort by the cost sum, limit 10). Users with no cost are not in the truth.
    let q18 = AggregateQuery {
        filter: Filter { from: Some(from), ..Default::default() },
        group_by: GroupBy::Field(StrField::UserId),
        metrics: vec![Metric::CostNanos],
        sort: Some(GroupSort { by: GroupSortBy::Sum(0), order: Order::Desc }),
        limit: Some(10),
        ..Default::default()
    };
    q.insert("Q18".into(), bench(
        || store.aggregate_query(&q18).unwrap().into_iter().filter_map(|r| match r.key {
            GroupKey::Str(u) if r.sums[0] > 0 => Some((u, r.sums[0])),
            _ => None,
        }).collect::<Vec<_>>(),
        |got| eq(got, &want18, "one aggregate_query: GroupBy::Field(UserId), CostNanos, sort by the sum desc, limit 10 (ties: key asc)".to_string())));

    let f19 = Filter { kind: Some("model_generation".into()), environment: Some(ps("ENV")), from: Some(from), to: Some(to), ..Default::default() };
    let hour = GroupBy::Time { bucket_ms: p("HOUR_MS").as_i64().unwrap() };
    let want19: Vec<(i64, u64, u64, u64, u64)> = t["q19_hours"].as_array().unwrap().iter()
        .map(|r| (r[0].as_i64().unwrap(), r[1].as_u64().unwrap(), r[2].as_u64().unwrap(), r[3].as_u64().unwrap(), r[4].as_u64().unwrap())).collect();
    // Q19: one aggregate call; the error count is a metric.
    let q19 = AggregateQuery { filter: f19.clone(), group_by: hour, metrics: vec![Metric::ErrorCount, Metric::TotalTokens, Metric::CostNanos], ..Default::default() };
    q.insert("Q19".into(), bench(
        || store.aggregate_query(&q19).unwrap().into_iter()
            .map(|r| (if let GroupKey::Time(h) = r.key { h } else { i64::MIN }, r.count, r.sums[0], r.sums[1], r.sums[2])).collect::<Vec<_>>(),
        |got| eq(got, &want19, format!("{} hours; one aggregate_query: GroupBy::Time 1 h, ErrorCount, TotalTokens, CostNanos", got.len()))));

    // Q20: one find_traces call with a filter tree: (failed OR a cost of COST_MIN or more) AND NOT (a span of MODEL).
    let f20 = TraceFilter {
        or: Some(vec![
            TraceFilter { has_error: Some(true), ..Default::default() },
            TraceFilter { cost_nanos: Some(NumRange { min: p("COST_MIN").as_u64(), max: None }), ..Default::default() },
        ]),
        not: Some(Box::new(TraceFilter { any_span: vec![Filter { model: Some(ps("MODEL")), ..Default::default() }], ..Default::default() })),
        ..Default::default()
    };
    assert!(f20.or.as_ref().unwrap()[1].cost_nanos.unwrap().min.is_some(), "COST_MIN must be a number");
    q.insert("Q20".into(), bench(
        || {
            let l = store.find_traces(&TraceQuery { filter: f20.clone(), limit: 50, ..Default::default() }).unwrap();
            (l.count, ids(l.traces))
        },
        |got| eq(got, &(n("q20_traces"), strs(&t["q20_newest50"])), format!("count={}; find_traces, filter: or [has_error, cost_nanos min] and not any_span [model]", got.0))));

    // Q21: a time series per model, one aggregate call each: time buckets of an hour, then the model (`then_by`).
    // a: count and cost (a filter on kind and time, whole hours, model: the saved sums answer it).
    // b: the same rows with the p95 of the duration (a percentile reads every matching span).
    match t["q21_hours"].as_array() {
        None => {
            let old = json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": "MISMATCH truth-extra.json has no q21_hours: run node bench/extra.mjs <profile> again" });
            q.insert("Q21a".into(), old.clone());
            q.insert("Q21b".into(), old);
        }
        Some(rows) => {
            let want21b: Vec<(i64, String, u64, u64, u64)> = rows.iter()
                .map(|r| (r[0].as_i64().unwrap(), r[1].as_str().unwrap().to_string(), r[2].as_u64().unwrap(), r[3].as_u64().unwrap(), r[4].as_u64().unwrap())).collect();
            let want21a: Vec<(i64, String, u64, u64)> = want21b.iter().map(|r| (r.0, r.1.clone(), r.2, r.3)).collect();
            let q21a = AggregateQuery {
                filter: Filter { kind: Some("model_generation".into()), from: Some(from), to: Some(to), ..Default::default() },
                group_by: GroupBy::Time { bucket_ms: p("HOUR_MS").as_i64().unwrap() },
                then_by: Some(GroupBy::Field(StrField::Model)),
                metrics: vec![Metric::CostNanos],
                ..Default::default()
            };
            let q21b = AggregateQuery { percentiles: vec![Percentile { p: 95.0, ..Default::default() }], ..q21a.clone() };
            let cell = |r: &magpiedb::GroupRow| match (&r.key, &r.key2) {
                (GroupKey::Time(h), Some(GroupKey::Str(m))) => Some((*h, m.clone(), r.count, r.sums[0])),
                _ => None,
            };
            q.insert("Q21a".into(), bench(
                || store.aggregate_query(&q21a).unwrap().iter().filter_map(cell).collect::<Vec<_>>(),
                |got| eq(got, &want21a, format!("{} rows; one aggregate_query: GroupBy::Time 1 h, then_by Field(Model), CostNanos (kind + time filter: from the saved sums)", got.len()))));
            q.insert("Q21b".into(), bench(
                || store.aggregate_query(&q21b).unwrap().iter()
                    .filter_map(|r| cell(r).zip(r.percentiles[0]).map(|((h, m, n, cost), p95)| (h, m, n, cost, p95))).collect::<Vec<_>>(),
                |got| eq(got, &want21b, format!("{} rows; one aggregate_query: GroupBy::Time 1 h, then_by Field(Model), CostNanos, exact p95 of duration (reads the spans)", got.len()))));
        }
    }

    // Q22, Q23: a page of 50 rows with previews (ANU-71), one store call each. What one call read is counted in the
    // note: stored spans (the span index: a read unpacks a doc store block) and summaries (the traces index).
    let rows = |v: &Value| -> Vec<(String, String, String)> {
        v.as_array().unwrap().iter().map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_str().unwrap().to_string(), r[2].as_str().unwrap().to_string())).collect()
    };
    let read_by = |call: &dyn Fn()| -> [u64; 2] {
        let before = magpiedb::testing::PREVIEW_READS.get();
        call();
        let after = magpiedb::testing::PREVIEW_READS.get();
        [after[0] - before[0], after[1] - before[1]]
    };
    let old = |k: &str| json!({ "ok": false, "cold_ms": null, "warm_ms": [], "note": format!("MISMATCH truth-extra.json has no {k}: run node bench/extra.mjs <profile> again") });
    let word = ps("WORD");
    let with_word = Filter { text: Some(Text::words(&word)), ..Default::default() };
    let q22 = SearchQuery { filter: with_word.clone(), sort: Sort::Newest, limit: 50, cursor: None, preview_chars: Some(chars) };
    q.insert("Q22".into(), if t["q22_newest50"].is_array() && store.count(&with_word).unwrap() == n("q22_spans") {
        let want22 = rows(&t["q22_newest50"]);
        let read = read_by(&|| drop(store.search_query(&q22).unwrap()));
        bench(
            || store.search_query(&q22).unwrap().spans.into_iter().map(|s| (s.span_id, s.input_preview.unwrap_or_default(), s.output_preview.unwrap_or_default())).collect::<Vec<_>>(),
            |got| eq(got, &want22, format!(
                "{} rows; a page of 50 search results with previews: one search_query (the word {word:?}, Newest, limit 50, previewChars {chars}). One call read {} stored spans and {} summaries. Checked too: count = {}",
                got.len(), read[0], read[1], n("q22_spans"))))
    } else {
        old("q22_newest50 with the count of the store")
    });
    let q23 = TraceQuery { limit: 50, preview_chars: Some(chars), ..Default::default() };
    q.insert("Q23".into(), if t["q23_newest50"].is_array() {
        let want23 = rows(&t["q23_newest50"]);
        let read = read_by(&|| drop(store.find_traces(&q23).unwrap()));
        bench(
            || store.find_traces(&q23).unwrap().traces.into_iter().map(|r| (r.trace_id, r.input_preview.unwrap_or_default(), r.output_preview.unwrap_or_default())).collect::<Vec<_>>(),
            |got| eq(got, &want23, format!(
                "{} rows; a page of 50 traces with previews: one find_traces (Newest, limit 50, previewChars {chars}). One call read {} stored spans and {} summaries",
                got.len(), read[0], read[1])))
    } else {
        old("q23_newest50")
    });
    // Q13 again, only to count what one call reads (not timed here).
    let read13 = read_by(&|| drop(store.find_sessions(&q13).unwrap()));
    if let Some(note) = q.get_mut("Q13").and_then(|v| v.get_mut("note")) {
        *note = json!(format!("{}. One call read {} stored spans and {} summaries", note.as_str().unwrap_or(""), read13[0], read13[1]));
    }

    let mut result: Value = serde_json::from_slice(&fs::read(out)?).unwrap();
    for (k, v) in &q {
        result["queries"][k] = v.clone();
    }
    result["runs_per_query_extra"] = json!(runs());
    result["extra"] = json!({
        "extra_seconds": ext["extra_seconds"], "span_upserts": ext["span_upserts"], "scores": ext["scores"], "commits": ext["commits"],
        "raw_bytes": ext["raw_bytes"], "disk_bytes": ext["disk_bytes"], "segments": ext["segments"],
        "mask": ext["mask"], // as "mask" of the first load: null, or the counts per rule of this load
        "pieces": ext["pieces"],
        "budget_of_the_load": ext["budget"],
        "cut_texts": false, // the test switch of build step 2 is gone (as in the result above)
        "settings": "extra.ndjson after the queries Q1..Q8, into the same store: span lines with Store::upsert, score lines with Store::write_scores, batches of 1000 in file order, one commit per 64 MiB + a final one, Store::close inside the timer. Q12..Q23 in a new read-only process after that.",
    });
    result["budget_of_the_extra_queries"] = ledger(&store);
    set_status(result["queries"].as_object_mut().unwrap()); // the extra records too
    fs::write(out, serde_json::to_string_pretty(&result).unwrap())?;
    let mut bad = false;
    for (k, v) in &q {
        let warm: Vec<f64> = v["warm_ms"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        let shown = if warm.is_empty() { "-".to_string() } else { format!("{:.3}", median(&warm)) };
        println!("{k} ok={} warm_med={shown} {}", v["ok"], v["note"]);
        bad |= v["ok"] != true; // no query is declared unsupported here: every failure exits 1, whatever its note says
    }
    if bad {
        eprintln!("at least one check returned a wrong answer");
        std::process::exit(1);
    }
    Ok(())
}

fn main() -> magpiedb::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    // Every store of this process opens on this thread: the hidden W of the gate 6 window (rows F3, F4) is taken
    // from it at each open.
    if let Some(w) = writer_bytes() {
        magpiedb::testing::WRITER_BYTES.set(w);
    }
    match a.get(1).map(String::as_str) {
        Some("ingest") => ingest(Path::new(&a[2]), Path::new(&a[3]), &a[4]),
        Some("merge") => merge(Path::new(&a[2]), &a[3]),
        Some("traces") => many_traces(Path::new(&a[2]), &a[3], a[4].parse().unwrap()),
        Some("live") => live(Path::new(&a[2]), Path::new(&a[3]), &a[4], number("MAGPIE_BENCH_WINDOW", 200) as usize, number("MAGPIE_BENCH_COMMIT_EVERY", 2000)),
        Some("reimport") => reimport(Path::new(&a[2]), Path::new(&a[3]), &a[4]),
        Some("hours") => hours(Path::new(&a[2])),
        Some("query") => query(Path::new(&a[2]), Path::new(&a[3]), &a[4], &a[5], Path::new(&a[6])),
        Some("extra") => extra(Path::new(&a[2]), Path::new(&a[3]), &a[4]),
        Some("pieces") => Ok(pieces::main(&a[2..])),
        Some("pieces-count") => Ok(pieces::count_main(&a[2..])),
        Some("pieces-time") => Ok(pieces::time_main(&a[2..])),
        Some("pieces-forks") => Ok(pieces::forks_main(&a[2..])),
        Some("pieces-classes") => Ok(pieces::classes_main(&a[2..])),
        Some("pieces-words") => Ok(pieces::words_main(&a[2..])),
        Some("repeats") => {
            repeats::run(&a[2], &a[3], a.get(4).is_some_and(|m| m == "full-history"));
            Ok(())
        }
        Some("query-extra") => query_extra(Path::new(&a[2]), Path::new(&a[3]), &a[4], Path::new(&a[6])),
        // Gate 6 (bench/gate6): the kinds, reads, upserts and reader states, each checked against an oracle.
        Some(c) if c.starts_with("g6-") => gate6::main(&a[1..], |v, ro| opts(v, ro)),
        _ => panic!("usage: ingest <data> <store> <variant> | live <data> <store> <variant> | query <data> <store> <variant> <profile> <out.json> | extra <data> <store> <variant> | query-extra <data> <store> <variant> <profile> <out.json>"),
    }
}

#[cfg(test)]
mod disk_tests {
    use super::*;

    /// The test's own folder (review FB1): made at once with a random name (tempfile: mkdir that fails when the name
    /// exists), and only that folder is removed, when it drops, also after a panic. A folder that exists is never
    /// reused or deleted.
    fn own_dir(case: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("magpie-bench-{case}-")).tempdir().unwrap()
    }

    fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { out.extend(files_under(&p)) } else { out.push(p) }
        }
        out
    }

    /// L of the disk contract: exactly the segment files the two meta.json name (bench/fair-disk.mjs measures them at
    /// rest, each inode once, a missing one gives null). Not the write log, not store.json, not meta.json.
    #[test]
    fn named_files_are_the_segment_files_only() {
        let own = own_dir("named");
        let dir = own.path().join("store");
        let store = Store::open(&dir, Options { durability: magpiedb::Durability::Os, ..Options::default() }).unwrap();
        store.write((0..20).map(|i| Span::new("t1", format!("s{i}"), "tool_call", 1_700_000_000_000 + i)).collect::<Vec<_>>()).unwrap();
        store.commit().unwrap();
        store.write(vec![Span::new("t2", "s0", "tool_call", 1_700_000_000_100)]).unwrap(); // in the log, in no commit
        store.close().unwrap();

        let named = named_files(&dir).unwrap();
        assert!(!named.is_empty());
        for f in &named {
            let s = f.strip_prefix(&dir).unwrap().to_string_lossy().to_string();
            assert!(f.is_file(), "{s} is named but not there");
            assert!(!s.starts_with("wal") && !s.starts_with("spool") && !s.ends_with("meta.json") && !s.ends_with("store.json"), "{s} is not a segment file");
        }
        let bytes: u64 = named.iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        let all: u64 = files_under(&dir).iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        assert!(fs::read_dir(dir.join("wal")).unwrap().next().is_some(), "the test needs a write log on disk");
        assert!(bytes < all, "L ({bytes}) must leave out the write log and the metadata of the folder ({all})");
        let plan = rest_plan(&dir).unwrap();
        assert_eq!(plan["published"]["named_files"].as_array().unwrap().len(), named.len());
    }

    /// A tiny data set: one trace of three spans, the 14 fields of bench/SPEC.md.
    fn tiny_data(base: &Path) -> std::path::PathBuf {
        let data = base.join("data");
        fs::create_dir_all(&data).unwrap();
        let lines: Vec<String> = (0..3).map(|i| json!({
            "traceId": "t1", "userId": "u1", "spanId": format!("s{i}"), "parentSpanId": if i == 0 { Value::Null } else { json!("s0") },
            "name": "n", "spanType": if i == 0 { "agent_run" } else { "tool_call" }, "model": Value::Null,
            "startedAt": 1_700_000_000_000i64 + i, "endedAt": 1_700_000_000_100i64 + i, "inputTokens": 1, "outputTokens": 1,
            "error": Value::Null, "input": "hello world", "output": "bye" }).to_string()).collect();
        fs::write(data.join("spans.ndjson"), lines.join("\n") + "\n").unwrap();
        data
    }

    /// Review RB5: the load measures nothing itself. It leaves a rest plan (the named files, its pid) in its state file,
    /// and bench/fair-disk.mjs `rest` measures the store only after this process has exited.
    #[test]
    fn the_load_leaves_a_rest_plan_and_measures_nothing_itself() {
        let own = own_dir("rest");
        let base = own.path();
        let data = tiny_data(base);
        let dir = base.join("store");
        ingest(&data, &dir, "zstd9-b1048576").unwrap();
        let ing: Value = serde_json::from_slice(&fs::read(dir.with_extension("ingest.json")).unwrap()).unwrap();
        assert!(ing.get("disk_snapshot").is_none() && ing.get("snap").is_none(), "the load measured its own store while it held it");
        assert_eq!(ing["load_pid"], json!(std::process::id()), "the rest plan names the load process, so `rest` can wait for its exit");
        let named = ing["rest"]["published"]["named_files"].as_array().expect("a rest plan with the named files");
        assert!(!named.is_empty() && named.iter().all(|f| Path::new(f.as_str().unwrap()).is_file()));
    }

    /// Review RB1: a load never deletes a folder it did not make. A folder that exists (a store of another run, a kept
    /// one, anything) is refused before any change; its files stay.
    #[test]
    fn a_load_never_deletes_a_folder_it_did_not_make() {
        let own = own_dir("fresh");
        let base = own.path();
        let (dir, no_data) = (base.join("store"), base.join("no-data"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sentinel"), "not yours").unwrap();
        for (what, r) in [
            ("ingest", ingest(&no_data, &dir, "zstd9-b1048576")),
            ("live", live(&no_data, &dir, "zstd9-b1048576", 200, 2000)),
            ("reimport", reimport(&no_data, &dir, "zstd9-b1048576")),
        ] {
            assert!(r.is_err(), "{what} must refuse a folder that exists");
            assert!(dir.join("sentinel").is_file(), "{what} deleted a folder it did not make");
        }
    }

    /// Review FB1: a test never deletes a folder it did not make. Folders at the names an earlier test run could have
    /// left (the old `magpie-bench-<case>-<pid>`, here with this process's pid) are made by this control, with a marker;
    /// the three tests run, and every marker is still there after their own cleanup. The control removes only what it made.
    #[test]
    fn the_tests_never_delete_a_folder_they_did_not_make() {
        struct Planted(Vec<std::path::PathBuf>);
        impl Drop for Planted {
            fn drop(&mut self) { for p in &self.0 { let _ = fs::remove_dir_all(p); } }
        }
        let mut planted = Planted(Vec::new());
        for case in ["named", "rest", "fresh"] {
            let p = std::env::temp_dir().join(format!("magpie-bench-{case}-{}", std::process::id()));
            fs::create_dir(&p).expect("the control makes its own folder; a folder of that name exists already: remove it by hand");
            planted.0.push(p.clone());
            fs::write(p.join("FOREIGN"), "left by an earlier run").unwrap();
        }
        named_files_are_the_segment_files_only();
        the_load_leaves_a_rest_plan_and_measures_nothing_itself();
        a_load_never_deletes_a_folder_it_did_not_make();
        for p in &planted.0 {
            assert!(p.join("FOREIGN").is_file(), "a test deleted {}, a folder it did not make", p.display());
        }
    }
}
