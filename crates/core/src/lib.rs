//! magpiedb: an embedded store for AI-agent traces.
//!
//! One engine does three jobs: full-text search over span input and output,
//! whole-trace queries, and sums. Data lives in immutable segment files (Tantivy) under one directory.
//!
//! The store keeps one summary per trace up to date (trace.rs), so most trace queries read one document per
//! trace. Spans can be replaced (`Store::upsert`), and scores can be added at any time (`Store::write_scores`).
//!
//! ```no_run
//! use magpiedb::{Store, Options, Span, Filter, Text};
//! let store = Store::open("traces", Options::default())?;
//! store.write(vec![Span::new("trace-1", "span-1", "agent_run", 1_700_000_000_000)])?;
//! store.commit()?;
//! let n = store.count(&Filter { text: Some(Text::words("refund")), ..Default::default() })?;
//! # Ok::<(), magpiedb::Error>(())
//! ```

// The test features build only in the repository (D340): `build.rs`, which is not in the published package, sets
// `magpiedb_repo`. A user of crates.io who turns one on gets this error, never test behaviour
// (`.github/package-check.sh`).
#[cfg(all(feature = "pieces-off-default", not(magpiedb_repo)))]
compile_error!("the feature `pieces-off-default` of magpiedb is for the tests of the magpie repository only: the published crate refuses it");
#[cfg(all(feature = "test-record-blocks", not(magpiedb_repo)))]
compile_error!("the feature `test-record-blocks` of magpiedb is for the tests of the magpie repository only: the published crate refuses it");
#[cfg(all(feature = "test-gen-layout", not(magpiedb_repo)))]
compile_error!("the feature `test-gen-layout` of magpiedb is for the tests of the magpie repository only: the published crate refuses it");
#[cfg(all(feature = "test-next-format", not(magpiedb_repo)))]
compile_error!("the feature `test-next-format` of magpiedb is for the tests of the magpie repository only: the published crate refuses it");
#[cfg(all(feature = "test-pieces-by-hand", not(magpiedb_repo)))]
compile_error!("the feature `test-pieces-by-hand` of magpiedb is for the tests of the magpie repository only: the published crate refuses it");

mod backup;
mod bulk;
mod contracts;
mod contains;
mod cut;
mod dir;
mod diff;
mod door;
#[cfg(test)]
mod disk;
mod edge;
mod excluded;
mod expand;
mod export;
mod fast;
mod group;
#[cfg(any(test, feature = "test-pieces-by-hand"))]
mod hand;
mod idset;
mod json;
mod letters;
mod load;
mod mask;
mod merge;
mod narrow;
mod one_span;
mod ordered;
mod owners;
mod pack;
mod packed;
mod packs;
mod plan;
mod percentile;
mod pfast;
#[doc(hidden)] pub mod piece_memory;
mod prices;
mod prim;
mod query;
mod rollup;
mod scan;
#[cfg(any(test, feature = "test-pieces-by-hand"))]
mod scan_reference; // the scan of whole texts: the reference of the tests of the streaming scan, never in a release
#[doc(hidden)] pub mod scan_stream; // gate 6: the streaming scan, the scan of the product; `scan_stream::testing` (its test hooks) only with the test feature `test-pieces-by-hand`
mod score;
mod score_agg;
mod session;
mod seen;
mod sink;
mod space;
mod span;
mod steps;
mod store;
mod stored;
mod switch;
mod termfile;
mod tokenizer;
mod trace;
#[doc(hidden)]
pub mod upgrade;
mod wal;
mod word;
mod why;

pub use backup::{backup, backup_keeping, BackupReport, UNFINISHED_BACKUP};
pub use diff::{
    Change, DiffCounts, DiffField, DiffQuery, DiffRow, DiffRun, DiffStep, DiffThresholds, FirstDifference, Moment, TraceDiff, DEFAULT_DIFF_PREVIEW_CHARS, DEFAULT_DIFF_STEPS,
    MAX_DIFF_PREVIEW_CHARS, MAX_DIFF_STEPS, MAX_DIFF_TEXT_BYTES,
};
pub use json::{MAX_FILTER_DEPTH, MAX_JSON_DEPTH};
pub use export::{Export, ExportQuery, ScoreExportQuery, SpanKey, TraceSpan, TraceSpanList, TraceSpansQuery};
pub use query::{
    AggregateQuery, Filter, GroupBy, GroupKey, GroupRow, GroupSort, GroupSortBy, Metric, Num, NumRange, Order, Percentile, ScoreFilter, SearchQuery, Sort, SpanList,
    SpanRef, StrField, Text, TraceFilter, TraceIdList, TraceList, TraceQuery, TraceRef, DEFAULT_LIMIT,
};
/// A refusal of a contract or a verify query: `contract` or `verify`, a path of field names, and a fixed reason.
pub fn contracts_refusal(m: &str) -> bool {
    contracts::is_refusal(m)
}
pub use contracts::{
    read_contract, read_verify, Anchor, CheckReport, Contract, ContractLimits, ContractMode, CostAbove, Evidence, EvidenceCode, LimitHit, Predicate,
    Recall, Verdict, VerifyCase, VerifyQuery, VerifyReport, CONTRACT_VERSION, MAX_CONTRACT_BRANCHES, MAX_CONTRACT_STEPS, MAX_CONTRACTS, MAX_MIN_TRACES, MAX_SAMPLES,
    MAX_VERIFY_IDS,
};
pub use steps::{SameField, Step, MAX_ATTRIBUTE_PATH, MAX_BRANCH_STEPS, MAX_BRANCHES, MAX_STEPS};
pub use mask::{Mask, MaskCounts, MaskPolicy, MaskRule, MaskRuleCount};
pub use prices::{Priced, Prices};
pub use score::{Score, ScoreType};
pub use score_agg::{ScoreAggregateQuery, ScoreGroupBy, ScoreRow, ScoreSort, ScoreSortBy, TraceField};
pub use sink::{LogRecord, LogRecords, LogSink, SinkHolds, MAX_SINK_READY_WAIT};
pub use session::{SessionFilter, SessionList, SessionQuery, SessionRef, SessionTraces, SESSION_PREVIEW_CHARS};
pub use span::{Span, Status};
pub use why::{
    WhyAnswer, WhyCompare, WhyCount, WhyExample, WhyFact, WhyGroup, WhyKind, WhyPart, WhyQuery, WhyRuns, WhyWork, DEFAULT_WHY_FACTS, DEFAULT_WHY_MS, DEFAULT_WHY_RUNS, MAX_WHY_FACTS, MAX_WHY_IDS,
    MAX_WHY_MS, MAX_WHY_RUNS,
};
pub use trace::KEPT_PREVIEW_CHARS;
pub use store::{CommitPoint, Compression, DeleteReport, DeleteTraces, Durability, DropReport, Health, OnPackError, OnRetentionDrop, Options, PackStatus, PurgeReport, SegmentInfo, Store, Upgrade, PACK_SCAN_BYTES};
#[doc(hidden)]
pub use store::testing;
/// Gate 6 step 3: the marks of a load for a test's allocator (`load.rs` `probe`). Not an API.
#[doc(hidden)]
pub use load::probe as load_probe;

/// Not an API. The tokenizer, the cutter and the schema of the store, for `magpie-bench pieces` (ANU-72): it
/// measures a design with the store's own word rules, cut rules and fields, in an index of its own. Nothing here
/// changes what the store does.
#[doc(hidden)]
pub mod internals {
    /// The tight pack (ANU-157, `src/pack/`): the reader of one file, the writer, the check. Not an API. Public for
    /// the S3 crate (`format`, `read`: the end of a pack file that an open reads) and for the tests of the format in
    /// `crates/core/tests/pack_*.rs`, which write, damage and check pack files by hand (each of the six modules has
    /// such a user).
    pub mod pack {
        pub use crate::pack::{check, format, read, search, util, write};
    }
    /// The cut of a long text into pieces: the one copy of the rules (cut.rs).
    pub use crate::cut::{run_of, words_end, Cutter, Tok, CUT_FROM, MIN_POSITIONS, SLOT_POSITIONS, TARGET};
    /// The identity of a piece and of a cut text (docs/DESIGN-PIECES.md 3.3). No writer uses it yet.
    pub use crate::cut::{PieceHasher, PieceId};
    pub use crate::tokenizer::{analyzer, WordTokenizer, MAX_WORD_BYTES, NAME as TOKENIZER};
    /// The analyzer of the store's text fields, and its marks (since schema 10; before: only in the bench, as
    /// `stay_analyzer`). `GAP` is 64 since schema 11.
    pub use crate::tokenizer::{field_analyzer, register as register_tokenizer, END_MARK, GAP, GAP_MARK};
    /// The bounds of a step search, and a run with other bounds on this thread (tests, steps.rs).
    pub use crate::steps::{with_limits as with_step_limits, StepLimits};
    /// The bounds of a contract check, and a run with other bounds on this thread (tests, contracts.rs).
    pub use crate::contracts::{with_limits as with_contract_limits, ContractLimits};
    /// A contract or a verify query, read as the server and the packages read it: objects only, never a list of fields.
    pub use crate::contracts::{read_contract, read_verify};
    /// A run of a trace diff with another bound of the text read per run on this thread (tests, diff.rs).
    pub use crate::diff::with_text_bytes as with_diff_text_bytes;
    /// The bounds of "why?", and a question with other bounds on this thread (tests, why.rs).
    pub use crate::why::{with_limits as with_why_limits, WhyLimits};
    /// The numbers of up to 100,000 matching traces, with no string of a row: `/v1/traces/stats` of the server.
    pub use crate::query::trace_numbers::{TraceNumbers, TraceReader};

    /// `f` of the span that `Store::get_span` gives for each of `span_ids`, in their order (None: no such span), with
    /// each block of the doc store unpacked once for the spans that share it (export.rs). For the `get_trace` of MCP.
    pub fn map_spans<T>(st: &crate::Store, trace_id: &str, span_ids: &[&str], f: impl FnMut(&crate::Span) -> T) -> crate::Result<Vec<Option<T>>> {
        st.map_spans(trace_id, span_ids, f)
    }

    /// The rule of the length of a score's key, that `Store::write_scores` asks: for a door that refuses one score of a
    /// request and takes the others. An empty optional field must be None.
    pub fn check_score_key(s: &crate::Score) -> crate::Result<()> {
        s.check_key()
    }

    /// A JSON text as a `Value`, with every key of an object a plain key (json.rs). `serde_json::from_str::<Value>`
    /// reads an object whose first key is `$serde_json::private::RawValue` in another way when the build has the
    /// feature `raw_value` of `serde_json` on, and `magpie-server` has it on through axum. Code of this repo that
    /// reads JSON of a client into a `Value` uses this.
    pub fn plain_json(text: &str) -> serde_json::Result<serde_json::Value> {
        crate::json::from_str(text)
    }

    /// A JSON text of a caller (a request of the server, a call of a package, a line of an import) -> a typed value,
    /// with the reader of `serde_json`, and with no more stack of the caller's thread than 16 levels need: the
    /// levels are counted first, a text that the reader would stop in (128 levels) is its error at once, and a
    /// deeper text than 16 levels is read on a thread with a stack of 16 MiB (json.rs `read`, F65). Every typed read
    /// of a text from outside in this repo goes through here.
    pub fn read_json<T: serde::de::DeserializeOwned + Send>(text: &[u8]) -> serde_json::Result<T> {
        crate::json::read(text)
    }

    /// `read_json` for `DeleteTraces`, with an error that names the fields when the text does not say which traces
    /// (`{}`): the server and both packages read it here.
    pub fn read_delete(text: &[u8]) -> serde_json::Result<crate::DeleteTraces> {
        crate::DeleteTraces::read(text)
    }

    /// `read_json`, and the count of lone halves of UTF-16 surrogate pairs (a text cut inside an emoji: `"\ud83d"`)
    /// that were read as U+FFFD. Every reader here (`read_json`, `plain_json`, `items`) reads them so (D-ur-1); the
    /// server tells an OTLP client the count.
    pub fn read_json_counted<T: serde::de::DeserializeOwned + Send>(text: &[u8]) -> serde_json::Result<(T, u64)> {
        crate::json::read_counted(text)
    }

    /// The same reader for a field of a struct of this repo that must hold JSON of a client as a `Value`:
    /// `#[serde(deserialize_with = "magpiedb::internals::plain_value")]`, or called from a function of that kind.
    pub fn plain_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<serde_json::Value, D::Error> {
        serde::de::DeserializeSeed::deserialize(crate::json::Plain, d)
    }

    /// A JSON array of spans or scores that a caller of a package gives (`write`, `upsert`, `writeScores` of the
    /// Node and Python packages) -> core values. The error names the item: `span 3: unknown field ...`.
    ///
    /// The text is read STRAIGHT into the values, never into `serde_json::Value` first: the reader of `Value`
    /// takes a reserved key in its own way in some builds (json.rs), so the attributes of a span changed before
    /// the store saw them (the Node package did that). Only a text that could not be read is read a second time,
    /// with the plain reader, item by item, to name the item in the error.
    pub fn items<T: serde::de::DeserializeOwned + Send>(arg: &str, what: &str) -> Result<Vec<T>, String> {
        let err = match crate::json::read::<Vec<T>>(arg.as_bytes()) {
            Ok(items) => return Ok(items),
            Err(e) => e.to_string(),
        };
        let Ok(serde_json::Value::Array(items)) = crate::json::from_str(arg) else {
            return Err(format!("expected an array of {what} objects: {err}"));
        };
        for (i, v) in items.into_iter().enumerate() {
            serde_json::from_value::<T>(v).map_err(|e| format!("{what} {i}: {e}"))?;
        }
        Err(err)
    }

    /// A write of spans between its two halves (`prepare_upsert`, `put`).
    pub struct Batch(crate::store::Batch);

    /// The first half of `Store::upsert`: all that needs no order, so several threads can do it side by side for one
    /// load (the import of `magpie-server`). `put` then gives the batches to the store, in the order of the writes. A
    /// batch that is not put was never written. None: no spans.
    pub fn prepare_upsert(store: &crate::Store, spans: Vec<crate::Span>) -> crate::Result<Option<Batch>> {
        Ok(store.prepare(spans, true)?.map(Batch))
    }

    /// The second half of `Store::upsert`. Says how many spans were written.
    pub fn put(store: &crate::Store, batch: Batch) -> crate::Result<usize> {
        store.put(batch.0)
    }

    /// Does this store take a bulk load now, with segments made side by side (`Options::load_memory_bytes`)? It then
    /// commits by itself, where that costs least: a `commit` of the caller cuts a segment short.
    pub fn loading(store: &crate::Store) -> bool {
        store.loading()
    }

    /// Work side by side with the results in order (ordered.rs): the import of `magpie-server` uses it too.
    pub use crate::ordered::{ordered, Out};

    /// The memory of a bulk load on this machine when nobody says one (`Options::load_memory_bytes`): a quarter of the
    /// memory of the machine or of the limit of its container, at most 2 GiB.
    pub fn load_memory() -> u64 {
        crate::bulk::default_memory()
    }

    /// Gives the free memory of the allocator back to the system (bulk.rs: glibc keeps it, other allocators: nothing).
    pub fn give_back() {
        crate::bulk::give_back()
    }

    /// Has the volume of a store folder too little room to open the store for writing: under its reserve
    /// (`Options::min_free_bytes`), or under 1 MiB? Some((free bytes, the bytes it needs)). For the server, which
    /// then opens the store read-only and tries again (space.rs).
    pub fn low_space(dir: &std::path::Path, min_free_bytes: Option<u64>) -> Option<(u64, u64)> {
        crate::space::low_space(dir, min_free_bytes)
    }

    /// The repair of a store folder and nothing more (`Store::repair_only`): a commit that stopped between its two
    /// commits is taken back, the write log is not applied and stays. After it the store opens read-only. For the
    /// owner of a store whose open for writing failed for room, before it opens the store read-only.
    pub fn repair(dir: &std::path::Path, opts: &crate::Options) -> crate::Result<()> {
        crate::Store::repair_only(dir, opts)
    }

    /// The threads of the search pool of the process (one for each CPU, at most 8), which all its stores share: for
    /// the server's count of threads. They start with the first open store and stay (`search_pool_running`).
    pub fn search_threads() -> usize {
        crate::store::search_threads()
    }

    /// Does the search pool of this process run? Before the first open of a store it does not.
    pub fn search_pool_running() -> bool {
        crate::store::search_pool_running()
    }

    /// The threads that one open writer store holds with these options, without the shared search pool: for the
    /// server's count of the threads of a store (ANU-51).
    pub fn store_threads(opts: &crate::Options) -> usize {
        crate::store::store_threads(opts)
    }

    /// The room of an open for writing of a store folder: (the bytes it has, the bytes it needs), `space::open_room`.
    /// For the owner of a store that cannot write, before it closes the store to open it again.
    pub fn open_room(dir: &std::path::Path, min_free_bytes: Option<u64>) -> Option<(u64, u64)> {
        crate::space::open_room(dir, min_free_bytes)
    }

    /// The format number of the stores that this build reads and writes (`store.json` `compat`, the door): for a
    /// `--version` of a tool, and for a test that must not hold a copy of the number.
    pub const SCHEMA_VERSION: u32 = crate::span::SCHEMA_VERSION;

    /// The name of the file that marks a folder as a download that did not finish: `Store::open` refuses it.
    pub use crate::store::UNFINISHED_DOWNLOAD;

    /// The door of a store folder on local disk (door.rs, docs/DESIGN-UPGRADE.md A3), for code of this repo that
    /// changes a store folder before it opens the store (the S3 writer): it refuses a store of another
    /// compatibility number, and a folder with files and no record. It reads only. `download_ok`: a folder with the
    /// mark of a download that did not finish is taken (the S3 writer finishes it); its numbers are still asked.
    pub fn door(dir: &std::path::Path, download_ok: bool) -> crate::Result<()> {
        crate::door::look(dir, download_ok).map(|_| ())
    }

    /// The door on one `meta.json` of a commit point that is not in a folder (a manifest of a bucket): its payload
    /// must have this build's compatibility number. Returns the write-log number of the commit.
    pub fn check_commit(meta: &[u8], what: &str) -> crate::Result<u64> {
        crate::store::commit_seq(meta, what)?.ok_or_else(|| crate::Error::Io(std::io::Error::other(format!("{what}: no commit of a magpie store"))))
    }

    /// The compatibility number of one `meta.json` of a commit point that is not in a folder: this build's, or the
    /// number of an older store that this build upgrades in place. Every other number is refused, as `check_commit`
    /// does. The S3 writer asks it of a manifest (a reader never takes an older one).
    pub fn commit_number(meta: &[u8], what: &str) -> crate::Result<u32> {
        match check_commit(meta, what) {
            Err(crate::Error::NeedsUpgrade { from, .. }) => Ok(from),
            other => other.map(|_| crate::span::SCHEMA_VERSION),
        }
    }

    /// Writes the record of a store (`store.json`) into `dir`, with the flushes of a new store: the S3 writer, after
    /// both `meta.json` of a download and before its mark goes. `number`: the compatibility number of the download
    /// (`commit_number`): the record of an older store has its older number, and the store then needs an upgrade.
    /// A record that names a generation keeps it: the files were put there (`live_folder_of_any`).
    pub fn write_record(dir: &std::path::Path, number: u32) -> crate::Result<()> {
        crate::door::write_record_bytes(dir, &crate::door::record_with(number, crate::door::generation_of_any(dir)?))
    }

    /// The writer lock of a store folder (`store::WriterLock`), for code of this repo that changes files of a
    /// store folder before it opens the store (the S3 writer when it downloads a store). It is free again when the
    /// value is dropped; `Store::open` takes it by itself.
    pub fn writer_lock(dir: &std::path::Path) -> crate::Result<impl Sized> {
        crate::store::WriterLock::acquire(dir)
    }

    /// Starts to put another state of the store into the store folder `dir` (switch.rs): the mark of a download that did
    /// not finish, and a new token, before the first file of the old state changes. A read-only store that is open on
    /// the folder goes on with the old state until `end_switch`, and never opens files of both. The caller holds
    /// `writer_lock`. Also for a folder that has the mark already (a switch that stopped in the middle).
    pub fn begin_switch(dir: &std::path::Path) -> crate::Result<()> {
        crate::switch::begin(dir)
    }

    /// The new state is whole and on the drive: the mark goes. Open read-only stores take the new state.
    pub fn end_switch(dir: &std::path::Path) -> crate::Result<()> {
        crate::switch::end(dir)
    }

    /// Does the store in `dir` hold a write that is after write-log number `seq`: in a commit of one of its two indexes,
    /// or in its write log? An error when nobody can say (the mark of a damaged log). For `magpie_s3`, which replaces a
    /// store only when the bucket has all of its writes.
    pub fn writes_after(dir: &std::path::Path, seq: u64) -> crate::Result<bool> {
        let live = live_folder(dir)?;
        for meta in [live.join("meta.json"), live.join(crate::store::TRACES_DIR).join("meta.json")] {
            match std::fs::read(&meta) {
                Ok(b) if crate::store::commit_seq(&b, &meta.display().to_string())?.is_some_and(|n| n > seq) => return Ok(true),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        crate::wal::any_after(&live, seq)
    }

    /// Is this file of a store whole? `path`: in the folder of an index. `read_all` false: the end only (the footer of
    /// Tantivy, the tail and the table of a packed file), which finds a file that was cut or never written to its end;
    /// true: every byte, against the checksum in its footer. False also for a file that cannot be read.
    pub fn file_ok(path: &std::path::Path, read_all: bool) -> bool {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().map(std::path::Path::new)) else { return false };
        let Ok(folder) = crate::dir::IndexDir::open(dir) else { return false };
        let folder = crate::packed::Packed::new(folder, &crate::packed::Cache::new(0));
        if read_all {
            crate::packed::sum_ok(&folder, name, &mut |_| Ok(())).unwrap_or(false)
        } else {
            crate::packed::end_ok(&folder, name)
        }
    }

    /// The volume of a folder: (its free bytes, the bytes that a store on it keeps free: `Options::min_free_bytes`, or
    /// the default of it). None: the volume cannot be read.
    pub fn free_and_reserve(dir: &std::path::Path, min_free_bytes: Option<u64>) -> Option<(u64, u64)> {
        crate::space::free_and_reserve(dir, min_free_bytes)
    }

    /// The bytes of the old copy that an upgrade in place left in the store folder (`upgrade::finalize` removes it).
    /// None: there is none.
    pub fn old_copy_bytes(dir: &std::path::Path) -> crate::Result<Option<u64>> {
        Ok(crate::store::upgrade::old_copy(dir, &live_folder_of_any(dir)?)?.map(|(bytes, _)| bytes))
    }

    /// One index folder of a store (the store folder, or its `traces/`) as a Tantivy index, through the folder that
    /// reads and writes its packed `.idx` and `.pos` files (packed.rs, D-s2-1), with the store's tokenizer. For tests
    /// and tools of this repo that look into the files: `tantivy::Index::open_in_dir` on a store folder reads the
    /// packed bytes as Tantivy's and fails. It asks the door of the store first (door.rs: the mark of a download, the
    /// record, both commit payloads, the names in `wal/`), as every open of a store does, and refuses a store of
    /// another number, or a folder that is no store, before Tantivy reads a file. It does not take the writer lock: a
    /// caller that writes (a merge) holds `writer_lock` first.
    pub fn open_index(dir: impl AsRef<std::path::Path>) -> crate::Result<tantivy::Index> {
        let dir = dir.as_ref();
        let root = store_folder_of(dir);
        let crate::door::Look::Store { live } = crate::door::look(root, false)? else {
            return Err(crate::Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
        };
        // The store folder, or its `traces/`: the same folder of the live files (a generation, after an upgrade).
        let dir = &if dir == root { live } else { live.join(crate::store::TRACES_DIR) };
        let folder = tantivy::directory::MmapDirectory::open(dir).map_err(tantivy::TantivyError::from)?;
        let index = tantivy::Index::open(crate::packed::Packed::new(folder, &crate::packed::Cache::new(crate::packed::CACHE_BYTES)))?;
        crate::tokenizer::register(&index);
        Ok(index)
    }

    /// What an index holds now. `Index::reader` starts a thread that looks at the folder and can still make its lock
    /// file there after the reader is gone: a test that then removes the folder failed once in some thousand runs with
    /// "Directory not empty". This reader has no such thread, as the readers of a store.
    pub fn searcher(index: &tantivy::Index) -> tantivy::Result<tantivy::Searcher> {
        let reader: tantivy::IndexReader = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into()?;
        Ok(reader.searcher())
    }

    /// The folder of the live files of the store in `dir` (door.rs `live`): `dir` itself, or the generation folder
    /// that its record names after an upgrade in place (docs/DESIGN-UPGRADE.md B3). For tests and tools of this
    /// repo that look into the files of a store (`meta.json`, `traces/`, `wal/`, `spool/`): join the name onto this,
    /// never onto the store folder. It reads the record only; a folder with no record gives `dir`.
    pub fn live_folder(dir: impl AsRef<std::path::Path>) -> crate::Result<std::path::PathBuf> {
        crate::door::live(dir.as_ref())
    }

    /// `live_folder`, also of a store of an older number that this build upgrades in place (the S3 writer looks at the
    /// last commit of such a store before its upgrade).
    pub fn live_folder_of_any(dir: impl AsRef<std::path::Path>) -> crate::Result<std::path::PathBuf> {
        crate::door::live_or_source(dir.as_ref())
    }

    /// The store folder of an index folder: the folder above `traces/` when that one has the record of a store, else
    /// the folder itself.
    fn store_folder_of(dir: &std::path::Path) -> &std::path::Path {
        match dir.parent() {
            Some(up) if dir.file_name().is_some_and(|n| n == crate::store::TRACES_DIR) && up.join(crate::door::RECORD).exists() => up,
            _ => dir,
        }
    }

    /// The schema of both indexes of a store, with every field. The bench puts its own fields after these (and
    /// takes the store's fields of pieces where it has the same field).
    pub fn store_schema() -> tantivy::schema::Schema {
        crate::span::schema()
    }

    /// Makes the document of a span as the writer makes it when it cuts no text, but for the trace number
    /// (`trace_num`), which the writer adds. The schema can have more fields than the store's.
    pub struct SpanDocs(crate::span::Fields);

    impl SpanDocs {
        pub fn new(schema: &tantivy::schema::Schema) -> crate::Result<SpanDocs> {
            crate::span::Fields::new(schema).map(SpanDocs)
        }

        /// The depth rule of a span (`Span::check_depth`) first, as `Store::add` asks it: a refused span is let go
        /// level by level.
        pub fn doc(&self, mut span: crate::Span) -> crate::Result<tantivy::TantivyDocument> {
            if let Err(e) = span.check_depth() {
                [span.attributes.take(), span.events.take()].into_iter().flatten().for_each(crate::json::drop_flat);
                return Err(e);
            }
            span.normalize();
            Ok(self.0.to_doc(span, [None, None])?.0)
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("index: {0}")]
    Index(tantivy::TantivyError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid span: {0}")]
    InvalidSpan(String),
    #[error("invalid query: {0}")]
    InvalidQuery(String),
    /// A mask policy with a wrong rule (`Options::mask`): the store does not open.
    #[error("invalid mask policy: {0}")]
    InvalidMask(String),
    #[error("store is read-only")]
    ReadOnly,
    /// The store has an older format that this build upgrades in place (`magpiedb::upgrade`). The open changed
    /// nothing. `what`: the file that holds the number. `kind`: what the upgrade does ("rebuild": every span and
    /// score is read and written again).
    #[error("{what}: this store has format version {from}, and this build of magpiedb works with format version {to}. It needs an upgrade in place (a {kind}) before this build opens it: `magpie-server upgrade --check --dir <store folder>` says what it takes, `magpie-server upgrade --dir <store folder>` does it (the library: `magpiedb::upgrade`). The build that wrote the store still opens it. Nothing was changed.")]
    NeedsUpgrade { what: String, from: u32, to: u32, kind: &'static str },
}

impl Error {
    /// Is this the error of a disk with no room: a write that the system refused for space or a quota, or a write
    /// that the reserve of the store refused (`DISK_FULL`, `Options::min_free_bytes`)?
    pub fn disk_full(&self) -> bool {
        space::disk_full(self)
    }
}

impl From<tantivy::TantivyError> for Error {
    /// A text that matches too many words fails while the query runs (contains.rs): an invalid query.
    fn from(e: tantivy::TantivyError) -> Error {
        contains::limit_error(&e).or_else(|| packs::limit_error(&e)).unwrap_or(Error::Index(e))
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Serde: `null` reads as the default value, like a missing field. JSON callers (Node, HTTP, Python) send `null` for
/// "not set"; use it with `#[serde(default, deserialize_with = "crate::null_default")]` on fields that are not `Option`.
pub(crate) fn null_default<'de, D: serde::Deserializer<'de>, T: Default + serde::Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    <Option<T> as serde::Deserialize>::deserialize(d).map(Option::unwrap_or_default)
}
