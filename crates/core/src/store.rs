//! Opening a store, writing spans and scores, committing.
//!
//! A store is two Tantivy indexes. The spans are in the store folder. The trace summaries and the scores are in
//! `traces/`, a small second index. Summaries and scores are replaced often; in their own index, replacing one
//! never leaves a deleted document in a span segment. That matters: a merge copies the compressed text of a
//! segment with no deleted documents as it is, but must decompress and compress again all the text of a segment
//! that has one (FINDINGS F18).
//!
//! A read-only store follows the writer's commits with both indexes at one commit (`Follow`). It can be opened on
//! any two Tantivy folders (`Store::open_on`), for example folders that read S3 by range (docs/S3.md).

use std::collections::{hash_map, BTreeSet, HashMap, HashSet};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::{Relaxed, SeqCst}};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use hashbrown::HashTable;
use serde::{Deserialize, Serialize};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, EnableScoring, Query, TermQuery, TermSetQuery, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::store::{Compressor, SharedBlocks, ZstdCompressor};
use tantivy::schema::Value;
use tantivy::directory::{Directory, RamDirectory, WatchCallback, WatchHandle};
use tantivy::index::{IndexMeta, SegmentComponent, SegmentId};
use tantivy::{
    DocAddress, DocId, DocSet, Executor, Index, IndexReader, IndexSettings, IndexSortByField, IndexWriter, Order, ReloadPolicy, Searcher, SegmentReader, TantivyDocument, Term,
    TERMINATED,
};

use crate::plan::{adopt, keep, plan, trial, CutText, Here, Planned, Tables, Trial, MAX_PIECE, TABLE_LIMIT};
use crate::dir::{IndexDir, Pinned};
use crate::packed::{Cache as PackedCache, Packed};
use crate::merge::{committed_of, segment_times, Cap, CappedMerges};
use crate::query::{stored_texts, time_range, NumSet, Of, Want};
use crate::rollup::{self, Delta, RowKey, Totals, HOUR_MS};
use crate::mask::{Mask, MaskCounts, MaskPolicy};
use crate::seen::{Marks, Seen, SEEN_BYTES};
use crate::session::{self, Part};
use crate::prices::Prices;
use crate::span::{f, schema, Fields, DOC_COMMIT, DOC_SCORE, DOC_SESSION, DOC_TRACE, SCHEMA_VERSION};
use crate::trace::{committed_facts, next_trace_num, trace_doc, trace_nums, trace_nums_counted, Running, Source, SpanFact, Summary, KEPT_PREVIEW_CHARS};
use crate::wal::{Appended, Bad, Op, OpRef, Place, ReadBack, Record, Ref, Replayed, Wal, DAMAGED};
use crate::bulk::Bulk;
use crate::one_span::{OneSpan, DELETE_BYTES};
use crate::{switch, tokenizer, Error, Result, Score, Span};

mod ahead;
mod delete;
mod known;
pub(crate) mod pack_again;
pub(crate) mod pack_job;
pub(crate) mod publish;
pub use publish::PackStatus;
pub(crate) mod upgrade;
pub use delete::{DeleteReport, DeleteTraces, PurgeReport};

/// Doc store compression: how a writer packs the stored spans.
///
/// A writer uses it for the files it writes. A store that is opened with another value keeps its old files as they are
/// (each file says how to read it); new files, and merges that rewrite spans, use the new value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Compression {
    Lz4,
    /// zstd with this level (1 to 22).
    Zstd(i32),
}

/// What a write that returned survives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// No write log. A crash loses what was written after the last commit. The fastest; for bulk loads that can
    /// be run again.
    ///
    /// A write is stored when a later `commit` or `close` has returned `Ok`. An error of the disk can come there, after
    /// `write` returned. A store that is dropped tells no error, so call one of the two before the source of a load goes.
    None,
    /// The write is in the log, in the operating system's memory. It survives a crash of the process, not a
    /// crash of the machine.
    Os,
    /// The write is in the log on disk before `write` returns. It survives a crash of the machine.
    Disk,
}

/// What an open does with a store of an older format that this build upgrades in place (`Options::upgrade`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Upgrade {
    /// The open fails with `Error::NeedsUpgrade` and changes nothing. A person runs the upgrade (`magpie-server
    /// upgrade`, `magpiedb::upgrade::run`), which keeps the old files until its finalize.
    #[default]
    Never,
    /// An open for WRITING runs the upgrade first, then opens the store. The old files are removed right after the
    /// upgrade: there is no way back but a copy that the user made before. A read-only open never upgrades: it
    /// fails with `Error::NeedsUpgrade`.
    Auto,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub durability: Durability,
    /// Commit this long after the first write that is not yet committed, so new spans become searchable on
    /// their own. None: no timer. The store then commits when `commit` is called, and when `max_queued_bytes`
    /// of spans are indexed but not committed.
    pub commit_interval: Option<Duration>,
    /// `write` waits when this many bytes of spans are accepted but not yet indexed. Default 256 MiB.
    ///
    /// A commit is also made when this many bytes are handed to the index but not yet committed. Together the two bound
    /// the memory of the write path to about 2 to 3 times this value plus `writer_heap_bytes`.
    ///
    /// One write larger than this value is taken whole: it waits until the queue is empty and goes in alone. With such
    /// writes the bound is about 3 times the larger of this value and the largest write, plus `writer_heap_bytes`.
    ///
    /// The open after a hard stop applies the write log one record after the other and commits by the same rule, so it
    /// has the same bound.
    ///
    /// What counts:
    ///
    /// - A queued span: its input, its output and its error, plus 4 KB.
    /// - A span that waits for its commit: the same three texts, 512 bytes, and the first 200 characters of its input
    ///   and of its output, which the writer holds until the commit.
    /// - A score, in both: its texts plus 256 bytes. So `write_scores` waits as `write` does.
    /// - A `delete_trace` that waits for its commit: 4 KB. Nothing in the queue.
    ///
    /// Not counted: the attributes and the events of a span.
    ///
    /// A bulk load has its own budget, `load_memory_bytes`: while a load runs the store commits by that budget, and
    /// more than this value can wait for a commit.
    // 512 bytes: `FACT_BYTES`; 200 characters: `KEPT_PREVIEW_CHARS`; a score: `SCORE_BYTES`; the three texts:
    // `span_texts`; a delete: `TRACE_DELETE_BYTES`. The bound with a large write: the queue holds at most the larger of the two, and what waits for a
    // commit is under this value plus one write (the commit comes after the write that reaches it). ANU-77, F178.
    // Attributes and events: ANU-81.
    pub max_queued_bytes: usize,
    /// Memory the writer may use before it flushes a segment. Not a hard cap on process memory (F9).
    pub writer_heap_bytes: usize,
    /// Threads that build the index. More threads write faster on many-core machines.
    pub indexing_threads: usize,
    /// How many merges of the span index can run at once: its merge threads.
    ///
    /// None (the default): a quarter of the CPUs, at least 4 and at most 16. That is 4 up to 19 CPUs, and 8 on 32. The
    /// traces index gets half as many, at least 1. Values over 64 count as 64; 0 counts as 1.
    ///
    /// Each is a thread of the store for as long as it is open: a process with many stores sets fewer (the tenant
    /// stores of `magpie-server`: 2).
    // ANU-91, `default_merge_threads`. At least 4: Tantivy's default, which every store had before.
    // `internals::store_threads` counts them. The tenant stores: ANU-51.
    pub merge_threads: Option<usize>,
    pub compression: Compression,
    /// Stored spans are compressed in blocks of about this many bytes (before compression). Default 1,048,576.
    ///
    /// A bigger block makes the store smaller, because one block holds more text that repeats. The cost: to read one
    /// span, its whole block is decompressed. Like `compression`, a writer uses it for the files it writes; old files
    /// stay as they are.
    ///
    /// Measured (`docs/FINDINGS.md` F50): the default with zstd level 9 takes 9 to 42% less disk than 16,384 with zstd
    /// 3, at the same write speed. A read of one whole trace takes 0.3 to 0.5 ms; with 16,384 it took 0.005 to 0.14 ms.
    ///
    /// This value and the level of `compression` are for the stored spans only. The traces index (summaries, scores,
    /// session rows) always has small blocks. The previews of a trace list (up to 200 characters) and of a session list
    /// come from there. The previews of a span search read the stored spans.
    // 16,384 is Tantivy's default. The blocks and the level of the traces index: `TRACES_DOC_STORE`.
    pub docstore_block_bytes: usize,
    /// Keep every segment sorted by trace, so the spans of a trace sit together on disk even when many traces
    /// are written at the same time. Costs write and merge speed. Chosen when the store is created.
    pub cluster_by_trace: bool,
    /// A segment with more span text than this is not merged again, and no merge makes a segment of more than
    /// twice this size (`merge.rs`). Bigger segments make queries a little faster and merges much more costly.
    pub final_segment_bytes: u64,
    /// How many spans of recently written traces the writer remembers. Default 500,000.
    ///
    /// A commit makes the summary of each trace it touched; for a remembered trace it does not read the index to do so.
    /// A trace with more spans than this is never remembered: each commit that touches it reads all its spans back from
    /// the index.
    ///
    /// Memory: about 450 bytes per span with short ids and names, and per trace its two previews, at most 200
    /// characters each.
    // 450 bytes: `tests::cache_memory`. The previews: `KEPT_PREVIEW_CHARS`.
    pub trace_cache_spans: usize,
    /// The memory a bulk load may use, in bytes.
    ///
    /// None (the default): a quarter of the memory of the machine or of its container, at most 2 GiB, and at most 8
    /// times `max_queued_bytes` and `writer_heap_bytes` together.
    ///
    /// A store that takes 32 MB of spans with no commit in between builds its segments on several threads side by side
    /// (three of four CPUs, at most 16), and goes back to one thread at the first pause. This value decides how many
    /// threads, and how large their parts are.
    ///
    /// It is one thread, always, with one of these:
    ///
    /// - a value of 0
    /// - fewer than 4 CPUs
    /// - less than about 1.2 GB, with the other options as they are
    ///
    /// While a load runs, the timer of `commit_interval` waits for a pause, at most 10 seconds (longer only when
    /// `commit_interval` is longer). The store also commits after about 700 MB of text (with 2 GiB; 1 GiB at most). The
    /// merges wait for the end of the load.
    ///
    /// The value holds all that the store has in memory during the load, its queue and its caches too, but not the
    /// files that the system maps.
    // bulk.rs, ANU-131. The threads live only while a load runs (`internals::store_threads` does not count them).
    pub load_memory_bytes: Option<usize>,
    /// Open without a writer. Many read-only processes can open one store; they see new commits within ~0.5 s.
    pub read_only: bool,
    /// Keep spans this long. None (the default): keep everything.
    ///
    /// The writer calls `Store::drop_before` with the time `now - retention` (the clock of this machine) when the store
    /// opens and then every 10 minutes. A drop commits, also with `commit_interval: None`.
    ///
    /// The cutoff is a whole hour, so while the store is open a span is gone at most 1 hour and 10 minutes after it got
    /// too old (plus the time of the drop).
    pub retention: Option<Duration>,
    /// Called after each drop of `retention` that removed a span, with the report of the drop. None (the default): no
    /// call.
    ///
    /// It runs on the writer thread of the store, after the commit of the drop, and every write waits behind it. So it
    /// must be quick, and it must not call the store. A panic in it is caught and changes nothing.
    ///
    /// It is not called for a drop that an open applies again from the write log (the machine stopped in the middle of
    /// it).
    pub on_retention_drop: Option<OnRetentionDrop>,
    /// A price table. None (the default): a span has the cost it comes with, or none.
    ///
    /// With one, `write` and `upsert` compute the cost of a span that has a model of the table and tokens and comes
    /// with no cost, and store it with the span (`cost_computed`).
    ///
    /// The cost is computed once: a new table changes the cost of new spans only.
    pub prices: Option<Prices>,
    /// Mask private data. None (the default): nothing is masked, and a write does no extra work.
    ///
    /// With a policy, `write`, `upsert` and `write_scores` replace every match of its rules before the write goes into
    /// the write log, so no file of the store holds the original text.
    ///
    /// - Masked: `input`, `output`, `error`, every string value in `attributes` and `events` (all depths), and the
    ///   `label` and `comment` of a score.
    /// - Not masked: ids, `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers.
    ///
    /// A policy with a wrong rule fails `open`, never a write. A new policy changes new writes only.
    pub mask: Option<MaskPolicy>,
    /// Store a repeated piece of a long text once (a pointer). Default true; `false` writes every text whole.
    ///
    /// A text that has at least 1 KB, and at least a sixteenth of its bytes, in common with other texts of the same
    /// trace and hour is cut into pieces of about 1 KB. A piece that an earlier span of them holds is stored once.
    ///
    /// The writer may also cut a new text of a kind that often repeats. The other texts are written whole.
    ///
    /// Every read gives the whole text back. Not a part of the file format: a store opens with either value, and the
    /// pointers it already has are read either way.
    ///
    /// What it costs and where it stops:
    ///
    /// - Memory for the pieces of the open traces: at most 128 MiB for a store.
    /// - Memory of the texts that were seen: at most 64 MiB for all stores of the process together, plus 64 KiB for
    ///   each open store (100 stores: 70.25 MiB).
    /// - Both are empty at each open and after 15 minutes with no write. Then the first copy of a text is whole again.
    /// - Memory for text searches: at most 64 MiB for a store, taken when a search needs it, until the store closes.
    /// - When a text that others point to is replaced by another text, the texts of its trace and hour can be written
    ///   whole again. New texts of that hour then stay whole.
    // ANU-72, docs/DESIGN-PIECES.md, F68; which texts are cut: `seen.rs`, F168. An hour that is written whole again is
    // PLAIN (3.7). A trace whose tables the writer does not remember is loaded from the last commit at its next text that
    // repeats, when the store can pay for it (load.rs, D678); else its new texts are whole. The memory: D676 to D680.
    //
    // On by default since 2026-12-27 (D710). False by default only in a build with the test feature
    // `pieces-off-default`, which no release has.
    pub pieces: bool,
    /// The free space that writes leave on the volume of the store, in bytes.
    ///
    /// None (the default): 5% of the volume, at least 16 MiB and at most 1 GiB. `Some(0)`: no reserve. On a system with
    /// no `statvfs` there is none.
    ///
    /// `write`, `upsert` and `write_scores` are refused, before anything is written, while the volume has less free
    /// space than this plus the room that the accepted writes still need for their commit. The error is an I/O error of
    /// the kind `StorageFull` whose text starts with `DISK_FULL:`. A write passes again when there is room.
    ///
    /// Everything else still works there: queries, commits, `delete_trace`, `delete_traces`, `drop_before`, the
    /// retention, `purge_deleted`, and an open with its replay. A merge starts only when there is room for its output
    /// too.
    // Why (space.rs; docs/agent-storage.md "A full disk"): a store that fills its disk fails in the middle of a write,
    // and only a new open goes on from there.
    pub min_free_bytes: Option<u64>,
    /// A second home for the write log (`LogSink`). None (the default): no sink, no extra work.
    ///
    /// The store gives the sink the exact bytes of every record it appends to its log, in order, with no gap. `write`,
    /// `upsert`, `write_scores`, `delete_trace`, `delete_traces` and `drop_before` return success only after the sink
    /// has their record, with `Durability::Os` and `Durability::Disk` alike (the deletes and the drop after their
    /// commit too).
    ///
    /// - An error of the sink fails the store (`Health::Failed`).
    /// - A drop of the `retention` timer goes to the sink in its place, and nobody waits for it.
    /// - At the open the sink says what it holds (`LogSink::start`). The open gives it every record of the log that it
    ///   lacks before it returns. Each log file stays until the sink has its records.
    /// - A read-only open calls no sink.
    /// - It takes one more thread per store while the store is open.
    ///
    /// The open is refused with a sink that is ahead of the log, with a sink that has a gap before the oldest record of
    /// the log, and with `Durability::None`: with no log, some writes have no record.
    // sink.rs, ANU-122.
    pub log_sink: Option<Arc<dyn crate::LogSink>>,
    /// The bytes of records that wait for the log sink (appended, and `LogSink::keep` has not returned for them):
    /// at this many a new write waits, as it waits for `max_queued_bytes`. A record larger than this goes in alone.
    /// Only with a `log_sink`.
    pub max_sink_bytes: usize,
    /// Refuse a write log that is not whole. Default false.
    ///
    /// On: every record must be whole with a good checksum, and above the last commit the record numbers must go on by
    /// exactly 1 (from one file to the next too). Anything else is an error of the open, which names the file, and
    /// nothing is changed.
    ///
    /// It is for a folder whose log files were written whole from a copy (a log sink's bytes).
    ///
    /// Off: a damaged record ends its file, and a number out of order ends the replay. That is the rule for the torn
    /// tail of a crash: a store comes back after a power cut with the accepted writes up to the damage.
    pub strict_log: bool,
    /// What an open does with a store of an older format (`Upgrade`).
    ///
    /// - `Never` (the default): the open fails with `Error::NeedsUpgrade` and changes nothing.
    /// - `Auto`: an open for writing upgrades first, and removes the old files.
    ///
    /// An upgrade is a decision. The store takes no writes while it runs, it needs room for a second copy, and from its
    /// publish on the build that wrote the store refuses it.
    pub upgrade: Upgrade,
    /// The tight pack (ANU-157, docs/pack-design.md section 11): the texts of a trace go into a pack when each of
    /// its spans started longer ago than this. None (the default): no pack is made, the store has no pack thread
    /// and no folder `packs/`; the packs that the store has stay readable. 0 is refused by the open: it would pack each
    /// run as soon as no write came to it for an hour, and a run that is still open is written again later.
    pub pack_after: Option<Duration>,
    /// Called when a pack job of `pack_after` failed, or the work that makes a pack again, with the reason
    /// (`PackStatus::last_error`). None (the default): no call. Nothing of the store changed, and the work is tried again.
    ///
    /// It runs on the thread of the pack jobs. It must not close the store. A panic in it is caught and changes nothing.
    pub on_pack_error: Option<OnPackError>,
    /// The work limit of a search in packs (docs/pack-design.md 8.4): the most plain bytes
    /// of pack frames that ONE call opens to look at text. A call over it is refused (`Error::InvalidQuery`), never
    /// answered in part. Start value: `PACK_SCAN_BYTES`, 2 GiB.
    pub pack_scan_bytes: u64,
}

/// The start value of `Options::pack_scan_bytes` (docs/pack-design.md 8.4; the final value is OPEN until the timed
/// run of gate 10).
pub const PACK_SCAN_BYTES: u64 = 2 << 30;

/// The work limit of the views of a store with these options.
fn pack_scan_of(opts: &Options) -> u64 {
    opts.pack_scan_bytes
}

// (A panic of `on_retention_drop` is caught on the writer thread, after the drop is done.)
// `Options` was `UnwindSafe` and `RefUnwindSafe` before it held a sink, and callers depend on it (`catch_unwind`
// around `Store::open`, bench/tenants). A `dyn LogSink` is neither, by itself. The store never lets a panic of the
// sink cross into its own state: a panic of `keep` is caught on the thread of the sink, and the store fails (sink.rs);
// a panic of `start` is caught on the thread of the caller of `Store::open`, and the open fails (`sink_start`), before
// the log is read. So the options stay both, and a sink needs no `RefUnwindSafe` (a client of a bucket often is not).
impl std::panic::UnwindSafe for Options {}
impl std::panic::RefUnwindSafe for Options {}

impl Default for Options {
    fn default() -> Self {
        Options {
            durability: Durability::Disk,
            commit_interval: Some(Duration::from_millis(500)),
            max_queued_bytes: 256 << 20,
            writer_heap_bytes: 256 << 20,
            indexing_threads: 1,
            merge_threads: None,
            // zstd: 17 to 29% less disk than LZ4 on the benchmark, same query times (FINDINGS F15). Level 9 with
            // blocks of 1 MB: 9 to 42% less disk than level 3 with 16 KB blocks, the same write speed (F46, F50).
            compression: Compression::Zstd(9),
            docstore_block_bytes: 1 << 20,
            cluster_by_trace: false,
            final_segment_bytes: 1 << 30,
            trace_cache_spans: 500_000,
            load_memory_bytes: None,
            read_only: false,
            retention: None,
            on_retention_drop: None,
            prices: None,
            mask: None,
            pieces: testing::pieces_default(),
            min_free_bytes: None,
            log_sink: None,
            max_sink_bytes: 256 << 20,
            strict_log: false,
            upgrade: Upgrade::Never,
            pack_after: None,
            on_pack_error: None,
            pack_scan_bytes: PACK_SCAN_BYTES,
        }
    }
}

/// What `Store::health` says: can the store take writes?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    /// It takes writes.
    Ok,
    /// The volume is under the reserve (`Options::min_free_bytes`): new spans and scores are refused, everything
    /// else works. `free`: the free bytes of the volume; `min`: the reserve.
    LowSpace { free: u64, min: u64 },
    /// The writer failed, for this reason: every write is refused, and queries answer from the last commit, until
    /// the store is closed and opened again. No accepted write is lost: the open applies the write log again.
    Failed(String),
    /// The store was opened read-only.
    ReadOnly,
}

/// Stored in every commit, next to the list of live segments (Tantivy's meta.json). So the format version and
/// the segment list always change together.
#[derive(Serialize, Deserialize)]
struct CommitInfo {
    format: String,
    schema_version: u32,
    /// The last write-log record that this commit holds.
    #[serde(default)]
    wal_seq: u64,
    /// Text bytes and count of the spans written lately (`Writer::text_bytes`, `Writer::spans`): the store knows
    /// its span size, and so its merge limit, right after it opens.
    #[serde(default)]
    text_bytes: u64,
    #[serde(default)]
    spans: u64,
    /// The number that the next new piece of a text gets (`Writer::next_piece`, ANU-72). One counter for the
    /// store: a number is never used again, also after a delete.
    #[serde(default)]
    next_piece: u64,
    /// A bulk load left segments that nobody has joined yet (`Writer::join_due`, D606): a writer that opens the store
    /// does it. Left out when it is not so: the payload of a store with no load is that of 0.1.0.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    after_load: bool,
    /// The tight pack (ANU-157, docs/pack-design.md section 4): the packs of the store, by id, and the id that the
    /// next one gets (never used again). In the payload of the SPAN index only; every later commit carries the list
    /// on. Both are left out when there is no pack: the payload of a store with no pack has the bytes it had
    /// (D-pack-3-3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    packs: Vec<crate::packs::Named>,
    #[serde(default, skip_serializing_if = "no_pack_yet")]
    next_pack: u64,
}

fn no_pack_yet(next: &u64) -> bool {
    *next == 0
}

/// Spans of one trace written since the last commit.
#[derive(Default)]
struct PendingTrace {
    facts: Facts,
    /// Span ids written with `upsert`: their versions in the index are gone after the commit. True: a version there may
    /// own pieces that no table knows, and the commit looks if a span that stays points to them (row 2 of 3.7,
    /// `Writer::prove`).
    replaced: HashMap<String, bool>,
    /// The trace was deleted since the last commit: nothing in the index counts.
    reset: bool,
    /// The summary in the traces index may not match the spans (`repair`): delete it even if no span is left.
    stale: bool,
    /// The trace's number (`Writer::number`). 0: not given yet.
    num: u64,
    /// The trace had no summary in the index when it got its number, so no span there either.
    new: bool,
    /// The dirty hours of the trace (docs/DESIGN-PIECES.md 3.7; an hour is `started_at.div_euclid(HOUR_MS)`): the
    /// commit deletes every document of the trace and hour and writes each again, whole (`Writer::rebuild`). From
    /// its mark on, a write to the hour is not given to the index: the rebuild adds it. Several marks of one hour
    /// are one entry and one rebuild. The value: the pending spans of the hour that the index had been given before
    /// the mark (`mark`), a count for the tests. A `delete_trace` makes a new `PendingTrace`, so its marks go.
    dirty: std::collections::BTreeMap<i64, usize>,
    /// The tables of the trace when it shares (docs/DESIGN-PIECES.md 3.4): from the first write of this commit on,
    /// moved here from the cache (`Facts::tables`), and back at the commit. None: the trace is PLAIN for its new
    /// writes (it was not in the cache, or the store makes no pieces).
    tables: Option<Tables>,
    /// The first write of this commit took the tables from the cache, or made them for a new trace (`tables`).
    decided: bool,
    /// This commit tried to load the tables (`Writer::load`): not a second time.
    tried: bool,
    /// The spans of the trace in the last commit, and the writes of this one: as many writes as spans, and the trace
    /// may be sent again whole (`Writer::apply`). A guess: no answer hangs on it.
    stored: u64,
    writes: u64,
}

/// Marks the hour in `PendingTrace::dirty`, before the span whose write makes the mark is one of `facts`.
fn mark(dirty: &mut std::collections::BTreeMap<i64, usize>, facts: &Facts, hour: i64) {
    dirty.entry(hour).or_insert_with(|| facts.iter().filter(|x| x.started_at.div_euclid(HOUR_MS) == hour).count());
}

/// A trace with at least this many spans gets an index of its span ids and a running summary (`Big`). A smaller
/// trace has neither: a look at each of its spans is cheap, and the two would cost memory for every small trace.
const BIG_TRACE_SPANS: usize = 256;

/// The spans of one trace: the ones in the last commit (in the cache), or the ones written since (`PendingTrace`).
///
/// For a big trace, a batch of spans costs the same whether the trace has 1,000 spans or 100,000: an `upsert`
/// finds the old version of its span by id, and a commit moves the summary by the spans that went and came. Before,
/// each `upsert` passed over the spans the trace had and each commit over all of them: for a trace written in small
/// batches, work in the order of its span count squared (ANU-64).
#[derive(Default)]
struct Facts {
    /// The spans in the order they came. None: a span that went from a big trace (the places of the others stay).
    slots: Vec<Option<SpanFact>>,
    /// The spans that are there.
    len: usize,
    big: Option<Box<Big>>,
    /// Of the summary that `summary` made last. For a trace in the cache: as the last commit has it.
    last: Option<Last>,
    /// The tables of a trace that shares (3.4), while it is in the cache. A trace with none is PLAIN.
    tables: Option<Tables>,
}

/// What the next commit needs of the summary of the last one.
#[derive(Debug, PartialEq)]
struct Last {
    started_at: i64,
    session: Option<String>,
    /// The spans that gave the input preview and the output preview. With their texts for a trace in the cache
    /// (`Facts::keep_texts`): a commit that leaves such a span as it is takes the text from here, and reads no
    /// stored span.
    texts: [Option<Source>; 2],
}

struct Big {
    /// The places in `slots` of the spans that are there, by the hash of the span id. The ids are not kept twice:
    /// a table with its own copy of each id cost 145 to 210 bytes more per span (`tests::cache_memory`).
    places: HashTable<usize>,
    hasher: RandomState,
    /// The running summary of exactly the spans that are there.
    sum: Running,
}

fn id_at(slots: &[Option<SpanFact>], place: usize) -> &str {
    slots[place].as_ref().map_or("", |x| x.span_id.as_str())
}

impl Facts {
    /// `big_from`: `Writer::big_from`.
    fn of(list: impl IntoIterator<Item = SpanFact>, big_from: usize) -> Facts {
        let mut f = Facts::default();
        list.into_iter().for_each(|x| f.push(x, big_from));
        if f.big.is_some() {
            // The running summary of a big trace, from all its spans: `push` counted the ones up to `big_from`.
            testing::work(2, f.len.saturating_sub(big_from.max(1)));
        }
        f
    }

    /// The facts of a load (gate 3d): its list is the slots (no copy), its running summary is the one of a big
    /// trace, and the summary of the last commit (`last`) comes from it.
    fn of_loaded(slots: Vec<Option<SpanFact>>, sum: Running, big_from: usize) -> Facts {
        let len = slots.len();
        let mut f = Facts { slots, len, ..Default::default() };
        testing::work(2, len);
        if len >= big_from.max(1) {
            let hasher = RandomState::new();
            f.big = Some(Box::new(Big { places: places_of(&f.slots, &hasher), sum, hasher }));
            f.summary();
        } else {
            let sm = sum.summary(|id| f.copies(id));
            f.last = sm.map(|s| Last { started_at: s.started_at, session: s.session, texts: [s.input, s.output] });
        }
        f
    }

    fn push(&mut self, x: SpanFact, big_from: usize) {
        if let Some(b) = &mut self.big {
            let Big { places, hasher, sum } = &mut **b;
            sum.add(&x);
            let slots = &self.slots;
            places.insert_unique(hasher.hash_one(x.span_id.as_str()), slots.len(), |p| hasher.hash_one(id_at(slots, *p)));
        }
        self.slots.push(Some(x));
        self.len += 1;
        if self.big.is_none() && self.len >= big_from.max(1) {
            testing::work(2, self.len);
            let hasher = RandomState::new();
            self.big = Some(Box::new(Big { places: places_of(&self.slots, &hasher), sum: Running::of(self.iter()), hasher }));
        }
    }

    /// The spans that `has` or `take` look at to find a span id.
    fn looks(&self) -> usize {
        if self.big.is_some() { 1 } else { self.slots.len() }
    }

    fn has(&self, span_id: &str) -> bool {
        match &self.big {
            Some(b) => b.places.find(b.hasher.hash_one(span_id), |p| id_at(&self.slots, *p) == span_id).is_some(),
            None => self.iter().any(|x| x.span_id == span_id),
        }
    }

    /// Takes out every span with this id (several only when `write` gave the same span id twice), in the order
    /// they came.
    fn take(&mut self, span_id: &str) -> Vec<SpanFact> {
        let mut gone = Vec::new();
        match &mut self.big {
            None => self.slots.retain_mut(|s| {
                let hit = s.as_ref().is_some_and(|x| x.span_id == span_id);
                if hit {
                    gone.extend(s.take());
                }
                !hit
            }),
            Some(b) => {
                let hash = b.hasher.hash_one(span_id);
                let mut at = Vec::new();
                while let Ok(e) = b.places.find_entry(hash, |p| id_at(&self.slots, *p) == span_id) {
                    at.push(e.remove().0);
                }
                at.sort_unstable();
                for place in at {
                    let x = self.slots[place].take().expect("the table holds only places of spans that are there");
                    b.sum.remove(&x);
                    gone.push(x);
                }
                // A hole holds the memory of a span. When there is one hole for 8 spans, the holes go: the order
                // stays, the places are made again. A pass over the trace, once per that many spans that went.
                let live = self.len - gone.len();
                if self.slots.len() > live + live / 8 + 16 {
                    testing::work(1, self.slots.len());
                    self.slots.retain(Option::is_some);
                    b.places = places_of(&self.slots, &b.hasher);
                }
            }
        }
        self.len -= gone.len();
        gone
    }

    fn iter(&self) -> impl Iterator<Item = &SpanFact> {
        self.slots.iter().flatten()
    }

    /// Every span with this span id: copies (`write` twice). Asked by the summary only for copies with one start
    /// (`Running::summary`), so never in a store with no copies. A small trace: a look at each span.
    fn copies(&self, span_id: &str) -> Vec<&SpanFact> {
        match &self.big {
            Some(b) => b.places.iter_hash(b.hasher.hash_one(span_id)).filter_map(|p| self.slots[*p].as_ref()).filter(|x| x.span_id == span_id).collect(),
            None => self.iter().filter(|x| x.span_id == span_id).collect(),
        }
    }

    /// Keeps the spans that `keep` says, with a pass over all of them.
    fn retain(&mut self, keep: impl Fn(&SpanFact) -> bool, big_from: usize) {
        let tables = self.tables.take();
        *self = Facts::of(std::mem::take(&mut self.slots).into_iter().flatten().filter(|x| keep(x)), big_from);
        self.tables = tables;
    }

    /// The facts of the spans that start in `hour`: their documents were written whole by a rebuild (3.7): their
    /// piece part is "no piece".
    fn plain_hour(&mut self, hour: i64) {
        for x in self.slots.iter_mut().flatten().filter(|x| x.started_at.div_euclid(HOUR_MS) == hour) {
            x.pieces = Some(Box::new([(0, 0); 2]));
        }
    }

    /// The summary of the spans that are there. None: no span.
    ///
    /// A small trace: from all its spans. A big trace: the running summary. If a span that went left it not known
    /// (`Running::exact`), it is made again from all the spans: the one pass over a whole big trace that is left
    /// (an `upsert` of the span with the earliest start, with a later start, is a case).
    fn summary(&mut self) -> Option<Summary> {
        if let Some(b) = &mut self.big {
            if !b.sum.exact() {
                testing::work(2, self.len);
                b.sum = Running::of(self.slots.iter().flatten());
            }
        }
        let copies = |id: &str| self.copies(id);
        let sm = match &self.big {
            Some(b) => b.sum.summary(copies),
            None => {
                testing::work(2, self.len);
                Running::of(self.iter()).summary(copies)
            }
        };
        self.last = sm.as_ref().map(|s| Last { started_at: s.started_at, session: s.session.clone(), texts: [s.input.clone(), s.output.clone()] });
        sm
    }

    /// The summary of this commit has its texts now: keep them for the next commit.
    fn keep_texts(&mut self, sm: &Summary) {
        if let Some(l) = &mut self.last {
            l.texts = [sm.input.clone(), sm.output.clone()];
        }
    }

    /// The commit is done. The spans from place `from` on came with it: the index holds their texts now, the facts
    /// let go of their copies, or the cache would hold two previews for every span it remembers. (The spans before
    /// `from` let go of theirs in the commit they came with.)
    fn forget_texts(&mut self, from: usize) {
        for x in self.slots[from..].iter_mut().flatten() {
            x.texts = None;
        }
    }

    /// Bytes it holds, an upper bound by capacity (`testing::CACHE_HELD`; the charge of a load, D249). Not its tables.
    fn bytes(&self) -> usize {
        let big = self.big.as_ref().map_or(0, |b| size_of::<Big>() + crate::load::table_bytes(b.places.capacity(), size_of::<usize>()) + b.sum.heap_bytes());
        let of = |s: &Source| s.span_id.capacity() + s.text.as_ref().map_or(0, String::capacity) + s.tie.as_ref().map_or(0, |t| size_of::<crate::trace::Tie>() + t.fact.heap_bytes());
        let last = self.last.as_ref().map_or(0, |l| l.session.as_ref().map_or(0, String::capacity) + l.texts.iter().flatten().map(of).sum::<usize>());
        self.slots.capacity() * size_of::<Option<SpanFact>>() + self.iter().map(SpanFact::heap_bytes).sum::<usize>() + big + last
    }
}

/// The table of the places of the spans that are there.
fn places_of(slots: &[Option<SpanFact>], hasher: &RandomState) -> HashTable<usize> {
    let mut places = HashTable::with_capacity(slots.len());
    for (place, x) in slots.iter().enumerate() {
        if let Some(x) = x {
            places.insert_unique(hasher.hash_one(x.span_id.as_str()), place, |p| hasher.hash_one(id_at(slots, *p)));
        }
    }
    places
}

/// Phase D of a load (gate 3d, D281): its facts as the cache holds them, with the summary of the last commit
/// (`Facts::last`, as the commit makes it for a trace that is not in the cache), its tables, and the bytes charged
/// to `uncommitted_bytes` for them: what both hold, by capacity (D249).
fn publish(mut l: crate::load::Loaded, big_from: usize) -> (Facts, Tables, usize) {
    // Gate 6 (D-g6l-3, D349): the summary is made inside the lease of the load (with the tables, which are W's
    // own already, at least `Loaded::publish`). Then the lease goes back: the facts are the cache's from here on,
    // outside W like every cached fact (`trace_cache_spans` bounds them), and the tables pay for themselves in W.
    let lease = l.lease.take();
    let _in = crate::piece_memory::enter(crate::piece_memory::Phase::Load);
    let _marks = crate::load::probe::publishing(l.gen, lease.as_ref().map_or(0, crate::piece_memory::Lease::bytes));
    let facts = Facts::of_loaded(l.slots, l.sum, big_from);
    let bytes = facts.bytes() + l.tables.charged();
    debug_assert!(bytes <= l.peak, "a load holds {bytes} bytes, over the {} its admission counted", l.peak);
    drop(_marks);
    drop(lease);
    (facts, l.tables, bytes)
}

const _: () = assert!(size_of::<Big>() <= crate::load::BIG_BYTES, "the box of a big trace is counted as BIG_BYTES by a load");

/// The facts of the spans in the index, for recently written traces. Always equal to what the last commit holds.
#[derive(Default)]
struct FactCache {
    traces: HashMap<String, Cached>,
    spans: usize,
    clock: u64,
}

struct Cached {
    facts: Facts,
    num: u64,
    used: u64,
    /// What it counts against `Options::trace_cache_spans`: its spans, and an eighth of a span for each entry of its
    /// tables (docs/DESIGN-PIECES.md 11).
    weight: usize,
}

fn weight(facts: &Facts) -> usize {
    facts.len + facts.tables.as_ref().map_or(0, |t| t.entries() / 8)
}

impl FactCache {
    fn put(&mut self, trace_id: String, facts: Facts, num: u64) {
        self.clock += 1;
        let w = weight(&facts);
        self.spans += w;
        if let Some(old) = self.traces.insert(trace_id, Cached { facts, num, used: self.clock, weight: w }) {
            self.spans -= old.weight;
        }
    }
    fn take(&mut self, trace_id: &str) -> Option<Facts> {
        let c = self.traces.remove(trace_id)?;
        self.spans -= c.weight;
        Some(c.facts)
    }
    /// Forget every trace with a span that started before `cutoff`: a drop removes it or cuts it.
    fn forget_before(&mut self, cutoff: i64) {
        self.traces.retain(|_, c| c.facts.last.as_ref().is_some_and(|l| l.started_at >= cutoff));
        self.spans = self.traces.values().map(|c| c.weight).sum();
    }
    /// Forget every trace with one of these numbers: a delete removed it.
    fn forget_nums(&mut self, nums: &NumSet) {
        self.traces.retain(|_, c| !nums.contains(c.num));
        self.spans = self.traces.values().map(|c| c.weight).sum();
    }
    /// Forget the tables of these traces, and keep their facts: the bytes of the tables go back to W. Gives how many.
    fn forget_tables(&mut self, which: impl Fn(&String, &Cached) -> bool) -> u64 {
        let mut gone = 0;
        for (_, c) in self.traces.iter_mut().filter(|(id, c)| c.facts.tables.is_some() && which(id, c)) {
            c.facts.tables = None;
            let w = weight(&c.facts);
            self.spans -= std::mem::replace(&mut c.weight, w) - w;
            gone += 1;
        }
        gone
    }
    /// Forget the traces not used for the longest time, down to 3/4 of the limit.
    // ponytail: sorts all entries on each sweep; a sweep frees 1/4 of the cache, so it is rare. LRU list if it shows.
    fn shrink(&mut self, limit: usize) {
        if self.spans <= limit {
            return;
        }
        let mut by_age: Vec<(u64, String)> = self.traces.iter().map(|(id, c)| (c.used, id.clone())).collect();
        by_age.sort_unstable();
        for (_, id) in by_age {
            if self.spans <= limit / 4 * 3 {
                break;
            }
            self.take(&id);
        }
    }
}

/// The folder of the second index, inside the store folder.
pub(crate) const TRACES_DIR: &str = "traces";

/// Memory of the traces index writer. Summaries and scores are small documents.
const TRACES_HEAP_BYTES: usize = 64 << 20;
/// The average span size comes from this many spans, to twice as many: the last ones written (`Writer::text_bytes`).
const SIZE_WINDOW_SPANS: u64 = 1 << 20;
/// What a span handed to the index holds in memory until the next commit, besides its text: its summary fact. (The
/// fact also holds the previews of the span until then: they are counted by their own size, `SpanFact::text_bytes`.)
/// The 4 KB a queued span counts also covers its document, which the index takes over when the span is applied.
/// Counting those 4 KB here too made bulk loads of 1 KB spans commit five times too often (FINDINGS F21).
const FACT_BYTES: usize = 512;
/// What one score counts besides its texts (`score_bytes`): its numbers, and the names of the fields in its record
/// and in its document.
const SCORE_BYTES: usize = 256;
/// What one `delete_trace` counts for the commit by size: its entry of the pending traces and its delete in both
/// indexes, which stay until the commit. Measured: about 3.5 KB for each (`tests/write_memory.rs`, F178). The count had
/// nothing for it, so a store with no commit timer held any number of them in no commit (ANU-77).
const TRACE_DELETE_BYTES: usize = 4096;

/// The bytes of one score: its texts and `SCORE_BYTES`. A score counts them (or the bytes of its record in the
/// write log, when those are more) for the reserve of free space (`Store::room`), in the queue to the writer thread,
/// and in the index until its commit (`Writer::uncommitted_bytes`), as a span counts its bytes. (A score counted as
/// 256 bytes for the reserve, whatever its comment held, and as nothing once it was accepted: a batch of scores
/// with long comments could take the room of its own record and commit. The review of 99dd8a2, M2.)
fn score_bytes(s: &Score) -> usize {
    let texts = [&s.span_id, &s.session_id, &s.label, &s.source, &s.comment, &s.author_id, &s.eval_id];
    SCORE_BYTES + s.trace_id.len() + s.name.len() + texts.iter().map(|t| t.as_ref().map_or(0, String::len)).sum::<usize>()
}
/// The bytes of the texts of a span that the index holds until its commit: its input, its output and its error (three
/// text fields, indexed and stored). The queue to the writer thread and the count of what waits for a commit
/// (`Writer::uncommitted_bytes`) both count them, from here. (The count of a commit had no error: a store with no commit
/// timer held any amount of error text in no commit, and its memory grew with it. ANU-77, F178.) Not its attributes
/// and events: neither count has them (ANU-81).
fn span_texts(s: &Span) -> usize {
    s.input.len() + s.output.len() + s.error.as_ref().map_or(0, String::len)
}
/// What the reference of a pending span holds until the commit (`SpanFact::at`): 24 bytes, in a block of its own.
/// Only for a store that keeps references (docs/DESIGN-PIECES.md 3.10).
const REF_BYTES: usize = 32;

/// Both indexes at one commit. The writer puts a new pair here after it reloaded both, and a read-only store after
/// it loaded both at one commit (`Follow`), so a query that reads both (a join, a sum with rows and spans) never
/// mixes two commits (ANU-27).
/// What the readers of a store read: the span index and the traces index at one commit, and the packs that this commit
/// of the span index names (packs.rs; docs/pack-design.md 7.1). The three change in one step.
type Snapshot = Arc<Mutex<(Searcher, Searcher, Arc<crate::packs::Set>)>>;

/// Saved-sum rows the writer remembers between commits.
const ROW_CACHE: usize = 100_000;

/// What a commit changed in the traces index that the spans cannot tell again. Kept in the commit record, so that
/// `Writer::repair` can take the commit back after a crash between the two commits.
#[derive(Serialize, Deserialize, Default)]
struct Undo {
    /// Traces whose summaries the commit rebuilt.
    traces: Vec<String>,
    /// Saved-sum rows it changed (`RowKey::term`).
    rows: Vec<String>,
    /// Keys of the scores it wrote.
    score_keys: Vec<String>,
    /// The scores it replaced or deleted, as they were before.
    old_scores: Vec<Score>,
    /// Sessions whose rows it rebuilt (session.rs).
    #[serde(default)]
    sessions: Vec<String>,
    /// The commit was a drop of the spans before this time (`Writer::drop_old`), and nothing else. `repair` does
    /// not take such a commit back: it finishes it (`Writer::finish_drop`).
    #[serde(default)]
    drop_before: Option<i64>,
    /// The commit was a delete of whole traces (`Writer::delete_traces`), and nothing else. `repair` finishes it too
    /// (`Writer::finish_delete`): the spans to delete are those whose trace has no summary left.
    #[serde(default)]
    delete: bool,
}

/// The cutoff of a retention now: the whole hour at or before `now - keep` (`Options::retention`).
fn too_old(keep: Duration) -> i64 {
    whole_hour(now_ms().saturating_sub(i64::try_from(keep.as_millis()).unwrap_or(i64::MAX)))
}

/// What `Options::on_retention_drop` calls.
#[derive(Clone)]
pub struct OnRetentionDrop(Arc<dyn Fn(&DropReport) + Send + Sync>);

impl OnRetentionDrop {
    pub fn new(f: impl Fn(&DropReport) + Send + Sync + 'static) -> OnRetentionDrop {
        OnRetentionDrop(Arc::new(f))
    }
}

impl std::fmt::Debug for OnRetentionDrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnRetentionDrop")
    }
}

/// What `Options::on_pack_error` calls.
#[derive(Clone)]
pub struct OnPackError(Arc<dyn Fn(&str) + Send + Sync>);

impl OnPackError {
    pub fn new(f: impl Fn(&str) + Send + Sync + 'static) -> OnPackError {
        OnPackError(Arc::new(f))
    }
}

impl std::fmt::Debug for OnPackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnPackError")
    }
}

/// What `Store::drop_before` did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropReport {
    /// The cutoff used (ms): the given time, rounded down to a whole hour.
    pub cutoff: i64,
    pub spans_dropped: u64,
    /// Traces that lost all their spans: their summaries and their scores are gone too. So are the scores on a
    /// session that lost its last trace.
    pub traces_dropped: u64,
    /// Traces that keep the spans from the cutoff on: their summaries were made again from those.
    pub traces_cut: u64,
    /// Span segments that held old spans only: they went as whole files, with no merge.
    pub segments_removed: u64,
}

/// `ms` rounded down to a whole hour. Saved sums are per hour: a cutoff on an hour line removes whole rows.
fn whole_hour(ms: i64) -> i64 {
    ms.checked_sub(ms.rem_euclid(HOUR_MS)).unwrap_or(i64::MIN) // below the first whole hour: no span is older
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A set of trace numbers: one bit per number, from the smallest number in it. Numbers are dense (the writer counts
/// up), and the traces of a drop are the oldest ones, so the set is small.
#[derive(Default)]
struct Nums {
    from: u64,
    to: u64,
    words: Vec<u64>,
    len: u64,
}

impl Nums {
    fn of(nums: &[u64]) -> Nums {
        let (Some(&from), Some(&to)) = (nums.iter().min(), nums.iter().max()) else { return Nums::default() };
        let mut set = Nums { from, to, words: vec![0; ((to - from) >> 6) as usize + 1], len: 0 };
        for n in nums {
            let (w, bit) = (((n - from) >> 6) as usize, 1u64 << ((n - from) & 63));
            set.len += u64::from(set.words[w] & bit == 0);
            set.words[w] |= bit;
        }
        set
    }
    fn contains(&self, n: u64) -> bool {
        n >= self.from && self.words.get(((n - self.from) >> 6) as usize).is_some_and(|w| w >> ((n - self.from) & 63) & 1 == 1)
    }
}

/// A drop, for the commit that holds it (`Writer::drop_old`).
struct Dropped {
    cutoff: i64,
    /// Numbers of the traces with a span before the cutoff.
    traces: Nums,
}

/// A commit that holds one drop or one delete, and nothing else.
enum Alone<'a> {
    Drop(&'a Dropped),
    /// `Writer::delete_traces`: the numbers of the deleted traces, and what their spans take from the saved sums.
    Delete(&'a NumSet, HashMap<RowKey, Delta>),
}

/// Calls `f` with every live document of `seg` that `w` matches.
fn each_live(w: &dyn Weight, seg: &SegmentReader, mut f: impl FnMut(DocId) -> Result<()>) -> Result<()> {
    let mut docs = w.scorer(seg, 1.0)?;
    let mut doc = docs.doc();
    while doc != TERMINATED {
        if !seg.is_deleted(doc) {
            f(doc)?;
        }
        doc = docs.advance();
    }
    Ok(())
}

/// The text of a document in a text column. None: the document has none.
pub(crate) fn column_text(col: &tantivy::columnar::StrColumn, doc: DocId) -> Result<Option<String>> {
    let Some(ord) = col.term_ords(doc).next() else { return Ok(None) };
    let mut out = String::new();
    col.ord_to_str(ord, &mut out)?;
    Ok(Some(out))
}

/// Trace ids in one delete of scores (`Writer::drop_old`).
const SCORE_DELETE_IDS: usize = 50_000;

/// For tests only.
#[doc(hidden)]
pub mod testing {
    use std::cell::RefCell;

    thread_local! {
        /// A test stops a contract check right after it takes its snapshot (`Store::both`).
        static CONTRACT_SNAPSHOT: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    /// Runs `f` after the next contract check of this thread takes its snapshot. The check waits until `f` returns.
    pub fn on_contract_snapshot(f: impl FnMut() + 'static) {
        CONTRACT_SNAPSHOT.with(|c| *c.borrow_mut() = Some(Box::new(f)));
    }

    pub(crate) fn after_contract_snapshot() {
        CONTRACT_SNAPSHOT.with(|c| {
            if let Some(mut f) = c.borrow_mut().take() {
                f();
            }
        });
    }

    /// How `aggregate_query` grouped in this process (group.rs, ANU-53): segments that grouped by a table of term
    /// ordinals, and merges of all groups cut into parts on the search threads.
    pub use crate::group::{ORDS_TABLES, PARALLEL_MERGES};
    /// What a bulk load may use (`BULK`).
    pub use crate::bulk::Limits as BulkLimits;
    /// What the cache of the packed `.idx` and `.pos` files of a store did (packed.rs).
    pub use crate::packed::Counts as PackedCounts;
    /// The cache of one store, in bytes.
    pub use crate::packed::CACHE_BYTES as PACKED_CACHE_BYTES;

    pub fn packed_counts(st: &super::Store) -> PackedCounts {
        st.packed.counts()
    }

    /// The clock of a test for the wait for `LogSink::ready_at` (`SINK_CLOCK`).
    pub use crate::sink::TestClock;

    /// The bytes that wait for the log sink of this store now (`Options::max_sink_bytes`): reserved by callers, in
    /// the queue, in the `keep` call that runs. 0 with no sink.
    pub fn sink_bytes(st: &super::Store) -> usize {
        st.front.as_ref().and_then(|f| f.sink.as_ref()).map_or(0, |q| q.held())
    }

    /// The records in the queue of the log sink of this store now, not yet in a `keep` call. 0 with no sink.
    pub fn sink_waiting(st: &super::Store) -> usize {
        st.front.as_ref().and_then(|f| f.sink.as_ref()).map_or(0, |q| q.waiting())
    }

    pub use crate::query::ShortList;

    /// Where the commits of this process spent their time (ANU-89), summed over every writer store of the process:
    /// nanoseconds of wall time, or a count where the name says so, since the process started. Timers of a debug
    /// look, cheap (some clock reads per commit and per call of a merge rule), always on. `magpie-scale` reads them
    /// after each commit. Never a test of a time.
    pub static COMMIT_TIMES: [std::sync::atomic::AtomicU64; 52] = [const { std::sync::atomic::AtomicU64::new(0) }; 52];
    /// Trace-number filter builds (known.rs): tr_id streams opened, terms read (dead ones too), builds in a thread of
    /// their own.
    pub static TRACE_ID_SCANS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
    pub const COMMIT_TIME_NAMES: [&str; 52] = [
        "commits (count)",
        "commit on the writer thread, all of it",
        "rebuild of dirty hours",
        "summaries of the touched traces (their committed facts read from the span index)",
        "previews read from stored spans",
        "session rows",
        "saved-sum rows",
        "commit record (and the scores it replaces)",
        "traces index: prepare_commit",
        "traces index: commit (Tantivy: deletes, meta.json, files, merge rule)",
        "span index: prepare_commit (the indexing workers end their segments)",
        "span index: commit (Tantivy: deletes, meta.json, files, merge rule)",
        "span index: reader reload",
        "traces index: reader reload",
        "after the commits (write log, caches)",
        "writes applied on the writer thread (apply)",
        "trace numbers looked up in the traces index during apply",
        "span index merge rule: calls (count)",
        "span index merge rule: all of it",
        "span index merge rule: committed segments read (meta.json)",
        // The rule keeps the bytes of each segment by its id and reads no folder (merge.rs `segment_bytes`, ANU-89
        // step 1): the reads of the folder stay 0; a new segment's files are looked at once (34, 35).
        "span index merge rule: segment sizes (kept; the files of new segments looked at)",
        "span index merge rule: reads of the folder (count)",
        "traces index merge rule: calls (count)",
        "traces index merge rule: all of it",
        "traces index merge rule: committed segments read (meta.json)",
        "traces index merge rule: segment sizes (kept; the files of new segments looked at)",
        "traces index merge rule: reads of the folder (count)",
        "span segments after the last commit (count, not a sum)",
        "traces segments after the last commit (count, not a sum)",
        "writes applied (count)",
        // The trace-number lookups of `apply` (`Writer::number`, ANU-89 step 3): a trace id that is not pending and
        // not in the cache reaches the dictionary only if the filter cannot rule it out.
        "trace ids looked up in the traces index during apply (count)",
        "of them, ids found: the trace has a summary (count)",
        // Keep the key read by tenths1b.py. Only candidate ids incur these per-segment probes.
        "dictionary lookups of those ids, one per id and traces segment (count)",
        "of them, lookups whose segment has the id in its dictionary (count)",
        "span index merge rule: segment files looked at (count)",
        "traces index merge rule: segment files looked at (count)",
        // Why a commit is slow (ANU-89 step 4): its spans, the merges next to it, its disk reads (`usage`).
        "spans applied (count)",
        "spans applied since the commit before, at the last commit (count, not a sum)",
        "span index merge rule: merges started (count)",
        "traces index merge rule: merges started (count)",
        "span index: merges of committed segments running at the start of the last commit (count, not a sum)",
        "span index: bytes of the segments in those merges (count, not a sum)",
        "traces index: merges of committed segments running at the start of the last commit (count, not a sum)",
        "process: disk reads during the commits, in 512-byte blocks on Linux (count)",
        "process: major page faults during the commits (count)",
        "process: minor page faults during the commits (count)",
        "writer thread: disk reads during its commits, in 512-byte blocks, Linux only (count)",
        "writer thread: major page faults during its commits, Linux only (count)",
        "writer thread: minor page faults during its commits, Linux only (count)",
        "writer thread: disk reads while it applied writes, in 512-byte blocks, Linux only (count)",
        "writer thread: major page faults while it applied writes, Linux only (count)",
        "writer thread: minor page faults while it applied writes, Linux only (count)",
    ];
    pub fn commit_times() -> [u64; 52] {
        std::array::from_fn(|i| COMMIT_TIMES[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    pub(crate) fn add_time(at: usize, since: std::time::Instant) {
        COMMIT_TIMES[at].fetch_add(since.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn add_count(at: usize, n: u64) {
        COMMIT_TIMES[at].fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// The disk reads, the major and the minor page faults so far (`getrusage`: one system call), of the whole process
    /// or of the calling thread. A read that the page cache answers is no disk read. A major fault is a page of a
    /// mapped file (Tantivy maps its files) that came from the disk; on Linux the bytes it read are in the disk reads
    /// too. A minor fault is a page that was in memory, or new memory of the allocator. The unit of the disk reads:
    /// 512-byte blocks on Linux (getrusage(2)), read operations on macOS. `None`: this system does not count them for
    /// one thread (macOS), or has no `getrusage`.
    pub(crate) fn usage(thread: bool) -> Option<[u64; 3]> {
        #[cfg(target_os = "linux")]
        let who = if thread { libc::RUSAGE_THREAD } else { libc::RUSAGE_SELF };
        #[cfg(all(unix, not(target_os = "linux")))]
        let who = if thread { return None } else { libc::RUSAGE_SELF };
        #[cfg(unix)]
        {
            // SAFETY: `rusage` is numbers only (zero is a valid value), and the call writes into it and keeps nothing.
            let mut u: libc::rusage = unsafe { std::mem::zeroed() };
            (unsafe { libc::getrusage(who, &mut u) } == 0).then(|| [u.ru_inblock as u64, u.ru_majflt as u64, u.ru_minflt as u64])
        }
        #[cfg(not(unix))]
        {
            let _ = thread;
            None
        }
    }
    /// Adds what `usage` counted since `before` to the three counters from `at` on.
    pub(crate) fn add_usage(at: usize, thread: bool, before: Option<[u64; 3]>) {
        if let (Some(now), Some(before)) = (usage(thread), before) {
            (0..3).for_each(|i| add_count(at + i, now[i].saturating_sub(before[i])));
        }
    }

    /// Abort the process between the two commits of a store commit.
    pub static ABORT_BETWEEN_COMMITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The same, but only in the commit of a drop (`Store::drop_before`), not in the commit of the writes before it.
    pub static ABORT_IN_DROP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The same, in the commit of a delete (`Store::delete_traces`).
    pub static ABORT_IN_DELETE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// How long a read-only store waits for both indexes to reach one commit, in ms (`Follow`).
    pub static READ_WAIT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(10_000);
    /// How often a store with `Options::retention` looks for spans to drop, in ms.
    pub static RETENTION_PERIOD_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(600_000);
    /// The merge rule we did not choose, to measure it (`magpie-scale retention --rewrite-dead`): a segment that
    /// crosses the retention cutoff is written again when a third of it is dead (merge.rs).
    pub static REWRITE_RETIRING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// `purge_deleted` waits this long (ms) between its plan and the start of its merges. A merge of the merge rule
    /// that runs then ends first, and the purge's merge of the same segment fails: the lost race, on purpose.
    pub static PURGE_PAUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// How often a merge of `purge_deleted` lost such a race, in this process.
    pub static PURGE_LOST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// How many purges of this process had to wait at their end for a merge that lost (`Writer::purge_end` gave None).
    pub static PURGE_WAITED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// A thread that sets `HOLD_AT` stops at that place of its next `Store::open` (once): it sets `HOLD_WAITING` and
    /// waits until `HOLD_RELEASE` is true. For the tests of two writers on one folder (`tests/second_writer.rs`).
    /// Places: 1: the commit numbers of the two indexes are read; 2: before the first `meta.json` of a new index is
    /// written; 3: in the open of the write log, before the new log file is made.
    /// The writer thread of every store of the process panics at its next write (`PANIC_IN_WRITER` is for the first
    /// write of one store; this one can be set later, when a merge runs).
    pub static PANIC_WRITER_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// How many commits of an index run now in the process. A save of `meta.json` while it is 0 is not a commit's:
    /// it is the end of a merge, or the first save of a new index. `hold(2)` is only asked then (dir.rs), so that a
    /// test can stop a merge at its end and still commit.
    pub static COMMITTING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    pub(crate) struct Committing;
    impl Committing {
        pub(crate) fn new() -> Committing {
            COMMITTING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Committing
        }
    }
    impl Drop for Committing {
        fn drop(&mut self) {
            COMMITTING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// The next save of a `meta.json` of the SPAN index that is not a commit's (the end of a merge) waits as `hold`
    /// does, once. (Not the traces index: a test that commits after it would wait for ever behind that merge.)
    pub static HOLD_MERGE_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The merges that the merge rule of this process has started in span indexes (`CappedMerges`).
    pub static MERGES_STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// How often a change of a file was refused because its store was closed (`Fence`).
    pub static FENCED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// Called before a `meta.json` is saved.
    pub(crate) fn before_meta_save(span_index: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        if COMMITTING.load(Relaxed) > 0 {
            return;
        }
        hold(2);
        if span_index && HOLD_MERGE_END.load(Relaxed) && HOLD_MERGE_END.swap(false, Relaxed) {
            HOLD_WAITING.store(true, Relaxed);
            while !HOLD_RELEASE.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
    /// The flush of this index folder fails, once, after its next `meta.json` took its name (F230).
    pub static FAIL_FOLDER_FLUSH: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
    pub(crate) fn fail_folder_flush(root: &std::path::Path) -> bool {
        let mut folder = FAIL_FOLDER_FLUSH.lock().unwrap_or_else(|e| e.into_inner());
        let hit = folder.as_deref() == Some(root);
        if hit {
            *folder = None;
        }
        hit
    }
    pub static HOLD_WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub static HOLD_RELEASE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub(crate) fn hold(at: u8) {
        use std::sync::atomic::Ordering::Relaxed;
        if HOLD_AT.get() == at {
            HOLD_AT.set(0);
            HOLD_WAITING.store(true, Relaxed);
            while !HOLD_RELEASE.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
    /// The purge as it was before ANU-65, to count the difference: every segment is written again alone.
    pub static PURGE_ALONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Every save of a `meta.json` takes this much longer (ms). Tantivy takes a merged segment out of its list
    /// first and saves the file after: for that long the file on disk still names a segment that is gone (ANU-66).
    /// A read-only store on a path waits this long (ms) between its read of both `meta.json` and its open of the files:
    /// the time in which another program can replace them (switch.rs).
    pub static FOLLOW_PAUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    pub static META_SAVE_PAUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// Work of the writer that can grow with the size of a trace, counted in this process since it started
    /// (ANU-64). One number per name of `WORK_NAMES`. Counts, not times.
    pub static WORK: [std::sync::atomic::AtomicU64; 8] = [const { std::sync::atomic::AtomicU64::new(0) }; 8];
    pub const WORK_NAMES: [&str; 8] = [
        // `apply`: facts of the trace that an `upsert` compared with its span (in a list), or looked up (in a map).
        "apply_facts_looked_at",
        // A commit: facts of touched traces it passed over, outside the summary (one count per pass). Also the pass
        // that closes the holes of a big trace (`Facts::take`).
        "commit_facts_passed_over",
        // A commit: facts it made a summary from, from scratch (a pass over all of them).
        "commit_facts_summarized",
        // A commit: span documents read back from the index, for touched traces that are not in the cache.
        "commit_span_docs_read_from_index",
        // A commit: summaries read from the traces index to make session rows again.
        "commit_summaries_read_for_session_rows",
        // `apply`: deletes of an old span version given to the index (one per `upsert` of a span that may be there).
        "apply_deletes_asked",
        // A commit: fact terms in the summaries it wrote.
        "commit_summary_terms_written",
        // A commit: stored spans read back from the index for the preview of a touched trace. Only when the span
        // that gives the preview was written in an earlier commit and the writer does not remember its text (the
        // trace is not in the cache, or another old span took the place of the one that gave the preview).
        "commit_stored_spans_read_for_previews",
    ];
    /// How a score condition finds its traces, for the calls of one thread (`SCORE_JOIN`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ScoreJoin {
        /// By the counts (`Store::few_traces`).
        Product,
        /// From the traces of the narrowest condition whenever there is one, however many they are.
        Few,
        /// From all scores that match.
        All,
        /// As before F195: from all scores that match, and an FST of the ids of their traces.
        Before,
    }
    /// What the joins of scores did in this process, one number per name (F195).
    pub static SCORE_WORK: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
    pub const SCORE_WORK_NAMES: [&str; 4] = [
        "ids looked up in the dictionary of a segment",
        "terms read of dictionaries that have fewer terms than there are ids",
        "lists of an id read",
        "ids and rows that a join of scores held (the candidates, and what each score condition gave)",
    ];
    pub(crate) const IDS_LOOKED_UP: usize = 0;
    pub(crate) const IDS_WALKED: usize = 1;
    pub(crate) const IDS_LISTS: usize = 2;
    pub(crate) const HELD: usize = 3;
    pub(crate) fn id_work(i: usize, n: usize) {
        SCORE_WORK[i].fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn preview_read(i: usize, n: u64) {
        PREVIEW_READS.with(|c| {
            let mut now = c.get();
            now[i] += n;
            c.set(now);
        });
    }
    /// What the lists called on this thread did (`search_query`, `find_traces`, `find_trace_ids`, `find_sessions`,
    /// `get_session`), one number per name of `LIST_WORK_NAMES`, also what they did on the search threads (ANU-132).
    /// Counts, not times.
    pub const LIST_WORK_NAMES: [&str; 5] = [
        // The time, the ids and the columns of a trace row. Each open is a look-up in the directory of the columns,
        // which unpacks and walks one of its blocks.
        "columns opened",
        // By ordinal, or the place of a cursor's id. The walks of the column's dictionary for them: `COLUMN_WALKS`.
        "strings read from the dictionary of a column",
        // By ordinal: a walk of one path of the term dictionary of the index. No block is unpacked.
        "strings read from a term dictionary",
        "segments given to the search threads",
        // `Store::short`: is the query one term with few documents?
        "terms looked up to size a list",
    ];
    pub(crate) fn column_walks(n: u64) {
        COLUMN_WALKS.with(|c| c.set(c.get() + n));
    }
    pub(crate) fn list_work(i: usize, n: u64) {
        LIST_WORK.with(|c| {
            let mut now = c.get();
            now[i] += n;
            c.set(now);
        });
    }
    /// Copies of one span id with different content (D140), counted in this process: [picks of a summary that
    /// counted more than one span on their key, so took the least by the copy order (`trace::tie`); long previews
    /// whose first live copy did not start with the kept preview, so that every copy was looked at (query.rs
    /// `stored_texts`)]. A store with no copies leaves both at 0.
    pub static COPY_TIES: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
    pub(crate) fn copy_tie(i: usize) {
        COPY_TIES[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn work(i: usize, n: usize) {
        WORK[i].fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn work_now() -> [u64; 8] {
        std::array::from_fn(|i| WORK[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    thread_local! {
        /// See `hold`.
        pub static HOLD_AT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
        /// Stored documents that the lists called on this thread read for previews (`search_query`, `find_traces`,
        /// `find_sessions`, `get_session`): [stored spans (the span index: a read unpacks a block of
        /// `Options::docstore_block_bytes`), summaries (the traces index: small blocks)]. Counts, not times (ANU-71).
        pub static PREVIEW_READS: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
        /// See `LIST_WORK_NAMES`.
        pub static LIST_WORK: std::cell::Cell<[u64; 5]> = const { std::cell::Cell::new([0; 5]) };
        /// How often the lists called on this thread walked the dictionary of a column (query.rs `Strings`): once for a
        /// single string, and once for the ids of all rows of a page in one segment. A walk unpacks each block it needs
        /// once, and at least one.
        pub static COLUMN_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// A search called on this thread is spread over the search threads when the index has at least this many
        /// documents (query.rs `spread`). Tests set it to 0: their stores are small.
        pub static SPREAD_DOCS: std::cell::Cell<u64> = const { std::cell::Cell::new(crate::query::SPREAD_DOCS) };
        /// The bounds of a short list for the lists called on this thread (query.rs `ShortList`). Tests set them low,
        /// so that small stores pass them.
        pub static SHORT_LIST: std::cell::Cell<crate::query::ShortList> = const { std::cell::Cell::new(crate::query::ShortList::DEFAULT) };
        /// For the lists called on this thread: is the term file of this segment in memory (termfile.rs)? None: ask the
        /// system.
        pub static TERM_FILES: std::cell::Cell<Option<fn(&tantivy::SegmentReader) -> bool>> = const { std::cell::Cell::new(None) };

        /// See `ScoreJoin`.
        pub static SCORE_JOIN: std::cell::Cell<ScoreJoin> = const { std::cell::Cell::new(ScoreJoin::Product) };
        /// The sets of ids that this thread makes (idset.rs): read the whole dictionary (true), or look each id up
        /// (false). None: by the counts.
        pub static ID_SET_WALK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

        /// The limits of the bulk loads of a store that this thread opens (bulk.rs), in place of those that its
        /// options and the machine give. None: those.
        pub static BULK: std::cell::Cell<Option<BulkLimits>> = const { std::cell::Cell::new(None) };
        /// `BulkLimits::slow_ms` for the product limits of a store that this thread opens.
        pub static BULK_SLOW_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The CPUs that the product limits of a store that this thread opens are made for. 0: those of the machine.
        pub static BULK_CORES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// A store that this thread opens takes a trace with at least this many spans as a big one (`Facts`). Tests
        /// set it low, so that small traces go the way of big ones.
        pub static BIG_TRACE_SPANS: std::cell::Cell<usize> = const { std::cell::Cell::new(super::BIG_TRACE_SPANS) };
        /// A store that this thread opens reads its trace ids for the filter of `Writer::number` in a thread of their
        /// own above this many ids (known.rs). 0: always.
        pub static KNOWN_INLINE_IDS: std::cell::Cell<u64> = const { std::cell::Cell::new(super::known::INLINE_IDS) };
        /// The thread next to the caller of a load (store/ahead.rs), when a write of this thread starts it: this write of
        /// its own fails (1: the first; 0: none), it panics at its first one (`PANIC_AHEAD`), it waits half a second before
        /// each (`SLOW_AHEAD`), or the disk is full in the middle of its first record for the spool (`CUT_AHEAD`).
        pub static FAIL_AHEAD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// The writer thread of a store that this thread opens panics at its first write.
        pub static PANIC_IN_WRITER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A store that this thread opens with a log sink waits for `LogSink::ready_at` by this clock, not by the
        /// time of the machine (sink.rs): a test moves it, and counts the waits of the writes by it.
        pub static SINK_CLOCK: std::cell::RefCell<Option<std::sync::Arc<crate::sink::TestClock>>> = const { std::cell::RefCell::new(None) };
        /// The test switch of the scan search (ANU-72 build step 3; docs/DESIGN-PIECES.md 6.6): the exact and slow
        /// search that answers the spans with a pointer, and the reference of the fast search. With the switch on,
        /// a store that this thread opens answers a text condition on `input` and `output` by a scan for every span
        /// with a cut text (own pieces or a recipe), not only for those with a pointer. The answers must be the
        /// same. No environment variable (change 3b-2): a test sets it.
        /// `scan_search` changes it for one open store.
        pub static SCAN_SEARCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A hasher of pieces that this thread makes (`cut::PieceHasher`) asks this first: `Some(hash)` is the
        /// hash of the piece with these bytes. A test gives two unequal pieces one hash with it (3.3).
        pub static PIECE_HASH: std::cell::Cell<Option<fn(&[u8]) -> Option<u128>>> = const { std::cell::Cell::new(None) };
        /// A store with pieces that this thread opens cuts every text of 256 bytes or more, by its content alone, and not
        /// only those that repeat (`seen.rs`): for a test of what comes after the cut.
        pub static CUT_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// `write` and `upsert` of this thread take a trace id or a span id over `span::MAX_ID` bytes, and `write_scores` a
        /// score with such a key, as the builds before the rule did: for a test of a store that has them.
        pub static OLD_IDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A store that this thread opens pushes the tables of its cached traces out after every so many batches, as one
        /// with no room does (`Writer::evict_for_room`, D677). 0: never. `PUSHED_OUT` counts the tables.
        pub static PUSH_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The minute of `Writer::rest` in ms, for a store that this thread opens. 0: `REST_MINUTE_MS`, which is of the
        /// whole process.
        pub static REST_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    pub static PUSHED_OUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The size of the blocks of a log record can be set: `RECORD_BLOCK` and MAGPIE_TESTING_RECORD_BLOCK work. Only in
    /// a build with the test feature `test-record-blocks` (and in the unit tests of this crate).
    pub const RECORD_BLOCK_SWITCH: bool = cfg!(any(test, feature = "test-record-blocks"));
    /// The words that only a build with the test feature `test-record-blocks` has in its file (`release-check.sh`).
    #[cfg(feature = "test-record-blocks")]
    pub static RECORD_BLOCK_MARK: &str = "magpiedb-built-with-test-feature:test-record-blocks";
    /// The size of the blocks of the next log record of this thread that `RECORD_BLOCK` sets: 0 (the size of the
    /// product) in an ordinary build. Read for every record, so a build with the feature keeps its mark.
    pub(crate) fn record_block() -> usize {
        #[cfg(feature = "test-record-blocks")]
        if std::hint::black_box(RECORD_BLOCK_MARK).is_empty() {
            return 0;
        }
        if RECORD_BLOCK_SWITCH {
            RECORD_BLOCK.get()
        } else {
            0
        }
    }
    /// The writer of span documents laid out by hand, with pointers (hand.rs, ANU-72 change 3b-1) is there: only in a
    /// build with the test feature `test-pieces-by-hand` (the tests of this crate turn it on) and in the unit tests.
    pub const BY_HAND_SWITCH: bool = cfg!(any(test, feature = "test-pieces-by-hand"));
    /// The words that only a build with the test feature `test-pieces-by-hand` has in its file (`release-check.sh`).
    #[cfg(feature = "test-pieces-by-hand")]
    pub static BY_HAND_MARK: &str = "magpiedb-built-with-test-feature:test-pieces-by-hand";
    #[cfg(any(test, feature = "test-pieces-by-hand"))]
    pub use crate::hand::{HandPiece, HandText};
    #[cfg(any(test, feature = "test-pieces-by-hand"))]
    thread_local! {
        /// The layouts that the next writes of this thread give to the documents of these spans (trace id, span id):
        /// [input, output], None for a text that is written as the store writes it (hand.rs). Several for one span id
        /// (copies, `write` twice): one for each write of it, in order. A layout is taken out when its span is
        /// written. ONLY in a build with the test feature `test-pieces-by-hand`.
        pub static BY_HAND: std::cell::RefCell<std::collections::HashMap<(String, String), std::collections::VecDeque<[Option<HandText>; 2]>>> = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    pub const PANIC_AHEAD: u32 = u32::MAX;
    /// See `FAIL_AHEAD`.
    pub const SLOW_AHEAD: u32 = u32::MAX - 1;
    /// See `FAIL_AHEAD`.
    pub const CUT_AHEAD: u32 = u32::MAX - 2;
    /// The next writes of this thread have a layout of `BY_HAND`: this thread makes their documents.
    pub(crate) fn lays_out_by_hand() -> bool {
        #[cfg(any(test, feature = "test-pieces-by-hand"))]
        return BY_HAND.with_borrow(|m| !m.is_empty());
        #[cfg(not(any(test, feature = "test-pieces-by-hand")))]
        false
    }
    /// The layout of a span that a test gave (`BY_HAND`), taken out. Read for every span of a write in a build with
    /// the feature, so that the build keeps its mark.
    #[cfg(any(test, feature = "test-pieces-by-hand"))]
    pub(crate) fn by_hand(trace_id: &str, span_id: &str) -> Option<[Option<HandText>; 2]> {
        #[cfg(feature = "test-pieces-by-hand")]
        if std::hint::black_box(BY_HAND_MARK).is_empty() {
            return None;
        }
        BY_HAND.with_borrow_mut(|m| {
            if m.is_empty() {
                return None;
            }
            let key = (trace_id.to_string(), span_id.to_string());
            let layout = m.get_mut(&key)?.pop_front();
            if m.get(&key).is_some_and(|q| q.is_empty()) {
                m.remove(&key);
            }
            layout
        })
    }
    /// The test feature `test-next-format` of this crate is on: the format of the store is 16, the format of the
    /// release and the column `x_next` (span.rs `SCHEMA_VERSION`). A release must never have it: `.github/release-check.sh` looks for
    /// `NEXT_FORMAT_MARK` in the built library.
    pub const NEXT_FORMAT: bool = cfg!(feature = "test-next-format");
    /// The words that only a build with the test feature `test-next-format` has in its file.
    #[cfg(feature = "test-next-format")]
    pub static NEXT_FORMAT_MARK: &str = "magpiedb-built-with-test-feature:test-next-format";
    /// `NEXT_FORMAT`, read where every store passes (the schema): that keeps the mark in the built library.
    pub(crate) fn next_format() -> bool {
        #[cfg(feature = "test-next-format")]
        return !std::hint::black_box(NEXT_FORMAT_MARK).is_empty();
        #[cfg(not(feature = "test-next-format"))]
        false
    }
    /// For the tests of the server and of the S3 crate: these options with packs on. The store packs every span older
    /// than `after`, looks every `every`, with no quiet time, no least size and small frames. The times and sizes are
    /// for the whole process.
    pub fn packs_for_a_test(opts: super::Options, after: std::time::Duration, every: std::time::Duration) -> super::Options {
        PACK_PERIOD_MS.store(every.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
        for (at, n) in PACK_THREAD.iter().zip([0, 1, 256 << 10, 1]) {
            at.store(n, std::sync::atomic::Ordering::Relaxed);
        }
        super::Options { pack_after: Some(after.max(std::time::Duration::from_millis(1))), ..opts } // (an open refuses 0)
    }
    /// For the same tests: one pack job now, of these traces, with small frames (`publish_packs`). Returns the packs
    /// that the store names after it.
    pub fn pack_for_a_test(store: &super::Store, traces: &[String]) -> crate::Result<Vec<(u64, u32, String, u64)>> {
        use crate::pack::write::{Shape, SHAPE};
        publish_packs(store, traces, Some(Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE }))?;
        Ok(packs(store))
    }
    /// Rule I4 of the tight pack (docs/pack-design.md 6.2), asked of the snapshot that the store shows now: every
    /// packed document has both numbers and no field of text or of pieces, its pack is in the commit, its row is in
    /// the pack, and no other live document names that row. It reads every word list of the text fields.
    pub fn pack_rule(store: &super::Store) -> crate::Result<crate::packs::Rule> {
        let (s, packs) = store.spans();
        crate::packs::rule(&store.fields, &s, &packs)
    }
    /// What the searches of packs did in this process (gate 6b; `packs::SEARCH_NAMES`). Counts, not times.
    pub fn pack_search_counts() -> [u64; 16] {
        std::array::from_fn(|i| crate::packs::SEARCHED[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    pub use crate::packs::SEARCH_NAMES as PACK_SEARCH_NAMES;
    /// What the conditions on facts of those searches read of the span index: segments that one was asked of, and
    /// documents that it gave there.
    pub fn pack_fact_counts() -> [u64; 2] {
        std::array::from_fn(|i| crate::packs::SEARCH_FACTS[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// What the repairs of the reviews of gates 7 and 8 count in this process (`PACK_LATER_NAMES`).
    pub fn pack_later_counts() -> [u64; 3] {
        std::array::from_fn(|i| crate::packs::SEARCH_LATER[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    pub use crate::packs::SEARCH_LATER_NAMES as PACK_LATER_NAMES;
    /// Start texts of packs that this process read.
    pub fn pack_starts_read() -> u64 {
        crate::packs::STARTS_READ.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Plants a fault in the searches of packs of the process, for a test that must see its guard work (0: none; the
    /// numbers: `packs::ask::PLANT`). Returns what was set.
    pub fn pack_ask_plant(fault: usize) -> usize {
        crate::packs::SEARCH_PLANT.swap(fault, std::sync::atomic::Ordering::Relaxed)
    }
    /// The memory account of the packs of the process (gate 7, packs/account.rs): its limit, its floor, what it
    /// holds, the most it held, its counts (`PACK_MEMORY_NAMES`).
    pub fn pack_memory() -> crate::packs::MemoryState {
        crate::packs::account::account().state()
    }
    /// Of the packs of the last commit of this store: how many have their reader in memory now, the bytes of the
    /// largest of those, and the most bytes that the open of one of them reserves.
    pub fn pack_loaded(store: &super::Store) -> crate::Result<(usize, usize, usize)> {
        store.spans().1.loaded()
    }
    /// What the searches of this store keep of its segments (`packs::ask::Kept`): the segments in its table, and
    /// the segments of its last commit of spans. The table is of the store and goes when it closes.
    pub fn pack_kept_segments(store: &super::Store) -> (usize, usize) {
        let (s, packs) = store.spans();
        (packs.kept.len(), s.segment_readers().len())
    }
    /// Sets the limit and the floor of that account for the whole process, and starts its counts again. Returns
    /// what they were. Also forgets what the searches kept of the segments, in every store.
    pub fn set_pack_memory(limit: usize, floor: usize) -> (usize, usize) {
        crate::packs::forget_segments();
        crate::packs::account::account().set(limit, floor)
    }
    pub use crate::packs::{MemoryState as PackMemory, FIRST_GROUP as PACK_FIRST_GROUP, LARGEST_GROUP as PACK_LARGEST_GROUP, MAX_HELPERS as PACK_MAX_HELPERS, MEMORY_FLOOR as PACK_MEMORY_FLOOR, MEMORY_LIMIT as PACK_MEMORY_LIMIT, MEMORY_NAMES as PACK_MEMORY_NAMES, SEARCH_SETS as PACK_SEARCH_SETS, TOP_MOST as PACK_TOP_MOST};
    /// The threads of a search of packs in this process (0: the start value), and the order in which it asks the
    /// packs (0: the order of the commit; else the seed of a shuffle). For the test that every order and every
    /// number of threads gives one answer. Returns what they were.
    pub fn pack_search_order(threads: usize, order: u64) -> (usize, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (crate::packs::SEARCH_THREADS.swap(threads, Relaxed), crate::packs::SEARCH_ORDER.swap(order, Relaxed))
    }
    /// What the readers of the packs of this store did so far (`PACK_COUNT_NAMES`): packs opened, frames unpacked,
    /// rows read, bytes of texts given. All 0 in a store with no pack.
    pub fn pack_counts(store: &super::Store) -> [u64; 4] {
        let (_, packs) = store.spans();
        std::array::from_fn(|i| packs.counts[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// The plain bytes of the frames that the readers of this store unpacked so far.
    pub fn pack_unpacked_bytes(store: &super::Store) -> u64 {
        store.spans().1.counts[4].load(std::sync::atomic::Ordering::Relaxed)
    }
    pub use crate::packs::{Rule as PackRule, COUNT_NAMES as PACK_COUNT_NAMES, FRAMES_OPENED};
    /// The packs that the snapshot of the store names: (id, generation, the file name in `packs/`, bytes).
    pub fn packs(store: &super::Store) -> Vec<(u64, u32, String, u64)> {
        store.spans().1.named().into_iter().map(|n| (n.id, n.generation, n.file, n.len)).collect()
    }
    /// One pack of chosen traces, for a store with no traffic (the tests of gate 3, docs/agent-pack-docs.md): every
    /// live span of these traces that is not packed yet goes into one new pack. It is one pack JOB (`pack_now`) with
    /// no cutoff, no quiet time and no least size. `shape`: the choices of the pack writer (None:
    /// `pack::write::SHAPE`). A trace over a limit of the writer stays live. A job that was cancelled or that failed
    /// is an error.
    pub fn publish_packs(store: &super::Store, traces: &[String], shape: Option<crate::pack::write::Shape>) -> crate::Result<super::publish::Published> {
        // What waits is committed first, as the test publish of gate 3 did: a job reads the last commit.
        store.commit()?;
        let plan = PackPlan { traces: Some(traces.to_vec()), shape: shape.unwrap_or(crate::pack::write::SHAPE), quiet: std::time::Duration::ZERO, min_new: 0, ..PackPlan::before(i64::MAX) };
        match pack_now(store, &plan, None)? {
            PackOutcome::Done(done) | PackOutcome::Nothing(_, done) => Ok(done),
            PackOutcome::Cancelled(why) => Err(super::refuse(format!("the pack job was cancelled: {why}"))),
            PackOutcome::Failed(why) => Err(super::refuse(why)),
        }
    }
    /// One pack job of the store, now, on the thread of the caller (store/pack_job.rs; docs/pack-design.md 5.2 to
    /// 5.4). `look`: called with each step that the job itself comes to (`PACK_STEPS`: 10, 1, 2).
    pub fn pack_now(store: &super::Store, plan: &PackPlan, look: Option<PackLook<'_>>) -> crate::Result<PackOutcome> {
        let f = store.front.as_ref().ok_or(crate::Error::ReadOnly)?;
        Ok(super::pack_job::run(&f.pack, plan, look))
    }
    pub use super::pack_job::{Look as PackLook, Plan as PackPlan, CLOSE_AT as PACK_CLOSE_AT, MIN_NEW as PACK_MIN_NEW};
    pub use super::publish::{Outcome as PackOutcome, PackStatus, Published, STEPS as PACK_STEPS};
    /// The process ends itself (`abort`) when a pack job or its publish comes to this step (`PACK_STEPS`). 0: never.
    pub use super::publish::ABORT_AT as PACK_ABORT_AT;
    /// The thread of the pack jobs (`Options::pack_after`) starts a job this often (ms).
    pub static PACK_PERIOD_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60_000);
    /// How long the thread of the jobs waits after a round of packs made again that failed, before its next round
    /// (store/pack_again.rs, `tick`). Twice as long after each further failure, to 64 times. A round that passes
    /// ends the wait.
    pub static PACK_AGAIN_WAIT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60_000);
    /// For the jobs of that thread: the quiet time (ms), the least new text of a pack, the new text that closes one,
    /// and 1 for small frames and pages. `u64::MAX`: as the product (one hour, 16 MiB, 64 MiB).
    pub static PACK_THREAD: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(u64::MAX) }; 4];
    /// What the writer did for pack jobs: publishes, and commits that a publish made first because a write waited.
    pub fn pack_swaps(store: &super::Store) -> [u64; 2] {
        let f = store.front.as_ref().expect("a store with a writer");
        std::array::from_fn(|i| f.pack_swaps[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Segments that the writer wrote again alone after a swap, because the swap left them more than 30% dead
    /// (`CappedMerges::dead_alone`).
    pub fn pack_rewrites(store: &super::Store) -> u64 {
        store.front.as_ref().expect("a store with a writer").pack_swaps[4].load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Two more counts of the writer for pack jobs: how often its groups of a load were settled (`Bulk::settle`),
    /// read at the last publish; and the traces whose last write it keeps the time of (`Packer::recent`).
    pub fn pack_writer_counts(store: &super::Store) -> [u64; 2] {
        let f = store.front.as_ref().expect("a store with a writer");
        std::array::from_fn(|i| f.pack_swaps[i + 2].load(std::sync::atomic::Ordering::Relaxed))
    }
    thread_local! {
        /// A store that this thread opens keeps the time of the last write of each trace for this long, also with no
        /// `Options::pack_after`: for a test that asks `pack_now` for a quiet time. None: as the product (one hour,
        /// and only with `pack_after`).
        pub static PACK_WRITE_TIMES: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
        /// The next job of this thread finds a writer whose reader has a later snapshot than the one it shows.
        pub static PACK_LATER_READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// When Some: each folder that a job of this thread flushes. A stop of a test cannot show a flush that is
        /// missing (`abort` leaves the cache of the system as it is).
        pub static PACK_FLUSHED: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> = const { std::cell::RefCell::new(None) };
    }
    /// What the span index of the snapshot still holds of texts: [dead documents, bytes of their stored texts, live
    /// documents that are not packed, bytes of their stored texts, live packed documents]. It reads every stored
    /// document that is not a live packed one: for a count of a test.
    pub fn pack_text_left(store: &super::Store) -> crate::Result<[u64; 5]> {
        super::pack_job::text_left(&store.fields, &store.spans().0)
    }
    /// One round of the packs that are made again, now, on the thread of the caller (store/pack_again.rs; design
    /// section 9 and 3.12). `which`: the rule of the background, or every pack with a dead row, as a purge takes
    /// them. `shape`: the choices of the pack writer (None: `pack::write::SHAPE`). It waits for the job that runs.
    pub fn pack_again(store: &super::Store, which: PackWhich, shape: Option<crate::pack::write::Shape>) -> crate::Result<PackAgainReport> {
        let f = store.front.as_ref().ok_or(crate::Error::ReadOnly)?;
        let _turn = f.pack.turn();
        super::pack_again::round(&f.pack, which, shape.unwrap_or(crate::pack::write::SHAPE))
    }
    pub use super::pack_again::{AgainReport as PackAgainReport, Which as PackWhich, STEPS as PACK_AGAIN_STEPS};
    /// The status of the packs of the store (docs/pack-design.md section 11).
    pub fn pack_status(store: &super::Store) -> crate::Result<PackStatus> {
        store.pack_status()
    }
    /// Reads rows of packs, (pack, row), in this order, as one reader that keeps at most `limit` bytes of frames: the
    /// bytes of the texts, and the most bytes that one of the frames needs alone (packs.rs `read_rows`).
    pub fn read_packed(store: &super::Store, rows: &[(u64, u64)], limit: usize) -> crate::Result<(u64, usize)> {
        crate::packs::read_rows(&store.spans().1, rows, limit)
    }
    /// The limits of the frames that a reader keeps: a call, an export (docs/agent-pack-pages.md).
    pub const KEPT_FRAMES: [usize; 2] = [crate::packs::CALL_FRAMES, crate::packs::EXPORT_FRAMES];
    /// The next pack jobs write documents against rule I4 (store/publish.rs `WRONG`: 1 to 6 with no check of the
    /// documents, 101 to 106 with it; 0: right ones), for the tests of the rule, of the readers' refusals and of
    /// step 6 of the check. For the whole process: such a test has a file of its own.
    pub fn publish_wrong(how: u64) {
        super::publish::WRONG.store(how, std::sync::atomic::Ordering::Relaxed);
    }
    /// How many live span documents of the store have a value in the column `x_next` of the test format 15. 0 in
    /// every build without the test feature (no such column).
    pub fn x_next_count(store: &super::Store) -> crate::Result<u64> {
        let searcher = store.searcher();
        let mut n = 0;
        for seg in searcher.segment_readers() {
            let Some(column) = seg.fast_fields().column_opt::<u64>(crate::span::f::X_NEXT)? else { continue };
            n += (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d) && column.first(*d).is_some()).count() as u64;
        }
        Ok(n)
    }
    /// The test feature `pieces-off-default` of this crate is on: `Options::default().pieces` is false. For runs of
    /// whole test suites only. A release must never have it:
    /// `.github/release-check.sh` looks for `TEST_FEATURE_MARK` in the built library.
    pub const PIECES_OFF_DEFAULT: bool = cfg!(feature = "pieces-off-default");
    /// The words that only a build with the test feature has in its file.
    #[cfg(feature = "pieces-off-default")]
    pub static TEST_FEATURE_MARK: &str = "magpiedb-built-with-test-feature:pieces-off-default";
    /// `Options::default().pieces`. The mark is read here, where every store passes: that keeps it in the built library.
    pub(crate) fn pieces_default() -> bool {
        #[cfg(feature = "pieces-off-default")]
        return std::hint::black_box(TEST_FEATURE_MARK).is_empty();
        #[cfg(not(feature = "pieces-off-default"))]
        true
    }
    pub use crate::scan::{documents, limit_cost, pieces_of, IndexedSpan, SpanPieces, TextPieces};
    pub use crate::expand::{letters, walk_cap, walk_room, walks, WALK_COUNT, WALK_NAMES};
    /// The index query that the store makes for a filter on spans, as its searches run it (`Store::build`). A test
    /// runs it on an index that it made by hand, with documents that no writer makes yet (a gap between two runs
    /// of pieces): the schema is `internals::store_schema()`, the analyzer `internals::field_analyzer()`.
    pub fn query(store: &super::Store, filter: &crate::Filter) -> crate::Result<Box<dyn tantivy::query::Query>> {
        filter.check_depth()?;
        store.build_live(filter)
    }
    /// Turns the scan search on or off for one open store (`SCAN_SEARCH`), also for the queries that its writer
    /// thread runs (a delete by filter). Returns what it was.
    pub fn scan_search(store: &super::Store, on: bool) -> bool {
        store.scan.on.swap(on, std::sync::atomic::Ordering::Relaxed)
    }
    /// The byte lease of the streaming scan of one store: its limit, what it holds, its counts.
    pub fn scan_workspace(store: &super::Store) -> std::sync::Arc<crate::scan_stream::Workspace> {
        store.scan.stream.clone()
    }
    /// What the scan search of one store read since the store was opened: [stored spans, the bytes of their
    /// texts, the sum of `text_sum` of these texts]. Counts, not times. One scan is one part of a text condition
    /// on one field in one segment: a query with two words reads each span with two cut texts four times.
    pub fn scan_read(store: &super::Store) -> [u64; 3] {
        std::array::from_fn(|i| store.scan.read[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// The text bytes after which a run of the scan search of one store ends and lets the scan lock go (0:
    /// `scan_stream::RUN_BYTES`, 4 MiB; a run reads one text at least, and a text is never cut). Returns what it
    /// was. (For the reference scan of the tests, scan_reference.rs: the most text bytes of one small index.)
    pub fn scan_batch_bytes(store: &super::Store, bytes: usize) -> usize {
        store.scan.batch_bytes.swap(bytes, std::sync::atomic::Ordering::Relaxed)
    }
    /// The scan lock of one store (one run of texts in work at a time, 6.7): [the most runs in work at one time,
    /// turns that had to wait for another run, turns], since the store opened.
    pub fn scan_turns(store: &super::Store) -> [u64; 3] {
        std::array::from_fn(|i| store.scan.turns[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Starts (`true`) or ends the list of the threads of the turns of the scan of one store: their names, in the
    /// order in which they took the lock. Returns the list so far.
    pub fn scan_log(store: &super::Store, on: bool) -> Vec<String> {
        let mut log = store.scan.log.lock().unwrap();
        let was = log.take().unwrap_or_default();
        if on {
            *log = Some(Vec::new());
        }
        was
    }
    /// The next batch of the scan of one store waits on this hold once it has the scan lock.
    pub fn scan_hold(store: &super::Store, hold: std::sync::Arc<Hold>) {
        *store.scan.hold.lock().unwrap() = Some(hold);
    }
    /// The count of a filter with the segments of the store's searcher spread over a pool of `threads` threads
    /// (Tantivy's executor), as a search on the search threads does: the scan of several segments at once.
    pub fn count_on_threads(store: &super::Store, filter: &crate::Filter, threads: usize) -> crate::Result<u64> {
        filter.check_depth()?;
        let (s, packs) = store.spans();
        let q = store.build(&crate::packs::At::new(&s, &packs), filter)?;
        let pool = tantivy::Executor::multi_thread(threads, "magpie-test-search-")?;
        Ok(s.search_with_executor(&*q, &tantivy::collector::Count, &pool, tantivy::query::EnableScoring::disabled_from_searcher(&s))? as u64)
    }
    /// The fast search of pieces (fast.rs, ANU-72 gate 4): what it did in this process, one number for each name of
    /// `FAST_NAMES`. Counts, not times. `fast_counts` gives the same numbers for one store.
    pub use crate::fast::{FAST_COUNT, FAST_DONE, FAST_NAMES};
    pub use crate::word::{WORD_COUNTS, WORD_NAMES};
    pub fn fast_counts(store: &super::Store) -> [u64; FAST_COUNT] {
        std::array::from_fn(|i| store.scan.reader.counts[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// The reader budget of one store (fast.rs `BUDGET`, 64 MiB, when 0). The parts that no search holds are
    /// dropped, so that the budget acts at once. Returns what it was.
    pub fn state_budget(store: &super::Store, bytes: usize) -> usize {
        let was = store.scan.reader.budget.swap(bytes, std::sync::atomic::Ordering::Relaxed);
        store.scan.reader.forget();
        was
    }
    /// What one search of one store may keep for itself (fast.rs `SEARCH_BUDGET`, 16 MiB, when 0). Returns what it
    /// was.
    pub fn search_budget(store: &super::Store, bytes: usize) -> usize {
        store.scan.reader.search_budget.swap(bytes, std::sync::atomic::Ordering::Relaxed)
    }
    /// The bytes reserved now in the reader budget of one store: every part, cell and work of the fast search that
    /// is alive (in the cache, or held by a running search).
    pub fn state_used(store: &super::Store) -> usize {
        store.scan.reader.used.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// The parts, cells and works of the fast search of one store that are alive now and were made since the first
    /// call of this: (what, bytes reserved, bytes allocated: the capacities of its containers). The first call
    /// starts the list (and gives nothing): a store keeps none until a test asks.
    pub fn state_parts(store: &super::Store) -> Vec<(&'static str, usize, usize)> {
        let mut live = store.scan.reader.live.lock().unwrap_or_else(|e| e.into_inner());
        match live.as_mut() {
            None => {
                *live = Some(Vec::new());
                Vec::new()
            }
            Some(l) => {
                l.retain(|w| w.strong_count() > 0);
                l.iter().filter_map(|w| w.upgrade()).map(|p| p.measure()).collect()
            }
        }
    }
    /// The counts of the one pass over the lists of words of this store (word.rs), under `WORD_NAMES`.
    pub fn word_counts(store: &super::Store) -> [u64; WORD_COUNTS] {
        std::array::from_fn(|i| store.scan.words.counts[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Words of this store are answered by the one pass over their lists (word.rs; the default). Off: by the query of
    /// before, an OR of the two text fields. Returns what it was.
    pub fn one_pass(store: &super::Store, on: bool) -> bool {
        !store.scan.words.off.swap(!on, std::sync::atomic::Ordering::Relaxed)
    }
    /// The search inside a filter (narrow.rs, gate 4b): how a store chooses for a segment.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Narrow {
        /// By the length of the shortest key's list (`narrow_threshold`), with the fallback to the whole answer.
        Adaptive,
        /// The direct path on every segment it can take, whatever the length, and NO fallback: a stop for no fuel or
        /// no room is an error (so that a wrong direct test cannot hide behind a right whole answer).
        Direct,
        /// The whole answer always (gate 4 as built).
        Whole,
    }
    /// Sets the policy of one store. Returns what it was.
    pub fn narrow(store: &super::Store, policy: Narrow) -> Narrow {
        let code = match policy {
            Narrow::Adaptive => crate::narrow::ADAPTIVE,
            Narrow::Direct => crate::narrow::DIRECT,
            Narrow::Whole => crate::narrow::WHOLE,
        };
        match store.scan.reader.narrow.swap(code, std::sync::atomic::Ordering::Relaxed) {
            crate::narrow::DIRECT => Narrow::Direct,
            crate::narrow::WHOLE => Narrow::Whole,
            _ => Narrow::Adaptive,
        }
    }
    /// `T` of one store (narrow.rs `NARROW` when 0). Returns what it was.
    pub fn narrow_threshold(store: &super::Store, t: u32) -> u32 {
        store.scan.reader.narrow_t.swap(t, std::sync::atomic::Ordering::Relaxed)
    }
    /// Where the direct path starts (gate 4c, D300): `Adaptive` the shorter of the key's list and the rarest word's
    /// four lists; `Key` and `Word` force that start on every segment where the level is eligible (with the policy
    /// `Direct`, whatever the lengths; with `Adaptive`, a forced start still needs its list at most `T`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Start {
        Adaptive,
        Key,
        Word,
    }
    /// Sets the start of one store. Returns what it was.
    pub fn narrow_start(store: &super::Store, start: Start) -> Start {
        let code = match start {
            Start::Adaptive => 0,
            Start::Key => 1,
            Start::Word => 2,
        };
        match store.scan.reader.narrow_start.swap(code, std::sync::atomic::Ordering::Relaxed) {
            1 => Start::Key,
            2 => Start::Word,
            _ => Start::Adaptive,
        }
    }
    /// `F`, the steps of the direct path of one call of one store (narrow.rs `FUEL` when 0). Returns what it was.
    pub fn narrow_fuel(store: &super::Store, steps: u64) -> u64 {
        store.scan.reader.fuel.swap(steps, std::sync::atomic::Ordering::Relaxed)
    }
    /// What the direct path of one call of one store may hold (fast.rs `DIRECT_BUDGET`, 4 MiB, when 0).
    pub fn direct_budget(store: &super::Store, bytes: usize) -> usize {
        store.scan.reader.direct_budget.swap(bytes, std::sync::atomic::Ordering::Relaxed)
    }
    /// A hook between the read of a request count of a call and its change (B2 of the review of 2026-12-03):
    /// `which` 0 the direct count, 1 the search count. The first `parties` admissions to that count wait there for
    /// each other (5 s at most). The probe tells if they met, and the largest value the count reached.
    pub fn admission(store: &super::Store, which: u8, parties: usize) -> AdmissionProbe {
        let a = std::sync::Arc::new(crate::fast::Admission::new(which, parties));
        *store.scan.reader.admit.lock().unwrap_or_else(|e| e.into_inner()) = Some(a.clone());
        store.scan.reader.admit_on.store(true, std::sync::atomic::Ordering::Relaxed);
        AdmissionProbe(a)
    }
    /// Takes the hook of `admission` away.
    pub fn admission_off(store: &super::Store) {
        store.scan.reader.admit_on.store(false, std::sync::atomic::Ordering::Relaxed);
        *store.scan.reader.admit.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    pub struct AdmissionProbe(std::sync::Arc<crate::fast::Admission>);
    impl AdmissionProbe {
        /// The parties met (each waited for the others, not for the time out).
        pub fn met(&self) -> bool {
            self.0.met.load(std::sync::atomic::Ordering::Relaxed)
        }
        /// The largest value of the count after an admission.
        pub fn peak(&self) -> usize {
            self.0.peak.load(std::sync::atomic::Ordering::Relaxed)
        }
    }
    /// With `on`, the fuel of each call of one store keeps a log of its charges; `fuel_log` gives the log of the
    /// last call: (the primitive, the steps charged), in order.
    pub fn log_fuel(store: &super::Store, on: bool) {
        store.scan.reader.fuel_log.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    /// The preflight of the kept columns of the pieces (D196) of every segment of the store's searcher: (segment
    /// number, column, bytes its open may allocate, work, codec (255: no values), cardinality). None: declined.
    pub fn preflight(store: &super::Store) -> crate::Result<Vec<(usize, &'static str, Option<(usize, u64, u8, u8)>)>> {
        let s = store.searcher();
        let mut out = Vec::new();
        for (i, seg) in s.segment_readers().iter().enumerate() {
            for name in crate::fast::kept_names() {
                let look = crate::fast::look_column(seg.fast_fields(), name)?;
                out.push((i, name, look.map(|l| (l.bytes, l.work, l.codec, l.cardinality))));
            }
        }
        Ok(out)
    }
    /// What the preflight of one column may allocate (its reservation, fast.rs `LOOK_BYTES`).
    pub const LOOK_BYTES: usize = crate::fast::LOOK_BYTES;
    /// One numeric column of segment `seg`, for a test that measures its preflight alone (`look`) and then its open
    /// alone (`open`, from the handle the preflight kept). The reader is cloned here, outside both measures.
    pub struct Probe {
        reader: tantivy::SegmentReader,
        name: String,
        look: Option<crate::fast::Look>,
    }
    impl Probe {
        /// The preflight: the bytes its estimate gives the open (an error: declined).
        pub fn look(&mut self) -> crate::Result<usize> {
            let look = crate::fast::look_column(self.reader.fast_fields(), &self.name)?.ok_or_else(|| crate::Error::InvalidQuery("declined".into()))?;
            let bytes = look.bytes;
            self.look = Some(look);
            Ok(bytes)
        }
        pub fn open(&self) -> crate::Result<()> {
            Ok(crate::fast::open_looked(&self.reader, &self.name, self.look.as_ref().expect("look first"))?)
        }
    }
    pub fn probe(store: &super::Store, seg: usize, name: &str) -> Probe {
        Probe { reader: store.searcher().segment_readers()[seg].clone(), name: name.to_string(), look: None }
    }
    /// The column of trace ids of segment `seg` (gate 4c, D302), for a test that measures its preflight alone
    /// (`look`) and then its open with the walk of its dictionary's blocks (`open`, from the handle the preflight
    /// kept).
    pub struct ProbeIds {
        reader: tantivy::SegmentReader,
        look: Option<crate::fast::Look>,
    }
    impl ProbeIds {
        /// The preflight: the bytes its estimate gives the open (an error: declined).
        pub fn look(&mut self) -> crate::Result<usize> {
            let look = crate::fast::look_ids(self.reader.fast_fields())?.ok_or_else(|| crate::Error::InvalidQuery("declined".into()))?;
            let bytes = look.bytes;
            self.look = Some(look);
            Ok(bytes)
        }
        /// The open and the walk, stopped at the blocks that the index counts: (the largest block of the dictionary
        /// once decompressed, its blocks). An error: more blocks than the index counts.
        pub fn open(&self) -> crate::Result<(u64, u64)> {
            Ok(crate::fast::open_ids(self.look.as_ref().expect("look first"))?)
        }
        /// The blocks of the dictionary that its index counts (the preflight's; `look` first).
        pub fn index_blocks(&self) -> u64 {
            self.look.as_ref().expect("look first").dict_blocks
        }
        /// The terms of the dictionary of the column (opened here, outside both measures).
        pub fn terms(&self) -> crate::Result<usize> {
            let h = self.reader.fast_fields().dynamic_column_handles(crate::span::f::TRACE_ID)?;
            let h = h.into_iter().find(|h| h.column_type() == tantivy::columnar::ColumnType::Str).ok_or_else(|| crate::Error::InvalidQuery("no column".into()))?;
            match h.open()? {
                tantivy::columnar::DynamicColumn::Str(c) => Ok(c.dictionary().num_terms()),
                _ => Err(crate::Error::InvalidQuery("not a string column".into())),
            }
        }
    }
    pub fn probe_ids(store: &super::Store, seg: usize) -> ProbeIds {
        ProbeIds { reader: store.searcher().segment_readers()[seg].clone(), look: None }
    }
    /// The reads of Tantivy of the last call with the log on (`log_fuel`), counted at the read: [cursors opened,
    /// positions read]. A read before its charge shows as more reads than charges of OPEN or POSITIONS in its log.
    pub fn fuel_reads(store: &super::Store) -> [u64; 5] {
        let last = store.scan.reader.last_fuel.lock().unwrap_or_else(|e| e.into_inner()).clone();
        last.map(|f| f.reads()).unwrap_or_default()
    }
    pub fn fuel_log(store: &super::Store) -> Vec<(String, u64)> {
        fuel_log_all(store).into_iter().filter(|(p, _)| p != "Room" && p != "RoomCursor").collect()
    }
    thread_local! {
        /// True while this thread runs the direct path of a segment (narrow.rs `choose_and_test`): a counting
        /// allocator of a test reads it to see what the direct path allocates (B1 of the reviews of 2026-12-03).
        pub static IN_DIRECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// True while this thread opens a list (prim.rs `opening`): what it allocates then is the heap of a cursor.
        pub static IN_CURSOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// True while this thread runs gate 4's fast search of a segment (`FastWeight::answer`; not the scan that
        /// answers when it has no room, which runs today's queries).
        pub static IN_FAST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// True while this thread runs gate 5's work of a segment and text field (`ScanWeight::answer`: the count of a
        /// `contains` or `prefix` of several pieces, its own answer, the fast prefix; not the scan or today's query).
        pub static IN_GATE5: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    /// The log of the last call with its reservations too (`Room` and `RoomCursor`, bytes, not a charge), in order.
    pub fn fuel_log_all(store: &super::Store) -> Vec<(String, u64)> {
        let last = store.scan.reader.last_fuel.lock().unwrap_or_else(|e| e.into_inner()).clone();
        last.map(|f| f.log().into_iter().map(|(p, n)| (format!("{p:?}"), n)).collect()).unwrap_or_default()
    }
    /// The next segment that the fast search of one store answers waits on this hold once it holds its parts and
    /// cells (before it gives its answer).
    pub fn fast_hold(store: &super::Store, hold: std::sync::Arc<Hold>) {
        *store.scan.reader.hold.lock().unwrap_or_else(|e| e.into_inner()) = Some(hold);
    }
    /// A number for a text (FNV-1a, 64 bits). The scan search adds it up for every text it puts together
    /// (`scan_read`): a test that adds up the numbers of the texts it wrote sees a text with a byte too few or
    /// too many, which no answer shows (the end bytes of a text hold no word).
    pub fn text_sum(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
    }
    /// The references of pending spans (ANU-72 build step 3, change 3a-1; docs/DESIGN-PIECES.md 3.8): what the
    /// read-back did in this process, one number per name of `READ_BACK_NAMES`. Counts, not times.
    /// `read_back_counts` gives the same numbers for one store.
    pub static READ_BACK_DONE: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
    pub const READ_BACK_NAMES: [&str; 6] = [
        "spans read back from the write log, Durability::Os",
        "spans read back from the write log, Durability::Disk",
        "spans read back from the spool (Durability::None)",
        "spans read back in a replay (in `Store::open`)",
        // Only with the check of `READ_BACK`, which knows the batch of a span.
        "spans read back of a batch larger than max_queued_bytes",
        "reads tried a second time",
    ];
    pub fn read_back_counts(store: &super::Store) -> [u64; 6] {
        std::array::from_fn(|i| store.read_back[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Reads every pending span of the store back by its reference, on the writer thread: the spans that are
    /// accepted and not committed, without those that a later `upsert` or `delete_trace` of the same commit took
    /// away, in the order of their places: the order of the queue, but a load with no log has a second file, for the
    /// writes that ahead.rs makes. A span that cannot be read back fails the store, as it will fail the
    /// commit that needs it (the rebuild of change 3a-2): damaged bytes in the write log leave the mark
    /// `wal/DAMAGED`, a read call that fails two times leaves none. An error too: the store keeps no references
    /// (it has no pieces and makes none, and `READ_BACK` is off).
    pub fn read_back(store: &super::Store) -> crate::Result<Vec<crate::Span>> {
        store.ask(super::Msg::ReadBack)
    }
    /// Does this build read a span of the write log back with the bytes it wrote (`json::check_build`)? Every
    /// `Store::open` refuses when not. For the test of a build with a feature of `serde_json` that changes the
    /// reader (`tests/build_check.rs`).
    pub fn build_reads_back() -> bool {
        crate::json::check_build().is_ok()
    }
    /// The rebuild of a dirty trace and hour (ANU-72 build step 3, change 3a-2; docs/DESIGN-PIECES.md 3.7, 5.1):
    /// what it did in this process, one number per name of `REBUILD_NAMES`. Counts, not times. `rebuild_counts`
    /// gives the same numbers for one store. The counts of the design that need the table of a trace or the
    /// resolver of owners (the hard cases by row, texts kept, texts written whole because the trace does not
    /// share, pointer pieces, owner documents asked for, cache misses) come with that code, in gate 3b.
    pub static REBUILD_DONE: [std::sync::atomic::AtomicU64; 11] = [const { std::sync::atomic::AtomicU64::new(0) }; 11];
    pub const REBUILD_NAMES: [&str; 11] = [
        // In the place of the hard cases of the design, which come with the pointers.
        "trace hours marked dirty by the test hook",
        "trace hours rebuilt",
        "documents written by a rebuild: the copy of a committed document",
        // Each one was read back from the write log or the spool by its reference.
        "documents written by a rebuild: a pending span, read back by its reference",
        "pending documents of a dirty hour that the index had been given before the mark",
        "writes to a dirty hour that were not given to the index",
        // 5.1: the live documents of the trace, in the segments that hold the hour, whose columns a rebuild read.
        "column visits",
        "stored documents read by a rebuild",
        // 5.1: the bytes of the inputs and outputs of the documents that a rebuild wrote.
        "bytes put together",
        // Not a sum: the largest one.
        "the largest pending span that a rebuild read back, in bytes of JSON",
        // Of "trace hours rebuilt": those of the commit of `Store::open`, after it applied the write log again.
        "trace hours rebuilt in a replay",
    ];
    /// The resolver of owners (ANU-72 build step 3, change 3b-1; owners.rs, docs/DESIGN-PIECES.md 5.1): what it did
    /// in this process, one number per name of `OWNER_NAMES`. Counts, not times. `owner_counts` gives the same
    /// numbers for one store (its reads, its writer's and its scan's).
    pub static OWNERS_DONE: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
    pub const OWNER_NAMES: [&str; 6] = [
        // The live documents of a trace and hour whose own runs were read for a map: once for a resolver.
        "column visits",
        // Pieces of recipes that the document does not own, after each run is opened to its numbers.
        "pointer-piece occurrences",
        // For each text: the different owner documents of the pointer pieces it needed.
        "owner documents asked for",
        // Owner documents read from the doc store (the cache did not have their pieces).
        "cache misses: owner documents read",
        "bytes put together",
        "texts put together through owners",
    ];
    pub fn owner_counts(store: &super::Store) -> [u64; 6] {
        std::array::from_fn(|i| store.owner_counts[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    thread_local! {
        /// When Some: every stored span document that a read on this thread reads for its texts goes into it (the
        /// span of `get_span`, a row of a page with previews, an owner): (segment ordinal, document). For a count of
        /// the blocks such reads unpack (the measure of change 3b-1).
        pub static DOC_READS: std::cell::RefCell<Option<Vec<(u32, u32)>>> = const { std::cell::RefCell::new(None) };
        /// The byte limit of the cache of pieces of every resolver of owners made on this thread (the reads of a test;
        /// not the writer's rebuild, which runs on the writer thread). None: the limits of the design (owners.rs).
        pub static OWNER_CACHE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
        /// The spans that `get_trace` put together only after it read every document of the trace (an owner comes after
        /// its user), in all its calls on this thread.
        pub static TRACE_WAITED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The places of texts that the resolver of owners looked at while it read owners (owners.rs `read_owner`): one for
        /// each piece that a pointer names, not the whole text again for each owner.
        pub static OWNER_PLACES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    pub(crate) fn doc_read(seg: u32, doc: u32) {
        DOC_READS.with_borrow_mut(|r| {
            if let Some(r) = r {
                r.push((seg, doc));
            }
        });
    }
    /// The pointer writer (ANU-72 change 3b-2; docs/DESIGN-PIECES.md 3.4, 3.5, 3.7, 4.3): what it did in this
    /// process, one number per name of `PIECE_NAMES`. Counts, not times. `piece_counts` gives the same numbers for one
    /// store.
    pub static PIECES_DONE: [std::sync::atomic::AtomicU64; 32] = [const { std::sync::atomic::AtomicU64::new(0) }; 32];
    pub const PIECE_NAMES: [&str; 32] = [
        "texts cut and planned with the table of their trace and hour",
        "texts with a pointer",
        "new pieces",
        "pointer pieces",
        "copies (the copy rule: a run of repeats under 512 bytes stays own text)",
        "pieces whose hash hit a piece with other bytes (own, not in the table)",
        "seams",
        "stitches",
        "stored previews",
        "pieces the table did not learn (it holds TABLE_LIMIT entries)",
        "texts written whole because the trace does not share",
        "bytes of the texts written whole because the trace does not share",
        "texts written whole because the hour is PLAIN",
        "bytes of the texts written whole because the hour is PLAIN",
        "texts written whole because the option is off or the numbers ran out",
        "upserts",
        "hard cases, row 1 (an old version with its piece part known)",
        "hard cases, row 2 (an old version in the index: a pointer term in its own runs)",
        "upserts of an old version with own pieces in the index that row 2 proved (no pointer term)",
        "texts written to a dirty hour (not planned; the rebuild writes them whole)",
        "texts kept: an upsert sent the text of its one old version again, in its hour of a trace that shares (3.6, gate 3c)",
        "bytes of the texts kept",
        "texts of an upsert with the hash of the old text, not kept: the trial failed (3.6, point 3)",
        "texts of an upsert with the hash of an old text, not kept: two or more copies of the span id",
        "traces loaded from the index (gate 3d: a trace that was not in the cache learns its table again)",
        "traces not loaded: over a limit (the weighted cache, the table limit, the recipe numbers, the bytes held at once, the own text read), or copies of one span on a pick of the summary",
        "traces not loaded: a doubt (counts that do not agree, two owners of a number, a pointer with no owner) or an error of a read",
        "stored documents read by loads",
        "bytes of own text hashed by loads",
        "recipe numbers visited by loads",
        "own pieces learned by loads",
        "upserts not written: the last commit has the same span, every field, and other spans point to its pieces",
    ];
    /// The minute of `Writer::rest`, in ms (D680).
    pub static REST_MINUTE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60_000);
    /// How many traces and rows of the saved sums the writer of this store holds in its cache, as of its last commit or
    /// rest. 0 after a rest with every write in a commit.
    pub fn cached(store: &super::Store) -> u64 {
        store.front.as_ref().expect("a writer store").shared.cached.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// The bytes that a writer store holds to know which texts repeat (`src/seen.rs`).
    pub fn seen_bytes(store: &super::Store) -> usize {
        store.seen.as_ref().map_or(0, |s| s.bytes())
    }
    /// Gate 6: W and its reload sublimit of a writer store: [W now, W at the most, reload now, reload at the most]
    /// (bytes reserved; W's include the sublimit's).
    pub fn reload_accounts(store: &super::Store) -> [usize; 4] {
        store.accounts.as_ref().map_or([0; 4], |b| [b.w().reserved(), b.w().high(), b.reload().reserved(), b.reload().high()])
    }
    /// Gate 6: the counts of the budget of a writer store (`plan::budget::COUNT_NAMES`: what it did for room).
    pub fn budget_counts(store: &super::Store) -> [u64; 11] {
        store.accounts.as_ref().map_or([0; 11], |b| std::array::from_fn(|i| b.w().notes()[i]))
    }
    /// The texts with a pointer by who made their words (`plan::budget`): the writer thread before the table changed, the
    /// writer thread later in a load, a thread next to it, and with no room (0 in a correct build). And the most documents
    /// that waited at once (1: none waited for another one).
    pub fn words_made(store: &super::Store) -> [u64; 5] {
        store.accounts.as_ref().map_or([0; 5], |b| std::array::from_fn(|i| b.w().notes()[crate::plan::budget::WORDS_NOW + i]))
    }
    /// The writes of a load whose texts were cut next to their log record (`record_next_to_cuts`), and those that the thread
    /// next to the caller made (ahead.rs).
    pub fn cuts_aside(store: &super::Store) -> [u32; 2] {
        store.seen.as_ref().map_or([0; 2], |s| [&s.aside, &s.ahead].map(|n| n.load(std::sync::atomic::Ordering::Relaxed)))
    }
    /// Gate 6 (the ledger of the window, rule G6-BUDGET; the design of gate 6, 2.6 (a) and (c)): the three byte
    /// budgets of one store as JSON, read when it is called. W and its two sublimits (`words`, `reload`; null for a
    /// read-only store, which has no writer): limit, reserved now, high water, admissions, refusals by reason,
    /// `late` (a buffer larger than its charge) and `forced` (a charge past the limit): both 0 in a correct build;
    /// W's counts by name (`plan::budget::COUNT_NAMES`), and `w.tables`: the largest tables of one trace (after a text
    /// it planned or a load it published) and the largest at a stop (row F4). R, the reader state of the fast search, and S, the scan
    /// workspace: limit, reserved now, high water, refusals. Counts and bytes only, no text. The whole process's
    /// peak (`phys_footprint`, resident size) is the caller's (`/usr/bin/time -l` in the window).
    pub fn ledger(store: &super::Store) -> serde_json::Value {
        use serde_json::json;
        const WHY_NAMES: [&str; crate::piece_memory::WHYS] = ["table", "hours", "words", "plan", "keep", "load", "test"];
        let account = |a: &crate::piece_memory::Account| {
            let refusals: serde_json::Map<String, serde_json::Value> = WHY_NAMES.iter().zip(a.refusals()).map(|(n, v)| (n.to_string(), json!(v))).collect();
            json!({"limit": a.limit(), "reserved": a.reserved(), "high": a.high(), "granted": a.granted(), "refusals": refusals,
                "late": a.late(), "forced": a.forced()})
        };
        let (w, words, reload) = match store.accounts.as_ref() {
            Some(b) => {
                let mut w = account(b.w());
                let notes = b.w().notes();
                w["counts"] = crate::plan::budget::COUNT_NAMES.iter().zip(notes).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<_, _>>().into();
                // Row F4 of the window: the largest tables of one trace (after a text or a load), and at a stop.
                use crate::plan::budget::{LARGEST_TABLES, LARGEST_TABLES_AT_A_STOP};
                w["tables"] = json!({"largest": notes[LARGEST_TABLES], "largest_at_a_stop": notes[LARGEST_TABLES_AT_A_STOP]});
                (w, account(b.words()), account(b.reload()))
            }
            None => (serde_json::Value::Null, serde_json::Value::Null, serde_json::Value::Null),
        };
        let r = &store.scan.reader;
        let [limit, reserved, high, refusals] = r.ledger();
        let s = &store.scan.stream;
        json!({
            "schema": "magpie-budget-ledger/1",
            "w": w, "words": words, "reload": reload,
            "r": {"limit": limit, "reserved": reserved, "high": high, "refusals": refusals},
            "s": {"limit": s.limit(), "reserved": s.used(), "high": s.peak(), "refusals": s.refusals(), "most_scans_at_once": s.most_at_once()},
        })
    }
    pub fn piece_counts(store: &super::Store) -> [u64; 32] {
        std::array::from_fn(|i| store.planned[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// `bulk_counts` of every store of this process (but for the last number, which is of one store).
    pub static BULK_DONE: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
    /// Documents of this process that the writer thread made from a plan and that grew over the room that was counted
    /// for them (`Fields::texts_room`). Always 0: a load counts the memory of such a document before it is made.
    pub static DOCUMENTS_GREW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// What a writer store did with the groups of its bulk loads: groups, their segments, documents that a delete took
    /// out of a group, deletes that waited for a group, loads, the most slots of the budget in use at once (a slot: a
    /// group, or a part of one that holds more than a group may).
    pub fn bulk_counts(store: &super::Store) -> [u64; 6] {
        let shared = &store.front.as_ref().expect("a writer store").shared;
        std::array::from_fn(|i| shared.bulk[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// The texts of this process that took their first words from an earlier text of their segment, and the bytes of
    /// them that were not read again (ANU-140; crates/tantivy/src/postings/repeats.rs).
    pub fn texts_from_earlier() -> [u64; 2] {
        let c = &tantivy::postings::COUNTS;
        [&c.linked_docs, &c.linked_bytes].map(|n| n.load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Do the merges of a bulk load of this writer store wait or run, or have its readers not followed them yet? False
    /// when they are done. (Of a store that just opened: ask it some time after the open.)
    pub fn joining(store: &super::Store) -> bool {
        store.front.as_ref().expect("a writer store").shared.joining.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn rebuild_counts(store: &super::Store) -> [u64; 11] {
        std::array::from_fn(|i| store.rebuilt[i].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// The kill points inside a rebuild, for the crash test (`magpie-stress crash --rebuild`): the process aborts
    /// when a rebuild of this process passes a place for the n-th time (0: never). [0]: after the delete of a
    /// rebuild, before its first add. [1]: between two adds of one rebuild.
    pub static ABORT_IN_REBUILD: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
    /// The byte limit of the cache of pieces of every rebuild in this process (0: `owners::REBUILD_CACHE`, 32 MB).
    /// For the counts of 5.1 with a small and a large cache (`magpie-stress bigtrace-work --rebuild`).
    pub static REBUILD_CACHE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    pub(crate) fn abort_in_rebuild(place: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if ABORT_IN_REBUILD[place].load(Relaxed) > 0 && ABORT_IN_REBUILD[place].fetch_sub(1, Relaxed) == 1 {
            std::process::abort();
        }
    }
    /// Changes `DIRTY` for one open store, from the next span that its writer thread takes from the queue. Returns
    /// what it was. The store must keep references (it was opened with `DIRTY` or `READ_BACK` on, or with
    /// `Options::pieces`, or it has pieces): a rebuild reads the pending spans back, and fails the store when it
    /// cannot.
    pub fn dirty(store: &super::Store, how: u64) -> u64 {
        store.force.swap(how, std::sync::atomic::Ordering::Relaxed)
    }
    /// The writer thread of this store refuses the next `n` deletes of traces (`Store::delete_traces`, every kind)
    /// at their turn, with an `Error::InvalidQuery`, as the word limit of `contains` and `prefix` refuses a filter
    /// whose segments changed after the call (D322): the check at the call has passed, the record is written.
    /// Returns what was left of the last count. Not for a record that an open applies again.
    pub fn refuse_deletes(store: &super::Store, n: u64) -> u64 {
        store.front.as_ref().map_or(0, |f| f.shared.refuse_deletes.swap(n, std::sync::atomic::Ordering::Relaxed))
    }
    /// For the next `n` deletes of traces of this store, the search for the traces at their turn fails with an
    /// error that is not of the query (as a read of a file that fails): a failure of the writer (D68), and never a
    /// refusal. Returns what was left of the last count.
    pub fn fail_deletes(store: &super::Store, n: u64) -> u64 {
        store.front.as_ref().map_or(0, |f| f.shared.fail_deletes.swap(n, std::sync::atomic::Ordering::Relaxed))
    }
    /// The next `n` commits of this store fail as a commit fails when the system gives Tantivy no new thread (its
    /// indexing worker is started again in every `prepare_commit`; `EAGAIN`: the thread limit of the process, or
    /// `pids.max` of a container): `at` 0 before both commits, 1 between the two, as a second commit that fails (the
    /// traces index is then one commit ahead). Returns what was left of the last count. (ANU-88)
    pub fn fail_commits(store: &super::Store, n: u64, at: usize) -> u64 {
        store.front.as_ref().map_or(0, |f| f.shared.fail_commits[at].swap(n, std::sync::atomic::Ordering::Relaxed))
    }
    /// The writer thread of this store waits on `hold` between the two commits of its next commit (once): the traces
    /// index has that commit, the span index not yet. A reader of the folder sees what it sees on a busy machine, and
    /// the files are those that a writer leaves which is killed there (ANU-136).
    pub fn hold_between_commits(store: &super::Store, hold: std::sync::Arc<Hold>) {
        if let Some(f) = &store.front {
            *f.shared.between.lock().unwrap() = Some(hold);
        }
    }
    /// In the next commit of this store the two indexes meet here, once, before they end their segments: two that do it
    /// one after the other never meet (D610).
    pub fn meet_in_commit(store: &super::Store, meet: std::sync::Arc<std::sync::Barrier>) {
        if let Some(f) = &store.front {
            *f.shared.meet.lock().unwrap() = Some(meet);
        }
    }
    /// The look of a backup at the writer lock (`store::writer_runs`).
    pub fn writer_runs(dir: &std::path::Path) -> crate::Result<bool> {
        super::writer_runs(dir)
    }
    /// The free space that this store sees on its volume, for its reserve (`Options::min_free_bytes`, space.rs):
    /// `Some(bytes)`, or `None` for the real volume again.
    pub fn free_bytes(store: &super::Store, bytes: Option<u64>) {
        if let Some(f) = &store.front {
            f.space.pretend.store(bytes.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// (free, total) bytes of the volume of a folder, as the reserve reads them.
    pub fn volume(dir: &std::path::Path) -> std::io::Result<(u64, u64)> {
        crate::space::volume(dir)
    }
    /// What the reserve of this store counts: [the bytes in the queue to the writer thread, the bytes handed to the
    /// index and in no commit, the room for the merges of the span index that run, of the traces index].
    pub fn pending_bytes(store: &super::Store) -> [u64; 4] {
        use std::sync::atomic::Ordering::Relaxed;
        store.front.as_ref().map_or([0; 4], |f| [*f.shared.queued.lock().unwrap() as u64, f.shared.indexed.load(Relaxed), f.shared.merging[0].load(Relaxed), f.shared.merging[1].load(Relaxed)])
    }
    thread_local! {
        /// The free space that a store which this thread opens sees from its open on (`free_bytes` changes it).
        pub static FREE_BYTES: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }
    /// How often the mark `wal/DAMAGED` was flushed to the drive in this process: [the file, its folder].
    pub static MARK_FLUSHES: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
    /// A place where one thread waits for a test (`HOLD`). For one store or one thread, not for the whole process
    /// as `hold` is: tests of one file can use it side by side. The thread sets `waiting` and goes on when
    /// `release` is true. Set `release` on every way out of the test (a guard with a `Drop`): a writer thread that
    /// waits keeps its store from closing.
    #[derive(Default)]
    pub struct Hold {
        pub waiting: std::sync::atomic::AtomicBool,
        pub release: std::sync::atomic::AtomicBool,
    }
    impl Hold {
        pub(crate) fn wait(&self) {
            use std::sync::atomic::Ordering::Relaxed;
            self.waiting.store(true, Relaxed);
            while !self.release.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
    /// The thread waits here if its `HOLD` names this place (once).
    pub(crate) fn hold_here(place: u8) {
        if let Some(h) = take_hold(place) {
            h.wait();
        }
    }
    pub(crate) fn take_hold(place: u8) -> Option<std::sync::Arc<Hold>> {
        HOLD.with_borrow_mut(|h| if h.as_ref().is_some_and(|(at, _)| *at == place) { h.take().map(|(_, hold)| hold) } else { None })
    }
    thread_local! {
        /// The test hook of the dirty mark (ANU-72 build step 3, change 3a-2; docs/DESIGN-PIECES.md 3.7 and section
        /// 13). A store that this thread opens marks trace hours dirty by itself, as a hard case will from gate 3b
        /// on: when its writer thread takes a span from the queue, the hour of that span of its trace gets dirty.
        /// 0: never (every store of the product). 1: with every span, so every trace hour that a commit writes to
        /// is rebuilt. Any other number is a seed: with one span in three, by a generator that starts from the
        /// seed. Also in the replay of `open`. Such a store keeps references, as a store with pieces does (a
        /// rebuild reads the pending spans back). `dirty` changes it for one open store.
        pub static DIRTY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The tables of a store that this thread opens stop learning at this many entries for a trace
        /// (docs/DESIGN-PIECES.md 3.4; 0: `plan::TABLE_LIMIT`, 65,536).
        pub static TABLE_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// The limits of a load (gate 3d, `load::Limits`) of a store that this thread opens: [recipe numbers,
        /// projected bytes, own text bytes, refuse as a doubt after this many stored documents]; 0: the default
        /// (`load::LOAD_RECIPE`, `LOAD_BYTES`, `LOAD_TEXT`; never).
        pub static LOAD_LIMITS: std::cell::Cell<[u64; 4]> = const { std::cell::Cell::new([0; 4]) };
        /// Gate 6 (the window's rows F3 and F4, `docs/gate6/acceptance.md`): the byte budget W of the writer's pieces
        /// of a store that this thread opens, and with it its sublimits (`plan::Budget::of`: the word cache an
        /// eighth of it, the reload sublimit a quarter); 0: the constants (`plan::budget::WRITER_BYTES`, 128 MiB).
        /// For the bench of the gate 6 window and the tests only (D357: W has no option at launch): never an option
        /// of a user. `ledger` gives the limits a store has.
        pub static WRITER_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// The counter of piece numbers of a store that this thread opens starts at least here (a test of numbers
        /// above `u32::MAX`, and of the numbers running out at 2^56: `plan::MAX_PIECE`).
        pub static NEXT_PIECE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The writer thread of a store that this thread opens panics in its first rebuild (not in the commits of
        /// `open`).
        pub static PANIC_IN_REBUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A store that this thread opens keeps a reference for each pending span, also when it has no pieces (and
        /// with `Durability::None` it writes the spool), and before EACH commit, also the commits of `open`, it
        /// reads every pending span back by its reference and compares it with the span that `apply` got: every
        /// field, the three costs bit for bit. A span that differs fails the commit and the store.
        pub static READ_BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Which read calls of the read-back of a store that this thread opens fail: bit 0 is its first read call,
        /// bit 1 its second, and so on. The bytes on disk are not touched. (1: the first call fails, and the second
        /// try reads the span. 3: both tries of the first span fail in the call. 2: the first try reads, and if
        /// its bytes are wrong the second try fails in the call.)
        pub static FAIL_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// Which read calls of the read-back of a store that this thread opens get WRONG BYTES: a bit for each
        /// call, as `FAIL_READS`. One bit of what was read is changed in memory; the file is not touched. (1: the
        /// first try gets wrong bytes, the second reads the span.)
        pub static WRONG_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// The first so many deletes of a file of the write log or of the spool fail, in a store that this thread
        /// opens (the deletes of a commit, not those of the open).
        pub static FAIL_UNLINKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        /// The next append of a record to a write log or a spool that this thread makes (its next write) writes
        /// every block of the record but the last (`wal::Bytes`), then the first half of the last block, and fails.
        /// A record of one block (every record under 1 MiB, with the blocks of the product): its first half.
        pub static FAIL_APPEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The size of the blocks that hold the bytes of a record of the write log that this thread makes
        /// (`wal::Bytes`). 0: the size of the product, `wal::BLOCK`. With a small size, records of a few spans
        /// are in many blocks, and spans go over the edges of blocks (the model test; the crash test). The start
        /// value of a thread: `MAGPIE_TESTING_RECORD_BLOCK=<bytes>`. ONLY in a build with the test feature
        /// `test-record-blocks` (`RECORD_BLOCK_SWITCH`): an ordinary build reads no variable and makes every
        /// record in blocks of `wal::BLOCK`, whatever this says (`record_block`).
        pub static RECORD_BLOCK: std::cell::Cell<usize> = std::cell::Cell::new(if RECORD_BLOCK_SWITCH { std::env::var("MAGPIE_TESTING_RECORD_BLOCK").ok().and_then(|v| v.parse().ok()).unwrap_or(0) } else { 0 });
        /// The writer thread of a store that this thread opens gets an error (not a panic) in its first batch of
        /// spans, after it gave the first span of the batch to the index.
        pub static FAIL_APPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The next opens for writing on this thread, this many, get no thread for the writer of the store: the
        /// open fails with the error of the system (`EAGAIN`), after it made the files of a new store. (ANU-88)
        pub static NO_THREAD_AT_OPEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// The next open for writing on this thread decides this many deletes of its replay that have no outcome in
        /// the log (a process that stopped before the outcome) as refused at their turn, as `refuse_deletes` does
        /// for the writer thread: a decision that a later replay with no switch would not make (the real limit
        /// needs a segment that changes). The open takes the whole count. (ANU-149)
        pub static REFUSE_AT_OPEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// Where a thread waits on a `Hold`, once. Place 1: the writer thread of the next store that this thread
        /// opens, at the start of its next commit that a caller asked for or the timer started. Place 2: this
        /// thread, in its next write, after its first look at the failed state of the store and before it takes
        /// the lock of the write log.
        pub static HOLD: std::cell::RefCell<Option<(u8, std::sync::Arc<Hold>)>> = const { std::cell::RefCell::new(None) };
    }
    /// Every backup of this process (backup.rs) stops the process (`abort`, no clean-up) right after its step with
    /// this number (1: the first; the names: `BACKUP_STEPS`). 0: never. For the tests of a crash in the middle of a
    /// backup: the store must stay as it was, and the copy must be refused or whole.
    pub static BACKUP_ABORT_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    thread_local! {
        /// The waits of a backup that this thread makes, in ms (backup.rs `snapshot`): [the end of its wait for a
        /// whole commit, the first line that says that it waits, the time between two such lines].
        pub static BACKUP_WAIT: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new(crate::backup::WAIT_MS) };
        /// How long a read-only open of this thread waits for a live writer between its two commits, in ms
        /// (`Follow::open`).
        pub static OPEN_WAIT_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(super::OPEN_WAIT_MS) };
        /// When Some, the backups that this thread makes write the name of each of their steps here, in order.
        pub static BACKUP_STEPS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
        /// When Some, the backups that this thread makes write the name of each file and folder of the copy that they
        /// flush here, in order (as `UPGRADE_FLUSHED`).
        pub static BACKUP_FLUSHED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
        /// The next backup that this thread makes calls this once, after it read both `meta.json` of a whole commit
        /// and before it opens the first file that they name (backup.rs `snapshot`): for a test that changes the
        /// store in that moment (a purge that removes a pack file of the commit).
        #[allow(clippy::type_complexity)]
        pub static BACKUP_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        /// The next backup that this thread makes waits on the `Hold` after it copied this many files (once).
        pub static BACKUP_HOLD: std::cell::RefCell<Option<(usize, std::sync::Arc<Hold>)>> = const { std::cell::RefCell::new(None) };
    }
    /// Every upgrade, finalize and undo of this process (store/upgrade.rs) stops the process (`abort`, no clean-up)
    /// right after its step with this number (1: the first; the names: `UPGRADE_STEPS`). 0: never.
    pub static UPGRADE_ABORT_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The same, with a panic before the step, once: the next upgrade of the process runs. 0: never.
    pub static UPGRADE_PANIC_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The step with this number of every such call of the process waits before it runs while this file is there.
    pub static UPGRADE_HOLD: std::sync::Mutex<Option<(u64, std::path::PathBuf)>> = std::sync::Mutex::new(None);
    /// `QUERIES_CHANGE` for every thread of the process.
    pub static QUERIES_CHANGE_ALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The threads that read the source and the new generation in every upgrade of this process (store/upgrade.rs
    /// `Workers`). 0: what the machine and the options say.
    pub static UPGRADE_WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// The packs that the upgrades of this process do NOT carry, as if this build did not keep their format
    /// (store/upgrade.rs `carried_packs`; docs/pack-design.md section 10): bit `i` is the pack with id `i` (ids
    /// under 64), `u64::MAX` every pack. Their rows are read and written as live spans. 0: every pack is carried.
    pub static UPGRADE_UNPACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// With true: the upgrades of this process carry each pack as a copy, as on a volume with no hard links.
    pub static UPGRADE_NO_LINKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// What the last upgrade of this process did with packs: [packs carried by a hard link, packs carried by a copy,
    /// packs whose rows became live spans, packed spans carried, previews of them read from a pack, frames of the
    /// source that it unpacked, readers of packs that it opened].
    /// What the last relink of this process did with the files of the source: [hard links, copies].
    pub static UPGRADE_LINKS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
    /// A relink that goes wrong on purpose, so that its check must refuse the generation. 1: a copy (no hard links)
    /// has one wrong byte. 2: the new `meta.json` of an index with two segments or more names one less. 0: off.
    pub static UPGRADE_LINK_WRONG: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    pub static UPGRADE_PACKS: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];
    /// The rules of this build refuse a span that an older build took (`upgrade::Step::rules_change`): with this
    /// on, `Span::rules` refuses a span of the kind `RULES_CHANGE_KIND`. For the whole process (the rules are asked
    /// on the thread of the caller and on the writer thread).
    pub static RULES_CHANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The kind of a span that `Span::rules` refuses while `RULES_CHANGE` is on.
    pub const RULES_CHANGE_KIND: &str = "magpie.test.old-rule";
    /// What `UPGRADE_HOOK` holds.
    pub type UpgradeHook = std::rc::Rc<dyn Fn(&str)>;
    thread_local! {
        /// When Some, the upgrades, finalizes and undos that this thread makes write the name of each of their
        /// steps here, in order.
        pub static UPGRADE_STEPS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
        /// The step with this number (1: the first) of every such call of this thread is an error, and is not
        /// done. 0: never.
        pub static UPGRADE_FAIL_AT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// When Some, such a call of this thread writes here what it flushes to the drive itself (a file, a
        /// folder), in order: the name of the thing, as publish names it.
        pub static UPGRADE_FLUSHED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
        /// A rebuild of this thread changes spans on their way into the new generation, to show that its check
        /// finds it: 1: the first span (one more character in its output). 2: every copy of the span `s1` of the
        /// trace `t0000` in the same way (two equal copies stay equal: a sum by XOR does not see it). 3: a carried
        /// packed span (it names the row after its own). 4: the kept output of a carried span. 0: nothing.
        pub static UPGRADE_CHANGE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
        /// The walks of the upgrades of this thread give their rows in parts of at most this many (store/upgrade.rs
        /// `Source::walk`), so that a small store is built in many batches and many commits. 0: as the product.
        pub static UPGRADE_PART_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// The upgrades of this thread act as a step that changes what a query means (docs/DESIGN-UPGRADE.md B2,
        /// B7; `upgrade::Step::queries_change`): the tail is written again, and no delete of it is run.
        pub static QUERIES_CHANGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Called with the name of each step of such a call of this thread, before the step runs.
        pub static UPGRADE_HOOK: std::cell::RefCell<Option<UpgradeHook>> = const { std::cell::RefCell::new(None) };
    }
    /// The test switch of the generation layout (docs/DESIGN-UPGRADE.md B12, gate L) is there: only in a build with
    /// the test feature `test-gen-layout`, and in the unit tests of this crate.
    pub const GEN_LAYOUT_SWITCH: bool = cfg!(any(test, feature = "test-gen-layout"));
    /// The words that only a build with the test feature `test-gen-layout` has in its file (`release-check.sh`).
    #[cfg(feature = "test-gen-layout")]
    pub static GEN_LAYOUT_MARK: &str = "magpiedb-built-with-test-feature:test-gen-layout";
    thread_local! {
        /// With this on, every NEW store that this thread makes is made as an upgraded store is laid out: its files
        /// in `gen-0000000002/` of the store folder, its record with `"generation":2`, and in the store folder a
        /// whole OLD store of other content (the decoy: the files of `testdata/stores/v14-damaged` and one segment
        /// file that no commit names, in both index folders, and one file in `spool/`). Code that joins a file name
        /// onto the store folder, and not onto the live folder (door.rs `live`), then reads or changes the decoy:
        /// the answers are of other content, and the decoy is compared with its source at every close of a writer
        /// (`check_decoy`, `DECOY_CHANGED`). 0: off. 1: as above. 2: the generation and NO decoy: the store folder holds
        /// the record, the lock and the generation only, as after `--finalize` (code that asks the store folder for a
        /// file of the store then finds none). The start value of a thread: `MAGPIE_TESTING_GEN_LAYOUT=1` (or `2`).
        /// ONLY in a build with the test feature `test-gen-layout` (`GEN_LAYOUT_SWITCH`): an ordinary build reads no
        /// variable.
        pub static GEN_LAYOUT: std::cell::Cell<u8> = std::cell::Cell::new(if GEN_LAYOUT_SWITCH { std::env::var("MAGPIE_TESTING_GEN_LAYOUT").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 2).unwrap_or(0) } else { 0 });
    }
    /// Checks of a decoy that found it changed, in this process.
    pub static DECOY_CHANGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// `GEN_LAYOUT` of this thread. Always 0 in an ordinary build.
    pub(crate) fn gen_layout() -> u8 {
        #[cfg(feature = "test-gen-layout")]
        if std::hint::black_box(GEN_LAYOUT_MARK).is_empty() {
            return 0;
        }
        if GEN_LAYOUT_SWITCH {
            GEN_LAYOUT.get()
        } else {
            0
        }
    }
    /// The folder of the live files of the store in `dir`, for a test that looks into the files of a store (its
    /// `meta.json`, `traces/`, `wal/`, `spool/`, a segment file): the store folder, or its generation (door.rs
    /// `live`), also of a store of an older number that this build upgrades. A folder with no record, or with a record
    /// that this build refuses: `dir`.
    pub fn live(dir: impl AsRef<std::path::Path>) -> std::path::PathBuf {
        crate::door::live_or_source(dir.as_ref()).unwrap_or_else(|_| dir.as_ref().to_path_buf())
    }
    /// For a test that copies the files of a store by hand into `dst` (a "crash copy"): keeps the layout of the
    /// store in `src`. A store in the generation layout: everything of its store folder but the live generation
    /// (the record, the old store) is copied into `dst`, and the answer is the folder of the same generation in
    /// `dst`, made. Else: `dst`. The test then copies the files of `live(src)` into the answer.
    pub fn copy_layout(src: impl AsRef<std::path::Path>, dst: impl AsRef<std::path::Path>) -> std::io::Result<std::path::PathBuf> {
        let (src, dst) = (src.as_ref(), dst.as_ref());
        let from = live(src);
        if from == src {
            return Ok(dst.to_path_buf());
        }
        for sub in ["", "traces", "wal", "spool"] {
            let Ok(list) = std::fs::read_dir(src.join(sub)) else { continue };
            std::fs::create_dir_all(dst.join(sub))?;
            for e in list {
                let e = e?;
                if e.file_type()?.is_file() && e.file_name() != super::WRITER_LOCK {
                    std::fs::copy(e.path(), dst.join(sub).join(e.file_name()))?;
                }
            }
        }
        let to = dst.join(from.file_name().expect("a generation folder"));
        std::fs::create_dir_all(&to)?;
        Ok(to)
    }
    /// The mark that the decoy of a store folder is whole (written last).
    pub(crate) const DECOY_MARK: &str = ".decoy";
    /// The files of the decoy: their paths under the store folder, and their bytes.
    fn decoy_files() -> std::io::Result<&'static std::collections::BTreeMap<String, Vec<u8>>> {
        static FILES: std::sync::OnceLock<std::collections::BTreeMap<String, Vec<u8>>> = std::sync::OnceLock::new();
        if let Some(f) = FILES.get() {
            return Ok(f);
        }
        // The path of the repository is in a build with the switch only.
        #[cfg(any(test, feature = "test-gen-layout"))]
        let from = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/stores/v14-damaged"));
        #[cfg(not(any(test, feature = "test-gen-layout")))]
        let from = std::path::Path::new("");
        let mut files = std::collections::BTreeMap::new();
        for sub in ["", "traces", "wal"] {
            for e in std::fs::read_dir(from.join(sub))? {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                let skip = sub.is_empty() && (name.starts_with("expected") || ["seed.json", crate::door::RECORD, super::WRITER_LOCK].contains(&name.as_str()));
                if e.file_type()?.is_file() && !skip {
                    files.insert(if sub.is_empty() { name } else { format!("{sub}/{name}") }, std::fs::read(e.path())?);
                }
            }
        }
        // A segment file that no commit names, in both index folders (an open that cleans the store folder removes
        // it), and a file of a spool (an open that empties the spool of the store folder removes it).
        for name in ["00000000000000000000000000000abc.store", "traces/00000000000000000000000000000abc.store", "spool/0000000000000001.spool"] {
            files.insert(name.to_string(), b"the decoy".to_vec());
        }
        Ok(FILES.get_or_init(|| files))
    }
    /// A new store in the generation layout (`GEN_LAYOUT`): the folder of generation 2, then the record that names
    /// it, then the decoy. (A stop between the folder and the record leaves a folder that the door refuses: a test
    /// that kills a process there must make its store again.) The answer: the live folder.
    pub(crate) fn new_store_in_a_generation(root: &std::path::Path) -> crate::Result<std::path::PathBuf> {
        let live = root.join(crate::door::gen_name(2));
        std::fs::create_dir_all(&live)?;
        crate::door::write_record_bytes(root, &crate::door::record_of(Some(2)))?;
        Ok(live)
    }
    /// Makes sure that the decoy of the store in `root` is there (a store whose making stopped before the mark
    /// gets it again). The answer: `root`, for the check at the close.
    pub(crate) fn decoy(root: &std::path::Path) -> crate::Result<std::path::PathBuf> {
        if !root.join(DECOY_MARK).exists() {
            for sub in ["traces", "wal", "spool"] {
                std::fs::create_dir_all(root.join(sub))?;
            }
            for (name, bytes) in decoy_files()? {
                std::fs::write(root.join(name), bytes)?;
            }
            std::fs::write(root.join(DECOY_MARK), b"")?;
        }
        Ok(root.to_path_buf())
    }
    /// What of the decoy of `root` is not as its source: a file that is gone, changed, or new in the store folder.
    pub fn decoy_changes(root: &std::path::Path) -> std::io::Result<Vec<String>> {
        let want = decoy_files()?;
        let mut changes = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for sub in ["", "traces", "wal", "spool"] {
            for e in std::fs::read_dir(root.join(sub))? {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                let key = if sub.is_empty() { name.clone() } else { format!("{sub}/{name}") };
                if !e.file_type()?.is_file() {
                    // The folders of the decoy and of the generations, and a folder with a dot at the start of its
                    // name (never a folder of a store: a tool's own, as `.log-copy` of `magpie-stress crash --sink`);
                    // any other folder is new.
                    if !(sub.is_empty() && (name.starts_with('.') || ["traces", "wal", "spool"].contains(&name.as_str()) || crate::door::gen_number(&name).is_some())) {
                        changes.push(format!("{key}: a new folder"));
                    }
                    continue;
                }
                match want.get(&key) {
                    Some(bytes) => {
                        seen.insert(key.clone());
                        if std::fs::read(e.path())? != *bytes {
                            changes.push(format!("{key}: changed"));
                        }
                    }
                    // Files of the store folder itself: the record, the locks and marks (names with a dot), the
                    // files of the S3 writer, the file of an upgrade.
                    None if sub.is_empty() && (name.starts_with('.') || [crate::door::RECORD, "s3-writer.lock", "s3-writer.json", "s3-writer.json.tmp", crate::upgrade::STATE, crate::store::upgrade::UNDO_MARK].contains(&name.as_str())) => {}
                    None => changes.push(format!("{key}: a new file")),
                }
            }
        }
        changes.extend(want.keys().filter(|k| !seen.contains(*k)).map(|k| format!("{k}: gone")));
        Ok(changes)
    }
    /// The decoy of `root` must be as its source (U-test of gate L: `the_decoy_is_untouched`). Called when a writer
    /// of a store with a decoy closes. A change: counted, printed, and a panic (not during another panic).
    pub(crate) fn check_decoy(root: &std::path::Path) {
        // The mark is gone: a finalize of an upgrade removed the old store of the store folder, as it must.
        if root.exists() && !root.join(DECOY_MARK).exists() {
            return;
        }
        let changes = match decoy_changes(root) {
            Ok(c) if c.is_empty() => return,
            // The folder is gone (a test removed its store before the close): nothing to compare.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !root.join(DECOY_MARK).exists() => return,
            Ok(c) => c,
            Err(e) => vec![format!("the decoy cannot be read: {e}")],
        };
        DECOY_CHANGED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let msg = format!("{}: the old store in the store folder (the decoy of the generation layout) was changed: {changes:?}. Some code used the store folder where it must use the live folder (door.rs `live`)", root.display());
        eprintln!("{msg}");
        if !std::thread::panicking() {
            panic!("{msg}");
        }
    }
    /// With this on, each commit counts what the cache of span facts holds (a pass over the cache): `CACHE_HELD`.
    pub static MEASURE_CACHE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Spans in the cache, and the bytes they hold there: the structs, their strings and the tables, by capacity.
    /// Not counted: what the allocator adds to each block.
    pub static CACHE_HELD: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
}

/// A packed span that an upgrade in place carries (docs/pack-design.md section 10; `Store::prepare_carry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Carried {
    /// The id of its pack and its row there: the two numbers of its document.
    pub pack: u64,
    pub row: u64,
    /// The span has an input, an output: what the columns of the source say. The texts are in the pack.
    pub has: [bool; 2],
    /// What a summary keeps of its input and of its output (`SpanFact::texts`), when the upgrade knows them. None:
    /// only the pack has them (a summary that needs one reads the row, once the span is in a commit).
    pub kept: Option<[Box<str>; 2]>,
}

/// One span of a write, ready for the writer thread.
struct Item {
    trace_id: String,
    fact: SpanFact,
    /// The bytes of its input and its output.
    text: u64,
    /// The bytes of its texts (`span_texts`): what the queue to the writer thread and the count of a commit hold of it.
    texts: usize,
    /// Its document, without the texts in `cuts`, and the memory that it holds, with these texts.
    doc: TantivyDocument,
    held: usize,
    /// Its input and its output when the caller cut them (a store with `Options::pieces`): the writer thread plans
    /// them, or writes them whole, into `doc` (`Fields::put_texts`).
    cuts: [Option<Box<CutText>>; 2],
    /// The span itself, for the check of `testing::READ_BACK` only.
    kept: Option<Box<Span>>,
    /// The writer's counter of pieces moves to at least this number before the span is applied (0 but for a
    /// document laid out by hand, `testing::BY_HAND`: its own numbers are given).
    at_least: u64,
}

/// The documents of a batch that wait, in the order of the writes: from the first one whose words are made later on. With
/// none (no load, or pieces off) it is one: `Writer::finish_texts` comes after each span.
struct Waiting {
    docs: Vec<WaitingDoc>,
    room: crate::plan::Room,
    /// Of the documents of the batch that the group has: their text, as it was sent, and the memory they hold.
    text: usize,
    held: usize,
}

struct WaitingDoc {
    /// Its place in the batch, and the number of its trace.
    item: usize,
    trace: u64,
    doc: TantivyDocument,
    text: usize,
    held: usize,
    plans: [Option<Planned>; 2],
    /// Of a plan that is not finished: the cut text, without the text itself (`Writer::batch_texts` has it).
    cuts: [Option<Box<CutText>>; 2],
}

/// The threads that make the words of the texts of a load, at most (`plan::finish_all`, F210); never more than the load has
/// workers.
const WORD_THREADS: usize = 4;
/// With less text than this a thread costs more than it brings.
const WORD_THREADS_FROM: usize = 256 << 10;
/// In a load the texts of a write of this many bytes are cut on a thread of their own (`record_next_to_cuts`), and a thread
/// next to the caller does all that work (ahead.rs).
const CUT_ASIDE: usize = 512 << 10;

/// A write, ready for the index: validated, documents built.
enum Prepared {
    /// Per span: its trace id, its fact, its text bytes, its document, and how many pieces its input and its
    /// output have (`Fields::to_doc`; the writer thread gives them their numbers).
    /// The last of an item: the span itself, for the check of `testing::READ_BACK` only (None else). It is a part
    /// of its item, so it cannot get out of step with the item when the references do.
    /// `places`: where the JSON of each span is in the log record of the batch, in the order of `items` (empty: the
    /// store keeps no references).
    Spans { replace: bool, items: Vec<Item>, places: Vec<Place> },
    /// The key and the document of each score, and the bytes that the scores count until their commit (`score_bytes`).
    Scores(Vec<(Term, TantivyDocument)>, usize),
    DeleteTrace(String),
    /// A record that changes nothing: the outcome of a delete (`Op::DeleteOutcome`, ANU-149), or a delete that was
    /// refused in its first run. Only its number counts: the next commit holds it.
    Nothing,
}

/// A write between its two halves (`Store::prepare`, `Store::put`).
pub(crate) struct Batch {
    /// Spans, or scores (`Store::prepare_replay_scores`).
    spans: usize,
    /// What it counts in the queue.
    bytes: usize,
    record: Option<Record>,
    op: Prepared,
    /// What the mask policy matched in it.
    masked: Option<Vec<u64>>,
}

enum Msg {
    /// `at`: the number of the record, and where it is in the write log or the spool.
    /// `ahead`: it came through the thread next to the caller (`Shared::ahead`).
    Op { at: Appended, bytes: usize, op: Prepared, ahead: bool },
    /// A write of a load, for the thread `magpie-ahead`, which makes an `Op` of it (ahead.rs).
    Later(ahead::Later),
    /// `testing::read_back`.
    ReadBack(mpsc::SyncSender<Result<Vec<Span>>>),
    /// `Store::drop_before`, or the retention timer (no answer). `cutoff` is a whole hour.
    Drop { seq: u64, cutoff: i64, ack: Option<mpsc::SyncSender<Result<DropReport>>> },
    /// `Store::delete_traces`: commit everything before this message, then the delete, then answer, with the number
    /// of the last record of the delete (its outcome, ANU-149).
    Delete { seq: u64, what: DeleteTraces, ack: mpsc::SyncSender<(Result<DeleteReport>, u64)> },
    /// One round of `Store::purge_deleted` (`Writer::purge_round`).
    Purge { first: bool, clean: HashSet<SegmentId>, ack: mpsc::SyncSender<Result<Vec<delete::Rewrite>>> },
    /// The end of `Store::purge_deleted` (`Writer::purge_end`).
    Purged(mpsc::SyncSender<Result<Option<Vec<SegmentId>>>>),
    /// Commit everything before this message, then answer.
    Flush(mpsc::SyncSender<Result<u64>>),
    /// Commit, wait for merges, answer, stop.
    Close(mpsc::SyncSender<Result<()>>),
    /// `Store::set_retention`: the retention from now on. The timer looks at once.
    Retention(Option<Duration>),
    /// A pack job starts (store/pack_job.rs; docs/pack-design.md 5.2, step 1): the writer watches its candidates.
    PackWatch { ask: publish::Ask, ack: mpsc::SyncSender<Result<publish::Watched>> },
    /// The swap of a pack (5.4, `Writer::pack_publish`).
    PackPublish { ready: Box<publish::Ready>, ack: mpsc::SyncSender<Result<publish::Outcome>> },
    /// Packs that are made again or that leave, in one commit (section 9, `Writer::pack_again`; gate 8).
    PackAgain { changes: Vec<pack_again::Change>, ack: mpsc::SyncSender<Result<pack_again::Changed>> },
}

/// Shared by the callers and the writer thread.
#[derive(Default)]
struct Shared {
    /// Bytes of spans and scores accepted but not yet indexed.
    queued: Mutex<usize>,
    /// Of those, the writes that go through the thread next to the caller of a load (ahead.rs `queue_limit`). Changed with
    /// the lock of `queued` only.
    ahead: std::sync::atomic::AtomicUsize,
    space: Condvar,
    /// The first error of the writer thread. After it, every write and commit fails with this text.
    failed: Mutex<Option<String>>,
    /// `testing::refuse_deletes`: the writer thread refuses this many of the next deletes of traces at their turn.
    refuse_deletes: std::sync::atomic::AtomicU64,
    /// `testing::fail_deletes`: for this many of the next deletes of traces, the search for the traces fails.
    fail_deletes: std::sync::atomic::AtomicU64,
    /// `testing::fail_commits`: this many of the next commits fail, at the traces index, at the span index.
    fail_commits: [std::sync::atomic::AtomicU64; 2],
    /// `testing::hold_between_commits`.
    between: Mutex<Option<Arc<testing::Hold>>>,
    /// `testing::meet_in_commit`.
    meet: Mutex<Option<Arc<std::sync::Barrier>>>,
    /// Bytes of spans and scores that the writer thread has handed to the index and that no commit holds yet
    /// (`Writer::uncommitted_bytes`, written here after each message): for the reserve (`pending`).
    indexed: std::sync::atomic::AtomicU64,
    /// The room that the merges which run now still need: of the span index, of the traces index. Written by the
    /// merge rules when they are asked (merge.rs `Room`): the bytes of the segments that the running merges hold,
    /// times `MERGE_ROOM`. For the reserve too.
    merging: [std::sync::atomic::AtomicU64; 2],
    /// `testing::bulk_counts`.
    bulk: crate::bulk::Counts,
    /// The groups of a bulk load are on (`Store::loading`).
    loading: AtomicBool,
    /// The writes that the thread next to the caller of a load has and has not made yet, and the bytes that it still writes
    /// to the spool for them: the disk does not show those yet (ahead.rs `Held`).
    later: std::sync::atomic::AtomicUsize,
    unspooled: std::sync::atomic::AtomicU64,
    /// `testing::joining`.
    joining: AtomicBool,
    /// `testing::cached`.
    cached: std::sync::atomic::AtomicU64,
}

impl Shared {
    /// A write counts `to` bytes in the queue now, not `from` (0: it has left), and who waits for room looks again.
    fn recount(&self, from: usize, to: usize, ahead: bool) {
        let mut queued = self.queued.lock().unwrap();
        *queued = *queued + to - from;
        if ahead {
            self.ahead.store(self.ahead.load(Relaxed) + to - from, Relaxed);
        }
        drop(queued);
        self.space.notify_all();
    }
}

/// If a thread of the store ends by a panic, a caller that waits for room in the queue would wait for ever: nobody
/// else takes spans out of it. This says that the store failed and wakes the callers. (Found with a planted bug
/// that made `Facts::take` panic: a model test then hung in `Store::submit`. ANU-64.)
struct Panicked(Arc<Shared>, &'static str);

impl Drop for Panicked {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| self.1.into());
            // With the lock of the callers' wait, so that none misses the call between its look and its wait.
            let _queued = self.0.queued.lock().unwrap_or_else(|e| e.into_inner());
            self.0.space.notify_all();
        }
    }
}

use crate::space::{COMMIT_ROOM, MERGE_ROOM};

/// The room that a store still needs on its volume for what it has taken (space.rs): for the commit of the accepted
/// writes that no commit holds yet (those in the queue to the writer thread, and those that it has handed to the
/// index since the last commit), for their records that are not in the spool yet, and for the merges that run.
fn pending(shared: &Shared) -> u64 {
    let merging: u64 = shared.merging.iter().map(|m| m.load(Relaxed)).sum();
    let waiting = (*shared.queued.lock().unwrap() as u64).saturating_add(shared.indexed.load(Relaxed));
    waiting.saturating_mul(COMMIT_ROOM).saturating_add(merging).saturating_add(shared.unspooled.load(Relaxed))
}

/// The look of a merge rule at the room on the disk (merge.rs `Room`), for the span index (`which` 0) or the traces
/// index (1): it writes down what the running merges still need, and lets a new merge start only when the volume
/// has the reserve, the room for everything that waits, and the room for its new segment.
fn merge_room(space: &Arc<crate::space::Space>, shared: &Arc<Shared>, which: usize) -> crate::merge::Room {
    let (space, shared) = (space.clone(), shared.clone());
    Arc::new(move |running: u64, wanted: u64| {
        shared.merging[which].store(running.saturating_mul(MERGE_ROOM), Relaxed);
        wanted == 0 || space.merge_room(pending(&shared), wanted.saturating_mul(MERGE_ROOM))
    })
}

/// The writer thread's state. It owns the index writers: no lock is held while it indexes or commits.
struct Writer {
    /// The groups of a bulk load: segments of the span index that are made side by side (bulk.rs). Before `index`: its
    /// threads end first, however this ends.
    bulk: Bulk,
    /// Spans.
    index: Drained,
    /// Trace summaries, scores and the commit record.
    traces: Drained,
    fields: Fields,
    reader: IndexReader,
    treader: IndexReader,
    snap: Snapshot,
    wal: Arc<Mutex<Wal>>,
    /// The callers' end of the queue (`Front::tx`), for the retention timer. None until the thread starts, and
    /// after the store stopped.
    tx: Queue,
    pending: HashMap<String, PendingTrace>,
    cache: FactCache,
    known: known::Known,
    /// `known::INLINE_IDS`, or what a test set.
    known_inline: u64,
    /// A trace with at least this many spans is a big one (`Facts`): `BIG_TRACE_SPANS`, or what a test set.
    big_from: usize,
    /// `testing::PANIC_IN_WRITER`.
    panic_in_apply: bool,
    /// Text bytes and count of the spans written lately (the last `SIZE_WINDOW_SPANS` to twice that many, kept in
    /// each commit): the average span size sets the merge limit.
    text_bytes: u64,
    spans: u64,
    /// The number that the next new piece gets (ANU-72, docs/DESIGN-PIECES.md 2.5). In every commit payload of
    /// both indexes; `open` reads it from the span index. A crash loses only the numbers of pieces that were never
    /// committed: the replay of the log takes them again. It moves only when a text is planned with a table
    /// (change 3b-2, `plan.rs`); at `plan::MAX_PIECE` the numbers ran out and every text is written whole.
    next_piece: u64,
    /// The packs of the store as its commits name them, the id of the next one, the same packs open as files (the
    /// snapshot's), and the folder of the span index, where `packs/` is (packs.rs, ANU-157). Empty and 0 in every
    /// store that never published a pack: only the test format can.
    packs: Vec<crate::packs::Named>,
    next_pack: u64,
    pack_set: Arc<crate::packs::Set>,
    /// The build store of an upgrade that carries packs (`Store::open_carrying`): a pending span of it can be a
    /// packed span, whose record has no text. It must never be made again from its record (`rebuild`).
    carrying: bool,
    pack_dir: (IndexDir, PathBuf),
    /// The watch on the candidates of a pack job, and the last write to each trace (store/publish.rs).
    packer: publish::Packer,
    merge_limit_docs: usize,
    /// The merge rules of the span index and of the traces index (`merge.rs`), as the index writers hold them: a
    /// purge asks them which segments to write again together (`purge_round`). The span rule gets a new cap when
    /// the span size moves (`update_merge_policy`).
    span_rule: CappedMerges,
    trace_rule: CappedMerges,
    /// The cutoff of the last drop, for the span rule: a segment with older spans is not written again.
    // ponytail: in memory only. After a restart with no `Options::retention`, the segment that crosses the cutoff of
    // an earlier `drop_before` call can be written again once. Keep the cutoff in the commit payload if that shows.
    retire_before: Arc<AtomicI64>,
    /// Some: every commit of this store holds this write-log number, whatever its own records are numbered (the
    /// build store of an upgrade, `Store::open_in`: it has no log, and its commits are the source's commit).
    commit_as: Option<u64>,
    /// Number of the last write-log record applied, and of the last one committed.
    applied_seq: u64,
    committed_seq: u64,
    last_opstamp: u64,
    dirty: bool,
    /// Bytes of spans handed to the index since the last commit: their texts (`span_texts`) plus `FACT_BYTES` per span.
    uncommitted_bytes: usize,
    /// Of `uncommitted_bytes`: the texts.
    uncommitted_text: usize,
    /// What the documents of these spans held in memory (`Item::held`).
    uncommitted_held: usize,
    /// The groups of loads (`Bulk::groups`) that are in the last commit.
    groups_committed: u64,
    /// When the first write came that no commit holds, and the last one (for the timer of a load).
    since: Option<Instant>,
    last_op: Instant,
    /// The merges wait, as they do from the start of a load (`CappedMerges::hold`).
    holding: bool,
    /// The merges of a load that ended run, and this store's readers have not followed them yet (`follow_merges`).
    joining: bool,
    /// A load left segments that `join` has not looked at yet, in this process or (`CommitInfo::after_load`) in one
    /// before it. Only then does a store merge more than the rule: one with no load merges as it always did.
    join_due: bool,
    /// From this moment on a commit with no load running joins what a load left (`Writer::join`): some time after the
    /// load, or after the open. None: nothing is due.
    join_at: Option<Instant>,
    /// Spans applied since the last commit (`testing::COMMIT_TIMES`, ANU-89 step 4).
    applied_spans: u64,
    /// The number the next new trace gets.
    next_num: u64,
    /// Saved-sum rows of recent commits, as the last commit holds them.
    rows: HashMap<RowKey, Totals>,
    /// Rows computed again from the spans by `repair`, to write at the next commit.
    repaired_rows: HashMap<RowKey, Totals>,
    /// Sessions whose rows `repair` must rebuild at the next commit.
    repaired_sessions: BTreeSet<String>,
    /// Keys of the scores written since the last commit.
    score_keys: Vec<String>,
    /// The store as queries see it, at the last commit: a delete finds its traces with it, on this thread.
    view: Store,
    opts: Options,
    /// The reader of the references of pending spans (`SpanFact::at`). None: the store keeps no references.
    back: Option<ReadBack>,
    /// `testing::READ_BACK`: before each commit every pending span is read back and compared with `kept`, the
    /// span that `apply` got, by the place of its reference; the flag: it came in a batch larger than
    /// `max_queued_bytes`.
    check: bool,
    kept: HashMap<(u64, u64), (Span, bool)>,
    /// `testing::read_back_counts`.
    read_back: Arc<[std::sync::atomic::AtomicU64; 6]>,
    /// `Store::open` applies the write log again.
    replaying: bool,
    /// The last record that `Store::open` appended: the outcome of a delete that it decided (`Writer::outcome`,
    /// ANU-149). 0: none. The commit at the end of the replay holds it.
    opened_to: u64,
    /// `testing::HOLD`, place 1.
    hold: Option<Arc<testing::Hold>>,
    /// `testing::FAIL_APPLY`.
    fail_apply: bool,
    /// For `testing::fail_commits`, and for the room on the disk of a load (`load_full`).
    shared: Arc<Shared>,
    space: Arc<crate::space::Space>,
    /// `testing::DIRTY`, shared with the store (`testing::dirty`), and the generator of its seed: (the seed it
    /// started from, its state).
    force: Arc<std::sync::atomic::AtomicU64>,
    force_rng: (u64, u64),
    /// `testing::rebuild_counts`.
    rebuilt: Arc<[std::sync::atomic::AtomicU64; 11]>,
    /// `testing::PANIC_IN_REBUILD`.
    panic_in_rebuild: bool,
    /// `Options::pieces` (ANU-72 change 3b-2): the writer makes pointers, while `next_piece` is under `MAX_PIECE`.
    pieces: bool,
    /// The batch in work (`apply`), and the cut texts of its spans so far, by their place in the batch: a hit in the
    /// table whose owner is a span of this batch compares the bytes (3.3). Emptied when the batch is done.
    batch: u64,
    batch_texts: Vec<[Option<String>; 2]>,
    /// The words of the pieces of the batch in work (`plan::BatchWords`, D170): dropped with the batch.
    batch_words: crate::plan::BatchWords,
    /// `testing::TABLE_LIMIT`, else `plan::TABLE_LIMIT`.
    table_limit: usize,
    /// The hasher of the pieces of the store (the one of `prepare_spans`): a load (gate 3d) makes the identities of
    /// committed pieces again with it.
    hasher: Option<Arc<crate::cut::PieceHasher>>,
    /// The limits of a load (gate 3d, D248).
    load_limits: crate::load::Limits,
    /// What the callers' side remembers of the texts (`rest`).
    seen: Option<Arc<Seen>>,
    /// What the loads may still cost, in bytes of text (`crate::load::Purse`).
    purse: crate::load::Purse,
    /// `testing::PUSH_OUT`.
    push_out: u64,
    /// `testing::REST_MS`.
    rest_ms: u64,
    /// `testing::piece_counts`.
    planned: Arc<[std::sync::atomic::AtomicU64; 32]>,
}

/// The same span in every byte that a reader gets. `==` alone is not that: `0.0 == -0.0`, and the keys of an object can be
/// in another order. The attributes and the events are the only fields with free numbers and keys; every other field but
/// the costs is a text, a whole number or a switch, where equal is the same.
fn same_span(a: &Span, b: &Span) -> bool {
    let costs = |s: &Span| [s.cost, s.input_cost, s.output_cost].map(|c| c.map(f64::to_bits));
    let json = |s: &Span| [&s.attributes, &s.events].map(|v| v.as_ref().map(serde_json::Value::to_string));
    a == b && costs(a) == costs(b) && json(a) == json(b)
}

/// What the last commit has of a span that is sent again (`Writer::stored`).
enum Stored {
    /// The same span, every field.
    Same,
    /// Other fields, and the same text wherever a span points to a piece of it.
    SameTexts,
    Other,
}

/// Cuts a text where the stored one with these pieces is cut. (An earlier text can end inside it: `cut::Cutter::cut_after`.
/// So its content alone does not give the same cut.) The identities are made from the bytes that came: a text that is
/// not the stored one after all has another hash, and is planned as any other.
fn cut_as(text: &str, numbers: &[std::ops::Range<u64>], hour: i64, tables: &Tables, hasher: &crate::cut::PieceHasher) -> Option<crate::seen::Marks> {
    let (table, mut end, mut ends) = (tables.table(hour)?, 0, Vec::new());
    for n in numbers.iter().cloned().flatten() {
        end += table.id(n)?.len as usize;
        ends.push(end);
    }
    if ends.is_empty() || end > text.len() {
        return None; // no piece, or more bytes than this text has
    }
    // In a text that differs, a piece can end behind the next stored end: only an end that is still to come counts.
    let next = |pieces: &[(usize, u32)]| ends.get(pieces.len()).copied().filter(|to| *to > pieces.last().map_or(0, |p| p.0));
    let cut = crate::cut::Cutter::new(crate::cut::TARGET).cut_after(text, None, |pieces, _| next(pieces)).0;
    Some(crate::seen::Marks::of(text, cut, hour, hasher))
}

/// The runs of the pieces of a stored span, for its input and its output: its own (`first` 0), its recipes (4).
fn runs(seg: &tantivy::SegmentReader, doc: DocId, first: usize) -> Result<[Vec<std::ops::Range<u64>>; 2]> {
    let mut runs = [Vec::new(), Vec::new()];
    for (runs, name) in runs.iter_mut().zip(&f::PIECE_COLUMNS[first..]) {
        runs.extend(seg.fast_fields().u64(name)?.values_for_doc(doc).map(crate::cut::run_of));
    }
    Ok(runs)
}

/// The numbers of the pieces of the input (`w` 0) or the output of a span in the last commit, when it has one copy whose own
/// pieces of that text start at `first`.
fn stored_numbers(s: &Searcher, fields: &Fields, trace_id: &str, span_id: &str, w: usize, first: u64) -> Result<Option<Vec<std::ops::Range<u64>>>> {
    let found = s.search(&OneSpan::new([fields.trace_id, fields.span_id], trace_id, span_id), &DocSetCollector)?;
    let (1, Some(&a)) = (found.len(), found.iter().next()) else { return Ok(None) };
    let of = |first: usize| runs(s.segment_reader(a.segment_ord), a.doc_id, first).map(|mut r| std::mem::take(&mut r[w]));
    let own = of(0)?;
    if own.first().is_none_or(|r| r.start != first) {
        return Ok(None);
    }
    let recipe = of(4)?;
    Ok(Some(if recipe.is_empty() { own } else { recipe })) // no recipe: every piece is its own
}

impl Writer {
    /// Tantivy limits merges by document count. Spans go from 1 KB to many MB, so we turn our byte limit into a
    /// document count from the average span size seen so far.
    fn update_merge_policy(&mut self) {
        if self.spans > 2 * SIZE_WINDOW_SPANS {
            // Half of each: the same average, and the next spans weigh more than the old ones.
            (self.text_bytes, self.spans) = (self.text_bytes / 2, self.spans / 2);
        }
        // The span size is not known (a store of an older build that has written no span since it opened): the
        // smallest limit, so no neighbours merge until it is. A size of 1 byte gave the largest limit, and the
        // first commit then merged 8 finished segments into one: 8.3 M of 10 M spans written again (ANU-37,
        // `results/retention-10m-first-day-before-the-limit-fix.json`).
        let avg = if self.spans == 0 { u64::MAX } else { (self.text_bytes / self.spans).max(1) };
        let docs = (self.opts.final_segment_bytes / avg).clamp(1_000, 10_000_000) as usize;
        // Only when it moved by more than a quarter: the policy is swapped under a lock.
        if docs.abs_diff(self.merge_limit_docs) > self.merge_limit_docs / 4 {
            // Segments over `docs` are done; replaced spans leave deleted documents, and a third dead merges again.
            self.span_rule = self.span_rule.with_cap(Cap::Docs(2 * docs));
            self.index.set_merge_policy(Box::new(self.span_rule.clone()));
            self.merge_limit_docs = docs;
        }
    }

    /// Gives each of these traces its number, if it has none yet in this commit: the number in the cache or in the
    /// traces index, or else the next free one. A trace with no summary in the index has no span there (`new`).
    fn number<'a>(&mut self, ids: impl Iterator<Item = &'a str>) -> Result<()> {
        let mut unknown: Vec<&str> = Vec::new();
        for id in ids {
            let p = match self.pending.get_mut(id) {
                Some(p) => p,
                None => self.pending.entry(id.to_string()).or_default(),
            };
            p.writes += 1;
            if p.num == 0 {
                match self.cache.traces.get(id) {
                    Some(c) => (p.num, p.stored) = (c.num, c.facts.len as u64),
                    None => unknown.push(id),
                }
            }
        }
        if unknown.is_empty() {
            return Ok(());
        }
        unknown.sort_unstable();
        unknown.dedup();
        let part = Instant::now();
        let searcher = self.treader.searcher();
        self.known.prepare(&searcher, self.fields.tr_id, unknown.len(), self.known_inline)?;
        let possible: Vec<_> = unknown.iter().copied().filter(|id| self.known.possible(id)).collect();
        let (mut probes, mut hits) = (0, 0);
        let found = trace_nums_counted(&searcher, self.fields.tr_id, &possible, &mut probes, &mut hits)?;
        testing::add_time(16, part);
        testing::add_count(30, unknown.len() as u64);
        testing::add_count(31, found.len() as u64);
        testing::add_count(32, probes);
        testing::add_count(33, hits);
        drop(searcher);
        // After a crash between the two commits (`repair`), a trace can have spans and no summary: the delete of
        // the trace reached the traces index, not the span index. Its number is then on its spans.
        let orphans: Vec<&str> = unknown.iter().copied().filter(|id| !found.contains_key(*id) && self.pending[*id].stale).collect();
        let on_spans = if orphans.is_empty() { HashMap::new() } else { trace_nums(&self.reader.searcher(), self.fields.trace_id, &orphans)? };
        for id in unknown {
            let p = self.pending.get_mut(id).expect("entry made above");
            match found.get(id).copied().or_else(|| on_spans.get(id).map(|n| (*n, 0))) {
                Some(x) => (p.num, p.stored) = x,
                None => {
                    (p.num, p.new) = (self.next_num, !p.stale);
                    self.next_num += 1;
                }
            }
        }
        Ok(())
    }

    /// `at`: where the log record of the write is. `oversized`: the batch is larger than `max_queued_bytes`.
    fn apply(&mut self, op: Prepared, at: Appended, oversized: bool) -> Result<()> {
        if self.panic_in_apply || testing::PANIC_WRITER_NOW.load(Relaxed) {
            panic!("testing::PANIC_IN_WRITER");
        }
        self.dirty = true;
        match op {
            Prepared::Spans { replace, items, places } => {
                self.applied_spans += items.len() as u64;
                testing::add_count(36, items.len() as u64);
                self.number(items.iter().map(|x| x.trace_id.as_str()))?;
                // The touched rule of a pack job (docs/pack-design.md 5.2): a write to a candidate cancels the job.
                for x in &items {
                    let num = self.pending[&x.trace_id].num;
                    self.pack_touch(num, &x.trace_id, if replace { "a replace of a span of" } else { "a write to" });
                }
                let mut places = places.into_iter();
                // The batch in work: the cut texts of its spans stay in memory until it is done (3.3).
                self.batch += 1;
                self.batch_texts.clear();
                self.batch_words.done();
                // With the text of this batch: a caller who commits after every large write gets its groups too.
                if !self.bulk.on() && self.bulk.start_at(self.uncommitted_held + items.iter().map(|i| i.held).sum::<usize>()) {
                    if self.join_due && self.reader.searcher().segment_readers().len() >= crate::bulk::JOIN_FIRST {
                        self.join(); // next to this load, once per `JOIN_FIRST` segments
                    }
                    self.hold_merges(true);
                }
                let mut waiting = Waiting { docs: Vec::new(), room: crate::plan::Room::new(self.batch_words.budget()), text: 0, held: 0 };
                for (k, item) in items.into_iter().enumerate() {
                    let Item { trace_id, mut fact, text, texts, mut doc, held, mut cuts, kept, at_least } = item;
                    // What waits goes first when the room gets full, and when this `upsert` takes a span of it out of the group.
                    let taken = |s: &Self| replace && s.pending.get(&trace_id).is_some_and(|p| p.facts.has(&fact.span_id));
                    if waiting.room.full(cuts.iter().flatten().map(|c| &**c)) || (!waiting.docs.is_empty() && taken(self)) {
                        self.finish_texts(&mut waiting)?;
                    }
                    self.batch_texts.push([None, None]); // the cut texts of item `k`, once it is planned
                    self.next_piece = self.next_piece.max(at_least);
                    // The reference of the span: where it is in the write log or the spool (3.8). It stays
                    // with the fact until the commit, or until an `upsert` or a `delete_trace` takes the fact.
                    if let Some(place) = places.next() {
                        let r = place.in_file(at.file, at.at);
                        // The span of THIS place in the batch, under the reference that this fact got: the check
                        // reads the reference back and must find this span, every field.
                        if let Some(span) = kept {
                            self.kept.insert((r.file, r.at), (*span, oversized));
                        }
                        fact.at = Some(Box::new(r));
                        self.uncommitted_bytes += REF_BYTES;
                    }
                    self.text_bytes += text;
                    self.spans += 1;
                    // Until the commit, the fact also holds the start of the span's input and output: the summary of
                    // its trace may need them, and the index cannot give them back before the commit.
                    self.uncommitted_bytes += texts + FACT_BYTES + fact.text_bytes();
                    self.uncommitted_text += texts;
                    self.uncommitted_held += held;
                    let forced = self.forced();
                    let hour = fact.started_at.div_euclid(HOUR_MS);
                    // 3.5, step 1: do the numbers run out? Decided first, before anything of the span is kept: from
                    // then on the option acts as off, and the counter in the commit is `MAX_PIECE`.
                    let cut_pieces: u64 = cuts.iter().flatten().map(|c| c.pieces.len() as u64).sum();
                    if self.pieces && self.next_piece < MAX_PIECE && cut_pieces > 0 && self.next_piece + cut_pieces > MAX_PIECE {
                        self.next_piece = MAX_PIECE;
                    }
                    let on = self.pieces && self.next_piece < MAX_PIECE;
                    // 3.4: the first write of a commit to a trace decides if it shares: it is new (no span in the
                    // index), or it was deleted in this commit, or its facts in the cache have its tables.
                    let cut_text: u64 = cuts.iter().flatten().map(|c| c.text.len() as u64).sum();
                    self.purse.add(text);
                    // A span that is sent again with no text cut (a client that retries after a restart, or after the
                    // table of the trace went): the texts would be written whole, the pieces of the stored version would
                    // go, and the spans that point to them would make the hour dirty (row 2). The same span: no write.
                    // One with the same texts: the trace is loaded, and they keep their part (3.6: `cut_as`).
                    let mut again = false;
                    let p = &self.pending[&trace_id];
                    let alone = !p.new && !p.reset && !p.stale && p.writes < p.stored && !p.replaced.contains_key(&fact.span_id) && !p.facts.has(&fact.span_id);
                    if replace && cut_text == 0 && !forced && alone && self.next_piece > 0 {
                        // (An error of these reads is no error of the write: then it is written as any other.)
                        match self.stored(&trace_id, &fact, &doc).unwrap_or(Stored::Other) {
                            Stored::Same => {
                                self.count_piece(31, 1);
                                continue;
                            }
                            Stored::SameTexts => again = true,
                            Stored::Other => {}
                        }
                    }
                    // What its texts pay for a load, as if they had come cut.
                    let cut_text = if again { text } else { cut_text };
                    let load = {
                        let p = self.pending.get_mut(&trace_id).expect("numbered above");
                        if !std::mem::replace(&mut p.decided, true) && self.pieces {
                            p.tables = if p.new || p.reset { Some(Tables::new(self.table_limit, self.batch_words.budget().w())) } else { self.cache.traces.get_mut(&trace_id).and_then(|c| c.facts.tables.take()) };
                        }
                        // A trace that is sent again (an import that runs twice, a retry of a whole trace): as many
                        // writes as it has spans, and this span is one of them. Its old versions go, so there is
                        // nothing to load: the new ones share from an empty table. That table knows no piece of the
                        // last commit, and it says so: the cached facts forget theirs, and the commit proves what
                        // goes (`prove`). A guess that is wrong costs sharing with the spans that stay, never an answer.
                        let mut whole = replace && on && !again && cut_text > 0 && p.tables.is_none() && !p.new && !p.reset && !p.stale && p.writes >= p.stored;
                        if whole {
                            whole = match self.cache.traces.get(&trace_id) {
                                Some(c) => c.facts.has(&fact.span_id),
                                None => !self.view.searcher().search(&OneSpan::new([self.fields.trace_id, self.fields.span_id], &trace_id, &fact.span_id), &DocSetCollector)?.is_empty(),
                            };
                            if !whole {
                                p.stored = u64::MAX; // a trace that grows: asked once in a commit
                            }
                        }
                        if whole {
                            p.tables = Some(Tables::new(self.table_limit, self.batch_words.budget().w()));
                            if let Some(c) = self.cache.traces.get_mut(&trace_id) {
                                c.facts.slots.iter_mut().flatten().for_each(|x| x.pieces = None);
                            }
                        }
                        // Gate 3d (D246): a trace with no table, not new, not deleted in this commit and not
                        // marked by `repair`, loads from the last commit: then it shares. Not in a replay. Only for a
                        // text that repeats (a cut one), once in a commit, and when the purse can pay for it (D678).
                        // Also in a store with no piece yet: a trace of which no text was cut has an empty table,
                        // and without it the store would never get its first piece. (`again`: the purse is not asked.
                        // The hour would be read and written whole, which costs more than the load.)
                        p.tables.is_none() && cut_text > 0 && !p.tried && !p.new && !p.reset && !p.stale && on && !self.replaying && (again || self.purse.pays(cut_text))
                    };
                    if load {
                        self.room_for_more(&mut waiting)?;
                        self.load(&trace_id, cut_text);
                    }
                    // 3.7: the old versions of an `upsert`, BEFORE the new text is planned. A text of the one old
                    // version that may keep its part (3.6: `old`, a candidate) is not lost here: its trial comes
                    // when every hard case of the span is known (below).
                    let mut old: [Option<(i64, (u64, u32))>; 2] = [None, None];
                    if replace {
                        self.count_piece(15, 1);
                        let p = self.pending.get_mut(&trace_id).expect("numbered above");
                        testing::work(0, p.facts.looks());
                        let pending_old = p.facts.take(&fact.span_id);
                        let again = !pending_old.is_empty();
                        // No delete when the span is surely new: not written since the last commit, and its trace
                        // is new (no summary in the index, so no span there: `number`), is remembered without
                        // it, or was deleted in this commit. A delete costs a lookup in every segment at commit
                        // time, and most upserts are the first write of a span. Tantivy also keeps every delete
                        // in memory while a merge runs: an import of 810,000 spans of new traces peaked at 613 MB
                        // with a delete per span and at 232 and 256 MB without (ANU-32, `results/import-small*.json`).
                        let in_index = !p.reset
                            && !p.new
                            && self.cache.traces.get(&trace_id).is_none_or(|c| {
                                testing::work(0, c.facts.looks());
                                c.facts.has(&fact.span_id)
                            });
                        // The texts that the upsert loses (every text of every old version but a candidate of 3.6):
                        // row 1 for a piece part that is known; a pending one that is not known went to a dirty hour.
                        let mut lost: Vec<(i64, [(u64, u32); 2])> = pending_old.iter().filter_map(|x| x.pieces.as_deref().map(|pp| (x.started_at.div_euclid(HOUR_MS), *pp))).collect();
                        // The versions of the last commit, once for a span id in a commit (a second `upsert` of it
                        // finds them replaced already).
                        let committed = in_index && !p.replaced.contains_key(&fact.span_id);
                        let mut row2 = false;
                        // The live copies of the span id (3.6: a text keeps its part only when there is one).
                        let mut copies = pending_old.len();
                        if committed {
                            match (&p.tables, self.cache.traces.get(&trace_id)) {
                                // A trace that shares: its cache has every committed version, with its piece part.
                                (Some(_), Some(c)) => {
                                    for x in c.facts.copies(&fact.span_id) {
                                        copies += 1;
                                        match x.pieces.as_deref() {
                                            Some(pp) => lost.push((x.started_at.div_euclid(HOUR_MS), *pp)),
                                            None => row2 = true,
                                        }
                                    }
                                }
                                // A trace that does not share: the last commit is the whole truth (no pending span
                                // can point to an old version: a pointer is made only from a table).
                                _ => row2 = self.next_piece > 0,
                            }
                        }
                        // 3.6, point 1: ONE old version, in this hour, with its piece part known, of a trace that
                        // shares, the option on (the guard of the numbers ran before: 3.5, step 1). Each of its texts
                        // with own pieces is a candidate, also when the new text did not come cut. A text with the hash of the text of
                        // one of two or more copies is counted. (A text in another hour has another hash: the hour is
                        // in the identity of a piece, 3.3.)
                        if let (Some(tables), true) = (&p.tables, on) {
                            for (old_hour, parts) in lost.iter().filter(|_| copies > 1 || row2) {
                                for w in (0..2).filter(|w| parts[*w].1 > 0) {
                                    if cuts[w].as_deref().is_some_and(|c| tables.text(*old_hour, parts[w].0) == Some(c.hash)) {
                                        self.planned[23].fetch_add(1, Relaxed);
                                        testing::PIECES_DONE[23].fetch_add(1, Relaxed);
                                    }
                                }
                            }
                            if let ([(old_hour, parts)], 1, false) = (lost.as_mut_slice(), copies, row2) {
                                for w in 0..2 {
                                    if *old_hour == hour && parts[w].1 > 0 {
                                        old[w] = Some((*old_hour, std::mem::take(&mut parts[w])));
                                    }
                                }
                            }
                        }
                        let mut dirty_hours: Vec<i64> = Vec::new();
                        for (old_hour, parts) in lost {
                            let proved = parts.iter().all(|&(_, count)| count == 0) || {
                                let t = p.tables.as_mut();
                                // Every text of the version is checked before any entry goes: `lose` takes nothing
                                // out when it cannot prove its text.
                                t.is_some_and(|t| parts.iter().all(|&(first, count)| t.lose(old_hour, first, count)))
                            };
                            if !proved {
                                dirty_hours.push(old_hour);
                            }
                        }
                        if again || in_index {
                            testing::work(5, 1);
                            p.replaced.entry(fact.span_id.clone()).or_insert(row2);
                            let key = || -> Box<dyn Query> { Box::new(OneSpan::new([self.fields.trace_id, self.fields.span_id], &trace_id, &fact.span_id)) };
                            if self.bulk.on() {
                                self.uncommitted_bytes += DELETE_BYTES; // a load commits late: its deletes count too
                            }
                            // ponytail: Tantivy runs this query in every segment at commit time. Where the trace
                            // is, the seek to the span can walk the skip list of the trace's span list (Tantivy's
                            // `SkipReader::seek`: a step per 128 spans of the trace; read in its source, not
                            // counted here). A field that holds trace id and span id as one term would end that;
                            // it changes the file format.
                            self.bulk.remove(&self.index, &trace_id, std::iter::once(fact.span_id.as_str()), pending_old.len(), in_index, key)?;
                        }
                        for old_hour in dirty_hours {
                            self.planned[16].fetch_add(1, Relaxed);
                            testing::PIECES_DONE[16].fetch_add(1, Relaxed);
                            mark(&mut p.dirty, &p.facts, old_hour);
                            if let Some(t) = &mut p.tables {
                                t.make_plain(old_hour);
                            }
                        }
                    }
                    if old.iter().any(Option::is_some) {
                        self.room_for_more(&mut waiting)?;
                    }
                    let p = self.pending.get_mut(&trace_id).expect("numbered above");
                    // The test hook of the dirty mark (change 3a-2): it marks the hour of the span that is written.
                    if forced && !p.dirty.contains_key(&hour) {
                        mark(&mut p.dirty, &p.facts, hour);
                        if let Some(t) = &mut p.tables {
                            t.make_plain(hour);
                        }
                        self.rebuilt[0].fetch_add(1, Relaxed);
                        testing::REBUILD_DONE[0].fetch_add(1, Relaxed);
                    }
                    // 3.6: the trials of the candidates, now that the other hard cases of the span are known. A text
                    // whose trial fails is changed after all: its old run is lost now (row 1), and that can take an
                    // entry that the trial of the other text needs: the trials run again. Nothing of a trial is put
                    // into the table unless the hour of the span stays clean (`keep`, below).
                    let mut trials: [Option<Trial>; 2] = [None, None];
                    while old.iter().any(Option::is_some) && !p.dirty.contains_key(&hour) {
                        let tables = p.tables.as_mut().expect("a candidate of 3.6 is of a trace that shares");
                        let mut failed = Vec::new();
                        for w in 0..2 {
                            if let Some((old_hour, o)) = old[w] {
                                let here = Here { batch: self.batch, item: k as u32, which: w as u8, texts: &self.batch_texts };
                                trials[w] = cuts[w].as_deref().and_then(|c| trial(tables, old_hour, c, &here, o, &mut self.batch_words));
                                failed.extend(trials[w].is_none().then_some(w));
                            }
                        }
                        if failed.is_empty() {
                            break;
                        }
                        for w in failed {
                            let (old_hour, (first, count)) = old[w].take().expect("a candidate");
                            if cuts[w].as_deref().is_some_and(|c| tables.text(old_hour, first) == Some(c.hash)) {
                                self.planned[22].fetch_add(1, Relaxed);
                                testing::PIECES_DONE[22].fetch_add(1, Relaxed);
                            }
                            if !tables.lose(old_hour, first, count) {
                                // A span points to it. The text can be the same, and not cut or cut in another way: a new
                                // process does not know the texts that others have too, nor where the ones before it ended.
                                // Cut as the stored one, it keeps its part. (An error of these reads: a text that differs.)
                                let stored = stored_numbers(&self.view.searcher(), &self.fields, &trace_id, &fact.span_id, w, first).ok().flatten();
                                let came = match &cuts[w] {
                                    Some(c) => std::borrow::Cow::Borrowed(c.text.as_str()),
                                    None => self.fields.text(&doc, w),
                                };
                                let marks = stored.zip(self.hasher.as_deref()).and_then(|(n, hasher)| cut_as(&came, &n, hour, tables, hasher));
                                let marks = marks.filter(|m| Some(m.hash) == tables.text(hour, first) && self.next_piece + m.ids.len() as u64 <= MAX_PIECE);
                                if let Some(m) = marks.filter(|m| cuts[w].as_deref().is_none_or(|c| c.hash != m.hash)) {
                                    let text = came.into_owned();
                                    if cuts[w].is_none() {
                                        doc = self.fields.without_text(&doc, w);
                                    }
                                    cuts[w] = Some(Box::new(CutText { text, pieces: m.pieces, end: m.end, ids: m.ids, hash: m.hash }));
                                    old[w] = Some((old_hour, (first, count)));
                                    continue;
                                }
                                self.planned[16].fetch_add(1, Relaxed);
                                testing::PIECES_DONE[16].fetch_add(1, Relaxed);
                                mark(&mut p.dirty, &p.facts, old_hour);
                                tables.make_plain(old_hour);
                            }
                        }
                    }
                    // A write to a dirty hour is not given to the index: the rebuild of the hour adds it, whole
                    // (3.2). Its fact, its reference and its delete (for an `upsert`) are made as for any write.
                    let dirty = p.dirty.contains_key(&hour);
                    let mut plans: [Option<Planned>; 2] = [None, None];
                    if dirty {
                        fact.pieces = None; // not known: the rebuild writes the span whole
                        let n = cuts.iter().flatten().count();
                        self.planned[19].fetch_add(n as u64, Relaxed);
                        testing::PIECES_DONE[19].fetch_add(n as u64, Relaxed);
                        // The document is made whole, as the rebuild makes it (it is not given to the index).
                    } else {
                        // 3.5, steps 4 to 8, for each cut text: planned with the table of the trace and hour, or
                        // whole (a trace that does not share, a PLAIN hour, the option off).
                        let mut counts = [0u64; 32];
                        // 3.6: every kept text first says where its bytes are (`adopt`: this span), before any text
                        // is finished or planned: a pointer from one text of the span into the other then sets no
                        // POINTED (D159). Then the kept texts are finished first: their bytes are in `batch_texts`
                        // when a hit of a new text of the span on them compares bytes.
                        for w in 0..2 {
                            if let (Some(t), Some(c)) = (&trials[w], cuts[w].as_deref()) {
                                adopt(c, &Here { batch: self.batch, item: k as u32, which: w as u8, texts: &self.batch_texts }, t, &mut self.batch_words);
                            }
                        }
                        let order = if trials[1].is_some() && trials[0].is_none() { [1, 0] } else { [0, 1] };
                        for which in order {
                            let Some(mut c) = cuts[which].take() else { continue };
                            let len = c.text.len() as u64;
                            let kept = trials[which].take().zip(old[which].map(|(h, _)| h));
                            let was_kept = kept.is_some();
                            let planned = match (&mut p.tables, on) {
                                (Some(tables), true) if kept.is_some() => {
                                    let here = Here { batch: self.batch, item: k as u32, which: which as u8, texts: &self.batch_texts };
                                    (counts[20], counts[21]) = (counts[20] + 1, counts[21] + len);
                                    let (t, old_hour) = kept.expect("a trial");
                                    Some(keep(tables, old_hour, &here, t, &self.batch_words))
                                }
                                (Some(tables), true) => {
                                    let here = Here { batch: self.batch, item: k as u32, which: which as u8, texts: &self.batch_texts };
                                    // In a load the words of the text can wait: `finish_texts` makes those of many texts.
                                    let room = self.bulk.on().then_some(&mut waiting.room);
                                    let planned = plan(tables, hour, &c, &here, &mut self.next_piece, &mut self.batch_words, room);
                                    if planned.is_none() {
                                        (counts[12], counts[13]) = (counts[12] + 1, counts[13] + len);
                                    }
                                    planned
                                }
                                (None, true) => {
                                    (counts[10], counts[11]) = (counts[10] + 1, counts[11] + len);
                                    None
                                }
                                (_, false) => {
                                    counts[14] += 1;
                                    None
                                }
                            };
                            // The counts of a plan (a kept text has its own: 20, 21).
                            if let Some(pl) = planned.as_ref().filter(|_| !was_kept) {
                                let c = pl.counts;
                                counts[0] += 1;
                                counts[1] += (pl.recipe.is_some() || pl.todo.is_some()) as u64;
                                for (i, n) in [(2, c.new), (3, c.pointers), (4, c.copies), (5, c.other_bytes), (6, c.seams), (7, c.stitches), (8, pl.preview.is_some() as u64), (9, c.not_learned)] {
                                    counts[i] += n;
                                }
                            }
                            plans[which] = planned;
                            self.batch_texts[k][which] = Some(std::mem::take(&mut c.text));
                            cuts[which] = Some(c);
                        }
                        for (i, n) in counts.iter().enumerate().filter(|(_, n)| **n > 0) {
                            self.planned[i].fetch_add(*n, Relaxed);
                            testing::PIECES_DONE[i].fetch_add(*n, Relaxed);
                        }
                        fact.pieces = Some(Box::new(std::array::from_fn(|w| plans[w].as_ref().map_or((0, 0), |pl| pl.own))));
                    }
                    p.facts.push(fact, self.big_from);
                    let num = p.num;
                    if dirty {
                        self.rebuilt[5].fetch_add(1, Relaxed);
                        testing::REBUILD_DONE[5].fetch_add(1, Relaxed);
                    } else {
                        waiting.docs.push(WaitingDoc { item: k, trace: num, doc, text: text as usize, held, plans, cuts });
                        // Nothing waits for its words (no load, no pointer so far, pieces off): the group gets it now.
                        if !waiting.room.taken() {
                            self.finish_texts(&mut waiting)?;
                        }
                    }
                    if std::mem::take(&mut self.fail_apply) {
                        return Err(refuse("testing::FAIL_APPLY".into()));
                    }
                }
                self.finish_texts(&mut waiting)?;
                self.batch_texts.clear();
                self.batch_words.done();
                self.bulk.batch_done(&self.index, waiting.text, waiting.held)?;
            }
            Prepared::Scores(docs, bytes) => {
                for (key, doc) in docs {
                    self.score_keys.push(key.value().as_str().unwrap_or_default().to_string());
                    self.traces.delete_term(key);
                    self.traces.add_document(doc)?;
                }
                // Until the commit: the index holds them, and their commit still needs room (`Shared::indexed`).
                self.uncommitted_bytes += bytes;
            }
            Prepared::Nothing => {}
            Prepared::DeleteTrace(trace_id) => {
                self.pack_touch_id(&trace_id);
                // spans in one index; summary and scores in the other
                let query = || -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(self.fields.trace_id, &trace_id), IndexRecordOption::Basic)) };
                let waiting = self.pending.get(&trace_id);
                let ids = waiting.into_iter().flat_map(|p| p.facts.iter()).map(|x| x.span_id.as_str());
                self.bulk.remove(&self.index, &trace_id, ids, waiting.map_or(0, |p| p.facts.len), true, query)?;
                self.traces.delete_term(Term::from_field_text(self.fields.trace_id, &trace_id));
                self.pending.insert(trace_id, PendingTrace { reset: true, ..Default::default() });
                self.uncommitted_bytes += TRACE_DELETE_BYTES;
            }
        }
        Ok(())
    }

    /// A load of a trace, or a text that may keep its part, needs room in W: with little of it, what waits is finished first.
    fn room_for_more(&mut self, waiting: &mut Waiting) -> Result<()> {
        let budget = self.batch_words.budget();
        match budget.w().room() < budget.reload().limit() {
            true => self.finish_texts(waiting),
            false => Ok(()),
        }
    }

    /// Makes the documents that wait, in the order of the writes, and gives them to the index. First the rests of their plans:
    /// in a load side by side (`plan::finish_all`).
    fn finish_texts(&mut self, waiting: &mut Waiting) -> Result<()> {
        self.batch_words.budget().w().note_max(crate::plan::budget::MOST_WAITING, waiting.docs.len() as u64);
        let later = |x: &WaitingDoc, w: usize| x.plans[w].as_ref().is_some_and(|p| p.todo.is_some());
        let rests: Vec<(usize, usize)> = waiting.docs.iter().enumerate().flat_map(|(i, x)| (0..2).filter(move |w| later(x, *w)).map(move |w| (i, w))).collect();
        if !rests.is_empty() {
            let mut len = 0;
            for &(i, w) in &rests {
                let x = &mut waiting.docs[i];
                let cut = x.cuts[w].as_mut().expect("a plan that is not finished has its cut text");
                cut.text = self.batch_texts[x.item][w].take().expect("the text of a plan is in the batch");
                len += cut.text.len();
            }
            // The words of other texts of the batch, and the room, are for these threads now.
            self.batch_words.empty();
            waiting.room.free();
            let threads = if len < WORD_THREADS_FROM { 1 } else { self.bulk.limits.map_or(1, |l| l.workers.min(WORD_THREADS)) };
            let work = waiting.docs.iter_mut().flat_map(|WaitingDoc { trace, plans, cuts, .. }| {
                plans.iter_mut().zip(cuts).filter_map(|(p, c)| Some((*trace, c.as_deref()?, p.as_mut().filter(|p| p.todo.is_some())?)))
            });
            crate::plan::finish_all(self.batch_words.budget(), threads, work.collect());
            for (i, w) in rests {
                let x = &mut waiting.docs[i];
                self.batch_texts[x.item][w] = x.cuts[w].take().map(|c| c.text);
                let plan = x.plans[w].as_ref().expect("finished above");
                for (i, n) in [(7, plan.counts.stitches), (8, plan.preview.is_some() as u64)] {
                    self.count_piece(i, n);
                }
            }
        }
        for WaitingDoc { item, trace, mut doc, text, mut held, plans, .. } in waiting.docs.drain(..) {
            let texts: [Option<(&str, Option<&Planned>)>; 2] = std::array::from_fn(|w| self.batch_texts[item][w].as_deref().map(|t| (t, plans[w].as_ref())));
            // The document is made in its own phase (a mark for the tests' allocator, F69): it goes to
            // Tantivy's queue, and its bytes are not the pieces'.
            let _docs = crate::piece_memory::enter(crate::piece_memory::Phase::Docs);
            if texts.iter().any(Option::is_some) {
                // The texts are in the batch (the queue counts them until it is done), and the document is
                // a copy of a part of them: its room in the load comes before it.
                let room = self.bulk.room(&self.index, self.fields.texts_room(&doc, &texts))?;
                doc = self.fields.put_texts(doc, texts, room);
                held = doc.held_bytes(); // (`text` stays the text that was sent: bulk.rs, "Pieces")
            }
            doc.add_u64(self.fields.trace_num, trace);
            drop(_docs);
            if self.bulk.on() {
                (waiting.text, waiting.held) = (waiting.text + text, waiting.held + held);
                self.bulk.add(&self.index, doc, text, held)?;
            } else {
                self.index.add_document(doc)?;
            }
        }
        Ok(())
    }

    /// The last commit stopped between its two commits: the traces index has it, the span index does not. Take it
    /// back in the traces index with its commit record: the scores it wrote go, the scores it replaced or deleted
    /// come back, and the summaries and saved sums it changed are computed again from the spans. Then commit the
    /// traces index alone, so both indexes hold the same commit. The write log (if on) applies it again after.
    /// A drop or a delete of traces is not taken back but finished (`finish_drop`, `finish_delete`); `trace_seq` is
    /// the number of the traces index's commit. `log_ran`: for a delete, the log has no outcome of it
    /// (`finish_delete`).
    fn repair(&mut self, trace_seq: u64, log_ran: bool) -> Result<()> {
        let s = self.treader.searcher();
        let q = TermQuery::new(Term::from_field_u64(self.fields.doc_type, DOC_COMMIT), IndexRecordOption::Basic);
        for addr in s.search(&q, &DocSetCollector)? {
            let doc: TantivyDocument = s.doc(addr)?;
            let Some(text) = doc.get_first(self.fields.cm_undo).and_then(|v| v.as_str()) else { continue };
            let undo: Undo = serde_json::from_str(text).map_err(|e| refuse(format!("the last commit record cannot be read: {e}")))?;
            if let Some(cutoff) = undo.drop_before {
                return self.finish_drop(cutoff, trace_seq);
            }
            if undo.delete {
                return self.finish_delete(trace_seq, log_ran);
            }
            for k in &undo.score_keys {
                self.traces.delete_term(Term::from_field_text(self.fields.sc_key, k));
            }
            for sc in undo.old_scores {
                self.traces.add_document(self.fields.score_to_doc(sc)?.1)?;
            }
            let spans = self.reader.searcher();
            for r in &undo.rows {
                let k = RowKey::parse(r).ok_or_else(|| refuse(format!("the last commit record names a bad row {r:?}")))?;
                let t = rollup::from_spans(&spans, &self.fields, &k)?;
                self.repaired_rows.insert(k, t);
            }
            for id in undo.traces {
                self.pending.entry(id).or_default().stale = true;
            }
            self.repaired_sessions.extend(undo.sessions);
        }
        self.dirty = true;
        self.commit_inner(true, None)?;
        Ok(())
    }

    /// One pending span, read back whole by its reference, through the file handle of the read-back (3.8). The
    /// record holds the span after `normalize`, `settle_cost` and the mask: none of the three runs again here.
    ///
    /// A read has two tries (`ReadBack::read`, D99). A second try that reads the span gives the span. Else an error,
    /// which fails the store (the caller reports it):
    /// - bytes that are not what was written (the checksum, a file that ends before them or is gone) in ONE try
    ///   at least, whatever the other try did: for the write log the mark `wal/DAMAGED` is written and flushed
    ///   HERE, before the error leaves this function, so before the store is failed and before any caller knows.
    ///   For the spool no mark: nothing of it was promised over a restart;
    /// - both tries failed in the read call itself: no mark; the bytes may be good, and the next `open` applies
    ///   the log again.
    fn read_span(&mut self, at: &Ref) -> Result<Span> {
        let back = self.back.as_mut().ok_or_else(|| refuse("this store keeps no references to its pending spans (it has no pieces and makes none)".into()))?;
        let (got, again) = back.read(at);
        let count = |i: usize| {
            self.read_back[i].fetch_add(1, Relaxed);
            testing::READ_BACK_DONE[i].fetch_add(1, Relaxed);
        };
        if again {
            count(5);
        }
        let (path, spool) = (back.path(at), back.in_spool(at));
        let range = format!("bytes {} to {} (one span)", at.at, at.at + at.len as u64);
        let bytes = match got {
            Ok(bytes) => bytes,
            Err(Bad::Call(e)) => {
                return Err(refuse(format!(
                    "a pending span could not be read back from {}, {range}: the read failed two times ({e}). No mark was written: the next open of the store applies its write log again",
                    path.display()
                )))
            }
            Err(Bad::Bytes(why)) if spool => {
                return Err(refuse(format!(
                    "a pending span read back from the spool is damaged: file {}, {range}: {why}. This store has no write log (Durability::None): what it had not committed is lost",
                    path.display()
                )))
            }
            Err(Bad::Bytes(why)) => {
                let record = back.record_of(at).map_or("the record is not known (a header before it cannot be read)".to_string(), |n| format!("record {n}"));
                let what = format!("file {}, {record}, {range}: {why}", path.display());
                let text = format!("The running writer read back a span that it had accepted, and the bytes in the write log are not the bytes it wrote: {what}. Found at {} (ms, Unix time).\n", now_ms());
                // The mark first.
                let marked = self.wal.lock().unwrap().mark_damaged(&text);
                return Err(refuse(match marked {
                    Ok(()) => format!("the write log is damaged: {what}. The store is marked (the file {DAMAGED} in its log folder) and does not open until an operator has acted: the error of the next open says how"),
                    Err(e) => format!("the write log is damaged: {what}. THE MARK COULD NOT BE WRITTEN ({e}): the next open of this store gives up the damaged record and every accepted write after it in that file, without a word. Copy the folder before you open it again"),
                }));
            }
        };
        let read = if spool { crate::wal::read_raw(&bytes) } else { serde_json::from_slice::<Span>(&bytes).map_err(|e| e.to_string()) };
        let span = read.map_err(|e| refuse(format!("a pending span read back from {}, {range}, has a good checksum and cannot be read: {e}", path.display())))?;
        if spool {
            count(2);
        } else if self.opts.durability != Durability::None {
            count(if self.opts.durability == Durability::Os { 0 } else { 1 });
        }
        if self.replaying {
            count(3);
        }
        Ok(span)
    }

    /// The reference of every pending span, in the order of the places (`testing::read_back`), with the trace id,
    /// the span id and the start of the fact that holds it.
    fn pending_refs(&self) -> Result<Vec<(Ref, String, String, i64)>> {
        let mut refs = Vec::new();
        for (trace_id, p) in &self.pending {
            for x in p.facts.iter() {
                let at = x.at.as_deref().ok_or_else(|| refuse(format!("the pending span {:?} of trace {trace_id:?} has no reference into the write log or the spool", x.span_id)))?;
                refs.push((*at, trace_id.clone(), x.span_id.clone(), x.started_at));
            }
        }
        refs.sort_unstable_by_key(|(r, ..)| (r.file, r.at));
        Ok(refs)
    }

    /// `testing::read_back`.
    fn read_pending(&mut self) -> Result<Vec<Span>> {
        self.pending_refs()?.iter().map(|(r, ..)| self.read_span(r)).collect()
    }

    /// `testing::READ_BACK`: every pending span, read back by its reference, is the span that `apply` got, and it
    /// is the span of the fact that holds the reference.
    fn check_read_back(&mut self) -> Result<()> {
        for (r, trace_id, span_id, started_at) in self.pending_refs()? {
            let got = self.read_span(&r)?;
            if (got.trace_id.as_str(), got.span_id.as_str(), got.started_at) != (trace_id.as_str(), span_id.as_str(), started_at) {
                return Err(refuse(format!(
                    "READ-BACK DIFFERS: the pending span {span_id:?} of trace {trace_id:?} (start {started_at}) holds the reference {r:?}, which is the span {:?} of trace {:?} (start {})",
                    got.span_id, got.trace_id, got.started_at
                )));
            }
            let Some((want, oversized)) = self.kept.remove(&(r.file, r.at)) else {
                return Err(refuse(format!("READ-BACK: the reference {r:?} of a pending span is the reference of no span that was applied")));
            };
            if !same_span(&got, &want) {
                // The names of the fields only: a text can be megabytes.
                let (a, b) = (serde_json::to_value(&got).unwrap_or_default(), serde_json::to_value(&want).unwrap_or_default());
                let fields: Vec<String> = match (&a, &b) {
                    (serde_json::Value::Object(a), serde_json::Value::Object(b)) => a.iter().filter(|(k, v)| b.get(String::as_str(k)) != Some(*v)).map(|(k, _)| k.clone()).collect(),
                    _ => Vec::new(),
                };
                return Err(refuse(format!(
                    "READ-BACK DIFFERS: the span {:?} of trace {:?} that was applied is not the span read back by its reference {r:?} (read back: span {:?} of trace {:?}); fields that differ: {}",
                    want.span_id,
                    want.trace_id,
                    got.span_id,
                    got.trace_id,
                    if fields.is_empty() { "none by name: the two have the same JSON, and differ in a value that JSON does not tell apart".to_string() } else { format!("{fields:?}") }
                )));
            }
            if oversized {
                self.read_back[4].fetch_add(1, Relaxed);
                testing::READ_BACK_DONE[4].fetch_add(1, Relaxed);
            }
        }
        self.kept.clear(); // what is left: spans that an `upsert` or a `delete_trace` took away
        Ok(())
    }

    /// `testing::DIRTY`: does the span that `apply` takes now mark its hour dirty?
    fn forced(&mut self) -> bool {
        match self.force.load(Relaxed) {
            0 => false,
            1 => true,
            seed => {
                if self.force_rng.0 != seed {
                    self.force_rng = (seed, seed | 1);
                }
                let x = &mut self.force_rng.1;
                *x ^= *x << 13;
                *x ^= *x >> 7;
                *x ^= *x << 17;
                *x % 3 == 0
            }
        }
    }

    /// Gate 3d (D246 to D249, D280, D281; `load.rs`): loads a trace with no table from the last commit, at the first
    /// write of a commit that can use it: one with a text that repeats, of `cut_text` bytes (D678). Published (phase
    /// D): its facts with their piece parts known go into the cache (they take the place of a cached entry with no
    /// tables) and its tables into the pending trace, and the projected bytes are charged to `uncommitted_bytes`.
    /// Refused (a limit, a doubt, an error of a read): nothing changes, and the trace does not share in this commit
    /// (whole texts, row 2).
    fn load(&mut self, trace_id: &str, cut_text: u64) {
        let Some(hasher) = self.hasher.clone() else { return };
        // Gate 6 (D-g6l-1, D350): the load reserves what it needs, as it needs it, in the reload sublimit of W. No
        // room there or in W: refused (whole texts, row 2), and the count says it was for room.
        let budget = self.batch_words.budget().clone();
        let refused = budget.reload().refusals().iter().sum::<u64>();
        let mut work = crate::load::Work::default();
        let got = crate::load::load_in(&self.view.searcher(), &self.fields, &hasher, trace_id, &self.load_limits, budget.reload(), &mut work);
        self.purse.pay(cut_text, work.cost());
        for (i, n) in [(27, work.docs), (28, work.hashed), (29, work.recipe), (30, work.learned)] {
            self.count_piece(i, n);
        }
        let p = self.pending.get_mut(trace_id).expect("numbered before the load");
        p.tried = true;
        match got {
            Ok(Ok(l)) => {
                // Published whole (D347): the tables hold their bytes in W since they were made, and the facts
                // go to the cache. Nothing here asks an account, so nothing here can be refused.
                let (facts, mut tables, bytes) = publish(l, self.big_from);
                budget.tables_of_a_trace(tables.charged());
                // The load read the last commit. What this commit did to the trace before it (with no table: every
                // text was whole, and row 2 looked for pointers to each version that was replaced) is put into the
                // tables now: a dirty hour is PLAIN, and the pieces of a replaced version are lost (row 1). No later
                // text may point to them.
                p.dirty.keys().for_each(|hour| tables.make_plain(*hour));
                let mut hard = 0;
                for (id, unknown) in &mut p.replaced {
                    *unknown = false; // the tables know every piece of the last commit
                    for x in facts.copies(id) {
                        let hour = x.started_at.div_euclid(HOUR_MS);
                        let parts = x.pieces.as_deref().expect("a load knows the piece part of each fact");
                        if !parts.iter().all(|&(first, count)| tables.lose(hour, first, count)) {
                            mark(&mut p.dirty, &p.facts, hour);
                            tables.make_plain(hour);
                            hard += 1;
                        }
                    }
                }
                p.tables = Some(tables);
                let num = p.num;
                self.cache.put(trace_id.to_string(), facts, num);
                self.uncommitted_bytes += bytes;
                self.count_piece(24, 1);
                self.count_piece(16, hard);
            }
            Ok(Err(crate::load::Refused::Limit)) => {
                if budget.reload().refusals().iter().sum::<u64>() > refused {
                    budget.count(6, 1);
                }
                self.count_piece(25, 1)
            }
            Ok(Err(crate::load::Refused::Doubt)) | Err(_) => self.count_piece(26, 1),
        }
    }

    /// Gate 6 (D-g6w-6): the tables of the cached traces that no pending write holds, least recently used first, go
    /// until W is down to half (`budget::evict_below`: no list of every trace). Only the tables are in W: the facts stay
    /// (D677), or the next commit of each of these traces would read all its spans from the index.
    fn evict_for_room(&mut self) {
        let budget = self.batch_words.budget().clone();
        let (free, before, pending) = (budget.over_half(), budget.w().reserved(), &self.pending);
        let may = |id: &String, c: &Cached| c.facts.tables.is_some() && !pending.contains_key(id);
        let below = crate::plan::budget::evict_below(self.cache.traces.iter().filter(|(id, c)| may(id, c)).map(|(_, c)| (c.used, c.facts.tables.as_ref().map_or(0, Tables::charged))), free);
        let gone = self.cache.forget_tables(|id, c| may(id, c) && c.used < below);
        budget.count(7, gone);
        budget.count(8, before.saturating_sub(budget.w().reserved()) as u64);
    }

    fn count_piece(&self, i: usize, n: u64) {
        self.planned[i].fetch_add(n, Relaxed);
        testing::PIECES_DONE[i].fetch_add(n, Relaxed);
    }

    /// Row 2 of 3.7, for every version of the last commit that this one replaced and whose pieces no table knew
    /// (`PendingTrace::replaced`: true): does a span that STAYS point to them? Then its hour is dirty. Before the commit
    /// that is not known: the span that points may be replaced too, and in a trace that is sent again every one is. (A
    /// look at each `upsert` at once found 9,433 such pointers in the extra load of `small`, and rebuilt 5,240 hours for
    /// spans that were all going.) `stored`: the facts of the traces that are not in the cache. No pending document can
    /// point to such a piece: a pointer is made only from a table.
    fn prove(&mut self, stored: &HashMap<String, Vec<SpanFact>>) -> Result<()> {
        let mut hard = Vec::new();
        for (id, p) in self.pending.iter().filter(|(_, p)| p.replaced.values().any(|unknown| *unknown)) {
            let stays = |x: &SpanFact| !p.replaced.contains_key(&x.span_id);
            let some = match self.cache.traces.get(id) {
                Some(c) => c.facts.iter().any(stays),
                None => stored.get(id).is_some_and(|facts| facts.iter().any(stays)),
            };
            if some {
                hard.extend(self.row2(id, &p.replaced)?.into_iter().map(|hour| (id.clone(), hour)));
            }
        }
        for (id, hour) in hard {
            // Every pending span of the hour came before this mark.
            let p = self.pending.get_mut(&id).expect("a trace of the list above");
            mark(&mut p.dirty, &p.facts, hour);
        }
        Ok(())
    }

    /// `prove` for one trace, from the last commit (`view`): each live document of a span whose pieces no table knew;
    /// no value in `p_in`, `p_out`: nothing to prove; else its own runs in the word list of `r_piece` of each segment,
    /// and the documents of each number found there. One that is live, of a span that stays: a hard case. Gives the
    /// hours of those.
    fn row2(&self, trace_id: &str, replaced: &HashMap<String, bool>) -> Result<Vec<i64>> {
        let s = self.view.searcher();
        let mut hard = Vec::new();
        let mut stays: HashMap<DocAddress, bool> = HashMap::new(); // a span that stays, or not: asked once
        for (span_id, _) in replaced.iter().filter(|(_, unknown)| **unknown) {
            let q = OneSpan::new([self.fields.trace_id, self.fields.span_id], trace_id, span_id);
            for a in s.search(&q, &DocSetCollector)? {
                let seg = s.segment_reader(a.segment_ord);
                let own = runs(seg, a.doc_id, 0)?.concat();
                if own.is_empty() {
                    continue;
                }
                let pointed = self.pointed(&s, &own, replaced, &mut stays)?;
                if pointed {
                    hard.push(seg.fast_fields().i64(f::STARTED_AT)?.first(a.doc_id).unwrap_or(0).div_euclid(HOUR_MS));
                }
                self.count_piece(if pointed { 17 } else { 18 }, 1);
            }
        }
        Ok(hard)
    }

    /// What the last commit has of this span (`doc`: with its texts), when it has one copy, of the same hour, and a span
    /// that stays points to a piece of it. The columns say no first: the stored span is read only when both say that it
    /// may be so.
    fn stored(&self, trace_id: &str, fact: &SpanFact, doc: &TantivyDocument) -> Result<Stored> {
        let (s, packs) = self.view.spans();
        let found = s.search(&OneSpan::new([self.fields.trace_id, self.fields.span_id], trace_id, &fact.span_id), &DocSetCollector)?;
        let (1, Some(&a)) = (found.len(), found.iter().next()) else { return Ok(Stored::Other) };
        let seg = s.segment_reader(a.segment_ord);
        if seg.fast_fields().i64(f::STARTED_AT)?.first(a.doc_id).map(|t| t.div_euclid(HOUR_MS)) != Some(fact.started_at.div_euclid(HOUR_MS)) {
            return Ok(Stored::Other);
        }
        let (own, mut stays) = (runs(seg, a.doc_id, 0)?, HashMap::new());
        let replaced = &self.pending[trace_id].replaced;
        if own.concat().is_empty() || !self.pointed(&s, &own.concat(), replaced, &mut stays)? {
            return Ok(Stored::Other);
        }
        let old = crate::owners::Texts::new(self.fields, crate::owners::Owners::Commit(&s), crate::owners::CALL_CACHE, self.view.owner_counts.clone(), packs).exact(&s, a)?;
        let new = crate::stored::Parts::of(&self.fields, doc)?.exact_span([None, None])?;
        if same_span(&old, &new) {
            return Ok(Stored::Same);
        }
        // A text that differs and that a span points to: its pieces go, so the hour is written again.
        for (w, same) in [old.input == new.input, old.output == new.output].into_iter().enumerate() {
            if !same && self.pointed(&s, &own[w], replaced, &mut stays)? {
                return Ok(Stored::Other);
            }
        }
        Ok(Stored::SameTexts)
    }

    /// Does a live document of a span that is not in `replaced` point to a piece of these runs?
    fn pointed(&self, s: &Searcher, runs: &[std::ops::Range<u64>], replaced: &HashMap<String, bool>, stays: &mut HashMap<DocAddress, bool>) -> Result<bool> {
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let inv = seg.inverted_index(self.fields.r_piece)?;
            for run in runs {
                let (lo, hi) = (Term::from_field_u64(self.fields.r_piece, run.start), Term::from_field_u64(self.fields.r_piece, run.end));
                let mut terms = inv.terms().range().ge(lo.serialized_value_bytes()).lt(hi.serialized_value_bytes()).into_stream()?;
                while terms.advance() {
                    let mut list = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
                    let mut doc = list.doc();
                    while doc != TERMINATED {
                        let stay = match stays.entry(DocAddress::new(ord as u32, doc)) {
                            hash_map::Entry::Occupied(e) => *e.get(),
                            hash_map::Entry::Vacant(e) => {
                                let ids = seg.fast_fields().str(f::SPAN_ID)?.expect("the schema has a span id column");
                                *e.insert(!seg.is_deleted(doc) && !column_text(&ids, doc)?.is_some_and(|id| replaced.contains_key(&id)))
                            }
                        };
                        if stay {
                            return Ok(true);
                        }
                        doc = list.advance();
                    }
                }
            }
        }
        Ok(false)
    }

    fn count_rebuild(&self, i: usize, n: usize) {
        self.rebuilt[i].fetch_add(n as u64, Relaxed);
        testing::REBUILD_DONE[i].fetch_add(n as u64, Relaxed);
    }

    /// The rebuild of every dirty trace and hour of this commit (docs/DESIGN-PIECES.md 3.7), at the start of
    /// `commit_inner`: before the summaries and before the first of the two commits. One trace and hour at a time.
    /// Every text is written whole.
    ///
    /// 1. The final documents of the hour, from the whole trace. Committed: every live document of the trace in
    ///    the last commit that starts in the hour, by document (two copies of a span id are two documents),
    ///    without the span ids that an `upsert` of this commit replaced (`PendingTrace::replaced`: their delete
    ///    is in the index writer already), and none at all after a `delete_trace` (`reset`). Pending: every fact
    ///    of `PendingTrace::facts` that starts in the hour, with its reference: the spans of this commit that
    ///    are left (`Facts::take` already took the ones that were replaced).
    /// 2. One delete: the term of the trace and `started_at` in the hour. It kills the committed documents of the
    ///    hour and the ones that this commit gave to the index before the mark. Every delete of this commit for
    ///    the trace has a lower operation number than the adds below, and Tantivy applies a delete to documents
    ///    with a lower number only.
    /// 3. The adds: the committed documents in the order of the index (`copy_document`), then the pending spans
    ///    in the order of the queue: read back by the reference, `to_doc` with no cutter, and the trace number as
    ///    `apply` adds it. The number is the one the trace already has in this commit: no new one is taken. The
    ///    record holds the span after `normalize`, `settle_cost` and the mask: none of the three runs again.
    ///
    /// The facts are not touched: a rebuild is not a write. It calls no `apply`, no `Facts::take`, and it counts
    /// nothing in `text_bytes` and `spans`: the summaries, the saved sums and the session rows are made from the
    /// facts as in any commit. An error fails the commit before the traces commit, and so the store (D68).
    fn rebuild(&mut self) -> Result<()> {
        let mut todo: Vec<(String, i64)> = self.pending.iter().flat_map(|(id, p)| p.dirty.keys().map(move |hour| (id.clone(), *hour))).collect();
        // A rebuild makes a pending span again from its record. The record of a carried packed span has no text and
        // no row: the span would lose both. Only a replace makes an hour dirty, and an upgrade replaces nothing.
        if self.carrying && !todo.is_empty() {
            return Err(refuse(format!("the build store of an upgrade that carries packs must write an hour of trace {:?} again, and cannot: a packed span of it would lose its text", todo[0].0)));
        }
        if todo.is_empty() {
            return Ok(());
        }
        if self.panic_in_rebuild {
            panic!("testing::PANIC_IN_REBUILD");
        }
        todo.sort_unstable();
        // The deletes below are for what came before: a group that waits goes first (bulk.rs).
        self.bulk.settle(&self.index)?;
        let fs = self.fields;
        // The last commit: one searcher, held for the whole rebuild. A text with a pointer is put together from its
        // owners, live in that commit (also an owner that this commit replaced, 5.2): one resolver for the rebuild.
        let (searcher, packs) = self.view.spans();
        let mut texts = crate::owners::Texts::new(fs, crate::owners::Owners::Commit(&searcher), match testing::REBUILD_CACHE.load(Relaxed) {
            0 => crate::owners::REBUILD_CACHE,
            n => n,
        }, self.view.owner_counts.clone(), packs);
        for (trace_id, hour) in todo {
            // The hour is the half-open range from `hour * HOUR_MS` to the next hour line (the floor rule, negative
            // times too). Where a line would pass the ends of `i64`, that end of the range is open.
            let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));
            // A rebuild of an hour of a candidate cancels a pack job (docs/pack-design.md 5.2).
            self.pack_touch(self.pending[&trace_id].num, &trace_id, "a rebuild of an hour of");
            let p = &self.pending[&trace_id];
            let (num, given) = (p.num, p.dirty[&hour]);
            let (mut committed, mut visits): (Vec<(usize, DocId)>, usize) = (Vec::new(), 0);
            if !p.reset {
                for (ord, seg) in searcher.segment_readers().iter().enumerate() {
                    let ff = seg.fast_fields();
                    let time = ff.i64(f::STARTED_AT)?;
                    if from.is_some_and(|from| time.max_value() < from) || to.is_some_and(|to| time.min_value() >= to) {
                        continue; // no span of the segment starts in the hour
                    }
                    let inv = seg.inverted_index(fs.trace_id)?;
                    let Some(info) = inv.terms().get(trace_id.as_bytes())? else { continue };
                    let ids = ff.str(f::SPAN_ID)?.expect("the schema has a span id column");
                    // A packed span of the hour is not written again (docs/pack-design.md 6.2, step 8): its text is
                    // in its pack, and a copy made here would have none. The delete below leaves it too.
                    let packed = crate::packs::row_column(&fs, seg)?;
                    let mut list = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
                    let mut doc = list.doc();
                    while doc != TERMINATED {
                        if !seg.is_deleted(doc) && !packed.as_ref().is_some_and(|rows| rows.first(doc).is_some()) {
                            visits += 1;
                            let inside = time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour);
                            if inside && !column_text(&ids, doc)?.is_some_and(|id| p.replaced.contains_key(&id)) {
                                committed.push((ord, doc));
                            }
                        }
                        doc = list.advance();
                    }
                }
            }
            // In the order of the queue, which the facts keep. (Not that of the places: a load with no log has two files.)
            let mut pending: Vec<Ref> = Vec::new();
            for x in p.facts.iter().filter(|x| x.started_at.div_euclid(HOUR_MS) == hour) {
                let at = x.at.as_deref().ok_or_else(|| refuse(format!("a rebuild needs the pending span {:?} of trace {trace_id:?} again, and it has no reference into the write log or the spool", x.span_id)))?;
                pending.push(*at);
            }
            self.count_rebuild(1, 1);
            self.count_rebuild(10, self.replaying as usize);
            self.count_rebuild(4, given);
            self.count_rebuild(6, visits);

            let mut gone: Vec<Box<dyn Query>> = vec![Box::new(TermQuery::new(Term::from_field_text(fs.trace_id, &trace_id), IndexRecordOption::Basic))];
            gone.extend(time_range(fs.started_at, from, to));
            let gone: Box<dyn Query> = Box::new(BooleanQuery::intersection(gone));
            // With packs in the format: "and the document has no `pk_row`". A build with no packs gives the same query
            // as before.
            self.bulk.delete_now(&self.index, if fs.pk.is_some() { Box::new(crate::packs::Unpacked(gone)) } else { gone })?;
            testing::abort_in_rebuild(0);

            let mut added = 0;
            let mut open: Option<(usize, tantivy::store::StoreReader, CopyColumns)> = None;
            for (ord, doc) in committed {
                if open.as_ref().is_none_or(|o| o.0 != ord) {
                    let seg = searcher.segment_reader(ord as u32);
                    // One block: the documents of a segment are read in their order.
                    open = Some((ord, seg.get_store_reader(1)?, CopyColumns::open(seg)?));
                }
                let (_, stored, columns) = open.as_ref().expect("opened above");
                let whole = texts.whole(searcher.segment_reader(ord as u32), doc, stored.get(doc)?)?;
                let (new, bytes) = copy_document(&fs, &whole, columns, doc);
                if std::mem::replace(&mut added, 1) > 0 {
                    testing::abort_in_rebuild(1);
                }
                self.index.add_document(new)?;
                self.count_rebuild(2, 1);
                self.count_rebuild(7, 1);
                self.count_rebuild(8, bytes);
            }
            drop(open);
            for at in pending {
                let span = self.read_span(&at)?;
                let bytes = span.input.len() + span.output.len();
                let (mut doc, _) = fs.to_doc(span, [None, None])?;
                doc.add_u64(fs.trace_num, num);
                if std::mem::replace(&mut added, 1) > 0 {
                    testing::abort_in_rebuild(1);
                }
                self.index.add_document(doc)?;
                self.count_rebuild(3, 1);
                self.count_rebuild(8, bytes);
                self.rebuilt[9].fetch_max(at.len as u64, Relaxed);
                testing::REBUILD_DONE[9].fetch_max(at.len as u64, Relaxed);
            }
            // The hour is PLAIN (3.7, step 5): no table, and every document of it is whole now.
            let p = self.pending.get_mut(&trace_id).expect("a dirty trace is pending");
            if let Some(t) = &mut p.tables {
                t.make_plain(hour);
            }
            p.facts.plain_hour(hour);
            if let Some(c) = self.cache.traces.get_mut(&trace_id) {
                c.facts.plain_hour(hour);
            }
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<u64> {
        if let Some(hold) = self.hold.take() {
            hold.wait();
        }
        let res = self.commit_inner(false, None);
        if res.is_err() {
            self.forget();
        }
        res
    }

    /// `testing::fail_commits`: the error of a `prepare_commit` of Tantivy 0.27 that got no thread for its indexing
    /// worker (`index_writer.rs`, `add_indexing_worker`: the error of the spawn, as an `IoError`).
    fn no_thread(shared: &Shared, at: usize) -> Result<()> {
        let count = &shared.fail_commits[at];
        let left = count.load(Relaxed);
        if left > 0 && count.compare_exchange(left, left - 1, Relaxed, Relaxed).is_ok() {
            return Err(Error::Index(tantivy::TantivyError::IoError(Arc::new(std::io::Error::from(std::io::ErrorKind::WouldBlock)))));
        }
        Ok(())
    }

    /// The caches may no longer match the index, or nobody needs them (`rest`): read from the index again.
    fn forget(&mut self) {
        self.cache = FactCache::default();
        self.rows = HashMap::new();
        self.shared.cached.store(0, Relaxed);
    }

    /// `Store::drop_before` on the writer thread: every span that started before `cutoff` (a whole hour) goes, and
    /// everything made from spans is exact again after it. `seq` is the number of the drop's log record.
    ///
    /// A drop is a commit of its own. What was written before it is committed first, so the drop commit holds the
    /// drop and nothing else, and what it does follows from the store before it and the cutoff alone. That is why a
    /// stop between its two commits can be finished from the cutoff in the commit record (`finish_drop`), with no
    /// list of what changed: a big drop changes millions of summaries.
    ///
    /// Most old traces lose all their spans: their summaries go by one delete of a time range, with no look at
    /// their spans. The few traces that keep spans from the cutoff on (they cross it) go the way of touched traces:
    /// the commit makes their summaries again from the spans left.
    // ponytail: one drop holds in memory the ids of the dropped traces (only if the store has scores) and the ids of
    // the sessions that start before the cutoff, and looks each of those sessions up in every traces segment. Fine
    // for a drop of a day (about 100 bytes per trace); a first drop of very many traces should go in steps (call
    // `drop_before` with rising cutoffs).
    fn drop_old(&mut self, cutoff: i64, seq: u64) -> Result<DropReport> {
        if self.dirty {
            self.commit()?;
        }
        (self.applied_seq, self.dirty) = (seq, true); // with nothing to drop, the next commit holds the record
        let res = self.drop_inner(cutoff);
        if res.is_err() {
            self.forget();
        }
        res
    }

    fn drop_inner(&mut self, cutoff: i64) -> Result<DropReport> {
        let fs = self.fields;
        let before = |field| time_range(field, None, Some(cutoff)).expect("a range with an end");
        let (spans, ts) = (self.reader.searcher(), self.treader.searcher());
        let old_spans = before(fs.started_at).weight(EnableScoring::disabled_from_schema(spans.schema()))?;
        let mut report = DropReport { cutoff, ..Default::default() };
        for seg in spans.segment_readers() {
            let n = old_spans.count(seg)?;
            report.spans_dropped += n as u64;
            report.segments_removed += u64::from(n > 0 && n == seg.num_docs());
        }
        if report.spans_dropped == 0 {
            return Ok(report);
        }
        // The oldest traces go, and they are the candidates of a pack job (docs/pack-design.md 5.2).
        self.pack_cancel("a drop of old spans");
        self.retire_before.fetch_max(cutoff, Relaxed);
        // The traces with a span before the cutoff: those whose summary starts before it.
        let old_traces = before(fs.tr_started_at).weight(EnableScoring::disabled_from_schema(ts.schema()))?;
        let mut nums = Vec::new();
        for seg in ts.segment_readers() {
            let col = seg.fast_fields().u64(f::TRACE_NUM)?;
            each_live(&*old_traces, seg, |doc| {
                nums.extend(col.first(doc));
                Ok(())
            })?;
        }
        let traces = Nums::of(&nums);
        drop(nums);
        // Of those, the traces that keep a span: a span at or after the cutoff with one of their numbers. Only
        // segments with such a time and such a number are read (the ranges are in the column headers). Traces get
        // their numbers in the order they come, so with live traffic these are the few segments around the cutoff.
        // ponytail: one thread, every span of those segments. With traces imported in no time order that is every
        // segment; split by segment over threads if a drop on such a store is too slow.
        let mut cut: HashMap<u64, String> = HashMap::new();
        for seg in spans.segment_readers() {
            let ff = seg.fast_fields();
            let (time, num) = (ff.i64(f::STARTED_AT)?, ff.u64(f::TRACE_NUM)?);
            if time.max_value() < cutoff || num.min_value() > traces.to || num.max_value() < traces.from {
                continue;
            }
            let ids = ff.str(f::TRACE_ID)?.expect("the schema has a trace id column");
            for doc in 0..seg.max_doc() {
                let Some(n) = num.first(doc).filter(|n| traces.contains(*n)) else { continue };
                if time.first(doc).is_some_and(|t| t >= cutoff) && !seg.is_deleted(doc) && !cut.contains_key(&n) {
                    cut.insert(n, column_text(&ids, doc)?.unwrap_or_default());
                }
            }
        }
        report.traces_cut = cut.len() as u64;
        report.traces_dropped = traces.len - report.traces_cut;

        self.bulk.delete_now(&self.index, before(fs.started_at))?;
        // The summaries of all those traces. The commit writes the ones of the cut traces again, after this delete.
        self.traces.delete_query(before(fs.tr_started_at))?;
        // The saved sums of the hours before the cutoff: every span of those hours is gone.
        let hour = cutoff.div_euclid(HOUR_MS);
        self.traces.delete_query(time_range(fs.ru_hour, None, Some(hour)).expect("a range with an end"))?;
        self.rows.retain(|k, _| k.hour >= hour);
        // The scores of the traces that lost all their spans, by trace id (a score has no time of its trace).
        let of_type = |t| TermQuery::new(Term::from_field_u64(fs.doc_type, t), IndexRecordOption::Basic);
        if ts.search(&of_type(DOC_SCORE), &Count)? > 0 {
            let mut ids: Vec<Term> = Vec::new();
            for seg in ts.segment_readers() {
                let ff = seg.fast_fields();
                // No trace id in the segment: it has no summary (only scores on sessions, rows, the commit record).
                let (num, Some(id)) = (ff.u64(f::TRACE_NUM)?, ff.str(f::TRACE_ID)?) else { continue };
                each_live(&*old_traces, seg, |doc| {
                    if num.first(doc).is_some_and(|n| !cut.contains_key(&n)) {
                        ids.extend(column_text(&id, doc)?.map(|t| Term::from_field_text(fs.trace_id, &t)));
                    }
                    if ids.len() >= SCORE_DELETE_IDS {
                        self.traces.delete_query(Box::new(TermSetQuery::new(std::mem::take(&mut ids))))?;
                    }
                    Ok(())
                })?;
            }
            if !ids.is_empty() {
                self.traces.delete_query(Box::new(TermSetQuery::new(ids)))?;
            }
        }
        // The session rows that change: a session with an old trace starts before the cutoff. The commit makes
        // them again from the summaries that stay.
        let old_sessions = BooleanQuery::intersection(vec![Box::new(of_type(DOC_SESSION)), before(fs.ss_started_at)]);
        let old_sessions = old_sessions.weight(EnableScoring::disabled_from_schema(ts.schema()))?;
        for seg in ts.segment_readers() {
            let Some(id) = seg.fast_fields().str(f::SS_ID)? else { continue };
            each_live(&*old_sessions, seg, |doc| {
                self.repaired_sessions.extend(column_text(&id, doc)?);
                Ok(())
            })?;
        }
        self.cache.forget_before(cutoff);
        for (num, id) in cut {
            self.pending.insert(id, PendingTrace { num, ..Default::default() });
        }
        // A pack with no live row after this drop leaves the payload at this commit, and its file goes after it
        // (docs/pack-design.md section 9). The snapshot keeps it until the commit is made.
        let gone = self.packs_without_rows(&spans, cutoff)?;
        {
            self.packs.retain(|n| !gone.contains(n));
            publish::step(41);
        }
        self.commit_inner(false, Some(Alone::Drop(&Dropped { cutoff, traces })))?;
        self.packs_gone(&gone)?;
        Ok(report)
    }

    /// A drop stopped between its two commits: the traces index has it, the span index still has the old spans.
    /// Finish it: delete those spans and commit the span index with the number of the traces index's commit. (The
    /// other way, to take the drop back, would need every dropped summary and score in the commit record.)
    fn finish_drop(&mut self, cutoff: i64, seq: u64) -> Result<()> {
        self.retire_before.fetch_max(cutoff, Relaxed);
        self.bulk.delete_now(&self.index, time_range(self.fields.started_at, None, Some(cutoff)).expect("a range with an end"))?;
        self.finish_spans(seq)
    }

    /// The end of `finish_drop` and `finish_delete`: commits the span index alone, with the number of the traces
    /// index's commit, so both indexes hold the same commit again.
    fn finish_spans(&mut self, seq: u64) -> Result<()> {
        let committing = testing::Committing::new();
        let payload = self.span_payload(seq);
        let mut prepared = self.index.prepare_commit()?;
        prepared.set_payload(&payload);
        self.last_opstamp = prepared.commit()?;
        drop(committing);
        self.reader.reload()?;
        self.show();
        (self.applied_seq, self.committed_seq) = (seq, seq);
        let mut wal = self.wal.lock().unwrap();
        wal.used_up_to(seq); // the record of the drop or delete may not be in the log (no log, or lost with the machine)
        wal.committed(seq)
    }

    /// The retention timer (`Options::retention`). If the last commit holds a span that is too old, puts a drop in
    /// the queue the way `Store::drop_before` does: behind the writes that are already there, with a log record of
    /// its own. So the drop keeps its place among the writes, also when they are applied again after a crash.
    fn retention_tick(&mut self) -> Result<()> {
        let Some(keep) = self.opts.retention else { return Ok(()) };
        let cutoff = too_old(keep);
        self.retire_before.fetch_max(cutoff, Relaxed);
        let old = time_range(self.fields.started_at, None, Some(cutoff)).expect("a range with an end");
        if self.reader.searcher().search(&old, &Count)? == 0 {
            return Ok(());
        }
        let record = match self.opts.durability {
            Durability::None => None,
            _ => Some(Wal::encode(&OpRef::DropBefore(cutoff), false)?),
        };
        // The locks in the order of the callers (`Store::submit`).
        let mut wal = self.wal.lock().unwrap();
        let tx = self.tx.lock().unwrap();
        if let Some(tx) = tx.as_ref() {
            // An append that fails: the log refuses every later record by itself (`Wal::append`), and the error
            // fails the store (`run`).
            let seq = wal.append(record)?.seq;
            let _ = tx.send(Msg::Drop { seq, cutoff, ack: None });
        }
        Ok(())
    }

    /// The scores as the last commit holds them, for these score keys and for every score of these traces.
    fn scores_now(&self, keys: &[String], traces: &[&str]) -> Result<Vec<Score>> {
        let fs = &self.fields;
        let mut q: Vec<Box<dyn Query>> = Vec::new();
        if !keys.is_empty() {
            q.push(Box::new(TermSetQuery::new(keys.iter().map(|k| Term::from_field_text(fs.sc_key, k)))));
        }
        if !traces.is_empty() {
            q.push(Box::new(BooleanQuery::intersection(vec![
                Box::new(TermSetQuery::new(traces.iter().map(|t| Term::from_field_text(fs.trace_id, t)))) as Box<dyn Query>,
                Box::new(TermQuery::new(Term::from_field_u64(fs.doc_type, DOC_SCORE), IndexRecordOption::Basic)),
            ])));
        }
        if q.is_empty() {
            return Ok(vec![]);
        }
        let s = self.treader.searcher();
        s.search(&BooleanQuery::union(q), &DocSetCollector)?.into_iter().map(|a| Ok(fs.score_from_doc(&s.doc(a)?))).collect()
    }

    /// `traces_only`: commit the traces index alone (`repair`). `alone`: the commit is a drop (`drop_old`): the
    /// touched traces are the cut ones, and their spans before the cutoff no longer count. Or it is a delete
    /// (`delete_traces`): no trace is touched, the saved sums lose what the deleted spans gave them.
    fn commit_inner(&mut self, traces_only: bool, alone: Option<Alone>) -> Result<u64> {
        let all = Instant::now();
        // What can make this commit wait (ANU-89 step 4): the merges that run next to it now, and the disk.
        let (merges, bytes) = self.span_rule.running();
        for (at, n) in [(40, merges), (41, bytes), (42, self.trace_rule.running().0), (37, std::mem::take(&mut self.applied_spans))] {
            testing::COMMIT_TIMES[at].store(n, Relaxed);
        }
        let used = (testing::usage(false), testing::usage(true));
        if self.check {
            self.check_read_back()?;
        }
        // The last group of a load: its segment is made while this thread makes the summaries.
        self.bulk.flush(&self.index)?;
        let part = Instant::now();
        // Facts of the spans in the index come from the cache, or else from the index itself.
        let mut stored = {
            let mut ids: Vec<&str> = self.pending.iter().filter(|(id, p)| !p.new && !self.cache.traces.contains_key(*id)).map(|(id, _)| id.as_str()).collect();
            ids.sort_unstable();
            committed_facts(&self.reader.searcher(), &self.fields, &ids)?
        };
        testing::work(3, stored.values().map(Vec::len).sum());
        testing::add_time(3, part);
        let part = Instant::now();
        self.prove(&stored)?;
        self.rebuild()?;
        testing::add_time(2, part);
        let part = Instant::now();
        let (dropped, erased, taken) = match alone {
            Some(Alone::Drop(d)) => (Some(d), None, HashMap::new()),
            Some(Alone::Delete(nums, taken)) => (None, Some(nums), taken),
            None => (None, None, HashMap::new()),
        };
        self.update_merge_policy();
        let touched: Vec<String> = self.pending.keys().cloned().collect();
        self.number(touched.iter().map(String::as_str))?; // traces marked by `repair` have no number yet
        // The summary of every trace touched since the last commit: the spans in the index, minus the replaced
        // ones, plus the new ones. And move the saved sums by the same spans. For a big trace in the cache this is
        // work for the spans that went and came, not for all its spans (`Facts`).
        let mut pending = std::mem::take(&mut self.pending);
        let deleted: Vec<String> = pending.iter().filter(|(_, p)| p.reset).map(|(id, _)| id.clone()).collect();
        let mut now: Vec<(String, Facts, u64)> = Vec::with_capacity(pending.len());
        // Their new summaries, in the order of `now`.
        let mut made: Vec<Summary> = Vec::with_capacity(pending.len());
        let mut deltas: HashMap<RowKey, Delta> = taken;
        // Sessions whose rows change: of every touched trace before (its summary in the last commit equals the one
        // of its committed facts) and after, and those `repair` names. New summaries by session.
        let mut sessions = std::mem::take(&mut self.repaired_sessions);
        let mut parts: HashMap<String, Vec<Part>> = HashMap::new();
        for (trace_id, p) in &mut pending {
            let mut facts = match self.cache.take(trace_id) {
                Some(f) => f,
                None => {
                    // Not in the cache: its spans come from the index, and its summary in the last commit from them.
                    let mut f = Facts::of(stored.remove(trace_id).unwrap_or_default(), self.big_from);
                    f.summary();
                    f
                }
            };
            let last = facts.last.take();
            sessions.extend(last.as_ref().and_then(|l| l.session.clone()));
            if (!p.reset && facts.len > 0) || p.stale {
                self.traces.delete_term(Term::from_field_text(self.fields.tr_id, trace_id)); // the summary of the last commit
            }
            if p.reset {
                testing::work(1, facts.len);
                for x in facts.iter() {
                    deltas.entry(RowKey::of(x)).or_default().add(x, -1);
                }
                facts = Facts::default();
            }
            for id in p.replaced.keys() {
                testing::work(1, facts.looks());
                for x in facts.take(id) {
                    deltas.entry(RowKey::of(&x)).or_default().add(&x, -1);
                }
            }
            if let Some(d) = dropped {
                // No change of the saved sums for the spans a drop removes: their rows go whole.
                testing::work(1, facts.len);
                facts.retain(|x| x.started_at >= d.cutoff, self.big_from);
            }
            let from = facts.slots.len(); // the new spans come after the ones that stay
            for mut x in std::mem::take(&mut p.facts.slots).into_iter().flatten() {
                x.at = None; // the reference goes at the commit: the index holds the span from here on
                testing::work(1, 1);
                deltas.entry(RowKey::of(&x)).or_default().add(&x, 1);
                facts.push(x, self.big_from);
            }
            if let Some(mut sm) = facts.summary() {
                // The previews. A new span came with its texts. A span of an earlier commit that gave a preview
                // then and gives it now: the text of then (the cache has it).
                let old = last.map(|l| l.texts).unwrap_or_default();
                for (src, old) in [&mut sm.input, &mut sm.output].into_iter().zip(old) {
                    if let (Some(src), Some(old)) = (src, old) {
                        if src.text.is_none() && src.is(&old) {
                            src.text = old.text;
                        }
                    }
                }
                facts.forget_texts(from);
                // The tables go back with the facts (3.4): a trace with none is PLAIN for its next writes.
                facts.tables = p.tables.take();
                made.push(sm);
                now.push((trace_id.clone(), facts, p.num));
            }
        }
        testing::add_time(3, part);
        let part = Instant::now();
        // The previews that are left: of old spans whose text the writer does not have (the trace was not in the
        // cache, or the span gave no preview at the last commit). Read from the stored spans of the last commit:
        // such a span was not written, replaced or dropped in this one.
        let mut gaps: Vec<(usize, usize)> = Vec::new(); // (place in `made`, 0: the input, 1: the output)
        for (i, sm) in made.iter().enumerate() {
            gaps.extend([&sm.input, &sm.output].into_iter().enumerate().filter(|(_, s)| s.as_ref().is_some_and(|s| s.text.is_none())).map(|(which, _)| (i, which)));
        }
        if !gaps.is_empty() {
            let wanted: Vec<Want> = gaps
                .iter()
                .map(|&(i, which)| {
                    let src = [&made[i].input, &made[i].output][which].as_ref().expect("a gap has a source");
                    let of = match &src.tie {
                        None => Of::One { started_at: src.started_at, is_root: src.is_root, ended_at: src.ended_at },
                        Some(tie) => Of::Tied { started_at: src.started_at, tie },
                    };
                    Want { trace_id: &now[i].0, span_id: &src.span_id, which, of }
                })
                .collect();
            // The last commit, with the packs that it names: an old preview of a packed span comes from its row
            // (docs/pack-design.md 6.2, step 13).
            let (texts, read) = stored_texts(&self.reader.searcher(), &self.pack_set, &self.fields, &self.view.owner_counts, &wanted, KEPT_PREVIEW_CHARS)?;
            testing::work(7, read as usize);
            drop(wanted);
            for ((i, which), text) in gaps.into_iter().zip(texts) {
                let sm = &mut made[i];
                [&mut sm.input, &mut sm.output][which].as_mut().expect("a gap has a source").text = Some(text);
            }
        }
        for ((trace_id, facts, num), sm) in now.iter_mut().zip(&made) {
            facts.keep_texts(sm);
            testing::work(6, sm.facts.len());
            self.known.remember(trace_id);
            self.traces.add_document(trace_doc(&self.fields, trace_id, *num, sm))?;
            if let Some(id) = &sm.session {
                sessions.insert(id.clone());
                parts.entry(id.clone()).or_default().push(Part::of(trace_id, sm));
            }
        }
        drop(made);
        testing::add_time(4, part);
        let part = Instant::now();
        if !sessions.is_empty() {
            // The summaries of touched traces in the last commit are replaced, and those of dropped traces are
            // gone: leave them out by number.
            let nums: HashSet<u64> = pending.values().map(|p| p.num).collect();
            let skip = |n: u64| nums.contains(&n) || dropped.is_some_and(|d| d.traces.contains(n)) || erased.is_some_and(|d| d.contains(n));
            for (id, row) in session::rebuild(&self.treader.searcher(), &self.fields, &sessions, &skip, parts)? {
                self.traces.delete_term(Term::from_field_text(self.fields.ss_id, &id));
                match row {
                    Some(doc) => drop(self.traces.add_document(doc)?),
                    // The drop took the last trace of the session: the scores on the session go with it, as the
                    // scores of a dropped trace do. (A delete does the same in `delete_inner`. In any other commit
                    // a session with no trace left keeps its scores: its traces moved, or one `delete_trace` ran.)
                    None if dropped.is_some() => drop(self.traces.delete_term(Term::from_field_text(self.fields.sc_session, &id))),
                    None => {}
                }
            }
        }
        testing::add_time(5, part);
        let part = Instant::now();
        let rows = self.write_rows(deltas)?;
        testing::add_time(6, part);
        let part = Instant::now();
        // The two indexes commit one after the other: traces first, then spans. A crash between them leaves the
        // traces index one commit ahead. Its commit record says what that commit changed, so that `open` can take
        // it back (`repair`).
        let undo = if traces_only {
            Undo::default() // after it, the traces index holds the same commit as the spans
        } else if let Some(d) = dropped {
            Undo { drop_before: Some(d.cutoff), ..Default::default() } // `repair` finishes it from the cutoff alone
        } else if erased.is_some() {
            Undo { delete: true, ..Default::default() } // `repair` finishes it from the summaries that are left
        } else {
            let score_keys = std::mem::take(&mut self.score_keys);
            let old_scores = self.scores_now(&score_keys, &deleted.iter().map(String::as_str).collect::<Vec<_>>())?;
            let rows = rows.iter().map(|(k, _)| k.term()).collect();
            Undo { traces: touched, rows, score_keys, old_scores, sessions: sessions.into_iter().collect(), drop_before: None, delete: false }
        };
        self.traces.delete_term(Term::from_field_u64(self.fields.doc_type, DOC_COMMIT));
        let mut record = TantivyDocument::default();
        record.add_u64(self.fields.doc_type, DOC_COMMIT);
        record.add_text(self.fields.cm_undo, serde_json::to_string(&undo).map_err(std::io::Error::other)?);
        self.traces.add_document(record)?;
        let seq = self.applied_seq;
        let payload = self.payload(self.commit_as.unwrap_or(seq));
        let span_payload = self.span_payload(self.commit_as.unwrap_or(seq));
        testing::add_time(7, part);
        let committing = testing::Committing::new();
        Self::no_thread(&self.shared, 0)?;
        // Both indexes end their segments BEFORE the first commit (D549): for the span index that is most of the work
        // (its workers write the texts of every span since the last commit). Between the two commits a reader has no
        // whole commit to open and a crash needs the repair, so only the second commit itself may be in there.
        // And they end them side by side (D610): one after the other made a load 6% slower.
        fn end(traces: &mut IndexWriter) -> tantivy::Result<tantivy::indexer::PreparedCommit<'_>> {
            let part = Instant::now();
            let prepared = traces.prepare_commit()?;
            testing::add_time(8, part);
            Ok(prepared)
        }
        let meet = if traces_only { None } else { self.shared.meet.lock().unwrap().take() };
        let wait = || meet.as_ref().map(|m| m.wait());
        let (traces, index, bulk) = (&mut self.traces, &mut self.index, &mut self.bulk);
        let (mut prepared, spans) = std::thread::scope(|side| -> Result<_> {
            if traces_only {
                return Ok((end(traces)?, None));
            }
            // No thread for it is the same error as no thread for the workers that Tantivy starts in `prepare_commit`.
            let traces = std::thread::Builder::new().name("magpie-commit".into()).spawn_scoped(side, || { wait(); end(traces) }).map_err(|e| tantivy::TantivyError::IoError(Arc::new(e)))?;
            wait();
            let part = Instant::now();
            // The segments of a load too (bulk.rs): no group may still run when the first commit goes out.
            bulk.settle(index)?;
            let spans = index.prepare_commit()?;
            testing::add_time(10, part);
            Ok((traces.join().unwrap_or_else(|e| std::panic::resume_unwind(e))?, Some(spans)))
        })?;
        let part = Instant::now();
        prepared.set_payload(&payload);
        prepared.commit()?;
        testing::add_time(9, part);
        let abort_alone = (dropped.is_some() && testing::ABORT_IN_DROP.load(Relaxed)) || (erased.is_some() && testing::ABORT_IN_DELETE.load(Relaxed));
        if testing::ABORT_BETWEEN_COMMITS.load(Relaxed) || abort_alone {
            std::process::abort();
        }
        let hold = self.shared.between.lock().unwrap().take();
        if let Some(hold) = hold {
            hold.wait();
        }
        if let Some(mut prepared) = spans {
            Self::no_thread(&self.shared, 1)?;
            let part = Instant::now();
            prepared.set_payload(&span_payload);
            self.last_opstamp = prepared.commit()?;
            testing::add_time(11, part);
        }
        drop(committing);
        if !traces_only {
            let part = Instant::now();
            self.reader.reload_changed()?;
            testing::add_time(12, part);
        }
        let part = Instant::now();
        self.treader.reload_changed()?;
        self.known.committed(&self.treader.searcher());
        testing::add_time(13, part);
        let part = Instant::now();
        self.show();
        self.committed_seq = seq;
        self.dirty = false;
        (self.uncommitted_bytes, self.uncommitted_text, self.uncommitted_held, self.since) = (0, 0, 0, None);
        self.groups_committed = self.bulk.groups();
        self.wal.lock().unwrap().committed(seq)?; // the log up to here is no longer needed
        if self.check && now.iter().any(|(_, facts, _)| facts.iter().any(|x| x.at.is_some())) {
            return Err(refuse("READ-BACK: a reference stayed on a fact that goes into the cache (the commit takes every reference away)".into()));
        }
        for (trace_id, facts, num) in now {
            self.cache.put(trace_id, facts, num);
        }
        self.cache.shrink(self.opts.trace_cache_spans);
        if testing::MEASURE_CACHE.load(Relaxed) {
            let bytes: usize = self.cache.traces.iter().map(|(id, c)| id.capacity() + c.facts.bytes()).sum();
            testing::CACHE_HELD[0].store(self.cache.spans as u64, Relaxed);
            testing::CACHE_HELD[1].store(bytes as u64, Relaxed);
        }
        if self.rows.len() + rows.len() > ROW_CACHE {
            self.rows.clear(); // ponytail: forget all; an LRU if lookups of saved rows show up in commit time
        }
        for (k, t) in rows {
            match t.count {
                0 => self.rows.remove(&k),
                _ => self.rows.insert(k, t),
            };
        }
        self.shared.cached.store((self.cache.traces.len() + self.rows.len()) as u64, Relaxed);
        testing::add_time(14, part);
        testing::add_time(1, all);
        testing::add_usage(43, false, used.0);
        testing::add_usage(46, true, used.1);
        testing::add_count(0, 1);
        let segments = |s: &tantivy::Searcher| s.segment_readers().len() as u64;
        testing::COMMIT_TIMES[27].store(segments(&self.reader.searcher()), Relaxed);
        testing::COMMIT_TIMES[28].store(segments(&self.treader.searcher()), Relaxed);
        Ok(self.last_opstamp)
    }

    /// Puts the changed saved-sum rows into the traces index. Returns the rows with their new values.
    fn write_rows(&mut self, deltas: HashMap<RowKey, Delta>) -> Result<Vec<(RowKey, Totals)>> {
        let mut keys: Vec<RowKey> = deltas.keys().chain(self.repaired_rows.keys()).cloned().collect();
        keys.sort_unstable();
        keys.dedup();
        // Values in the last commit: from `repair`, the cache, or else the index.
        let unknown: Vec<String> =
            keys.iter().filter(|k| !self.repaired_rows.contains_key(*k) && !self.rows.contains_key(*k)).map(RowKey::term).collect();
        let mut sorted: Vec<&str> = unknown.iter().map(String::as_str).collect();
        sorted.sort_unstable();
        let found = if sorted.is_empty() { HashMap::new() } else { rollup::rows(&self.treader.searcher(), &self.fields, &sorted)? };
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let term = k.term();
            let (base, exists) = match (self.repaired_rows.remove(&k), self.rows.get(&k), found.get(&term)) {
                (Some(t), _, _) => (t, true), // the row in the index may be anything: replace it
                (None, Some(t), _) | (None, None, Some(t)) => (*t, true),
                (None, None, None) => (Totals::default(), false),
            };
            let t = base.apply(&deltas.get(&k).copied().unwrap_or_default(), &k)?;
            if exists {
                self.traces.delete_term(Term::from_field_text(self.fields.ru_key, &term));
            }
            if t.count > 0 {
                self.traces.add_document(rollup::row_doc(&self.fields, &k, &t))?;
            }
            out.push((k, t));
        }
        Ok(out)
    }

    /// After a write: is a commit due for the memory that the writer holds since the last one? ONE rule, asked by the
    /// writer thread after each write and by the replay of the log at an open after each record (ANU-77: the replay
    /// applied a whole log and committed once, at its end, so its memory grew with the log).
    fn commit_due(&mut self) -> bool {
        // Gate 6 (D-g6w-6): W holds three quarters or more: committed tables go first, and when the pending ones hold
        // it, a commit (between two operations, never inside one).
        let room = self.batch_words.budget().pressed() && {
            self.evict_for_room();
            self.batch_words.budget().pressed() && self.dirty
        };
        if room {
            self.batch_words.budget().count(9, 1);
        }
        room || self.full()
    }

    /// Is it time for a commit, for what the store holds in memory since the last one?
    fn full(&self) -> bool {
        let Some(l) = self.bulk.limits.filter(|_| self.bulk.on()) else { return self.uncommitted_bytes >= self.opts.max_queued_bytes };
        let (text, facts) = (self.uncommitted_text, self.uncommitted_bytes - self.uncommitted_text);
        // A load: where no group is cut short, if such a place comes soon.
        let reached = |bytes: usize, limit: usize| bytes >= limit && (self.bulk.between_groups() || bytes >= limit.saturating_add(l.text_bytes));
        // The facts and the time do not wait for the end of a group. So a commit comes at the end of one when the next
        // could not end before it: a commit in the middle of a group leaves one segment more.
        let groups = self.bulk.groups() - self.groups_committed;
        let last = self.bulk.between_groups() && groups > 0;
        // The facts and the pieces share a part of the memory, and most loads need little of it for the pieces (D739). When
        // the pieces take more, a commit gives back what the facts have.
        let facts = facts + self.batch_words.budget().w().reserved().min(l.pieces_bytes);
        let commit_facts = l.commit_facts.saturating_add(l.pieces_bytes);
        reached(text, l.commit_text)
            || (self.opts.durability != Durability::None && reached(self.uncommitted_bytes, l.commit_log))
            || facts >= commit_facts
            || (last && facts + facts / groups as usize > commit_facts)
            // (By four fifths of the time: a group can take longer than those before it. On a slow machine a group takes
            // more than the last fifth, so the rule looks at the next one, not at the time that is left.)
            || (last && self.opts.commit_interval.zip(self.since).is_some_and(|(every, since)| {
                let gone = since.elapsed();
                gone + gone / groups as u32 > every.max(Duration::from_millis(l.max_wait_ms)) / 5 * 4
            }))
            // As many bytes as with no load when the volume gets full: the room that a write must leave for the
            // commits (space.rs) is for what waits, and a load lets more wait.
            || (self.uncommitted_bytes >= self.opts.max_queued_bytes && self.space.low(2 * pending(&self.shared)).is_some())
    }

    /// When the timer commits what was written up to now (`Options::commit_interval`). `old`: the deadline so far.
    fn deadline(&self, old: Option<Instant>) -> Option<Instant> {
        let every = self.opts.commit_interval?;
        match (self.since, self.bulk.limits) {
            // A load: at the first pause, and after `max_wait_ms` at the latest.
            (Some(since), Some(l)) if self.bulk.on() => Some((self.last_op + every).min(since + every.max(Duration::from_millis(l.max_wait_ms)))),
            _ => old.or(Some(self.last_op + every)),
        }
    }

    fn hold_merges(&mut self, on: bool) {
        self.span_rule.hold(on);
        self.holding = on;
        self.join_due |= on;
    }

    /// The payload of a commit that holds every log record up to `seq`. Merges of `join` that still run are lost if the
    /// process dies now, so they are due until they end.
    fn payload(&self, seq: u64) -> String {
        self.payload_with(seq, false)
    }

    /// The payload of a commit of the SPAN index: `payload` and the packs of the store (packs.rs). With no pack it has
    /// the same bytes.
    fn span_payload(&self, seq: u64) -> String {
        self.payload_with(seq, true)
    }

    fn payload_with(&self, seq: u64, packs: bool) -> String {
        let after_load = self.join_due || (self.joining && self.merges_run());
        let (packs, next_pack) = if packs { (self.packs.clone(), self.next_pack) } else { (Vec::new(), 0) };
        serde_json::to_string(&CommitInfo { format: "magpie".into(), schema_version: SCHEMA_VERSION, wal_seq: seq, text_bytes: self.text_bytes, spans: self.spans, next_piece: self.next_piece, after_load, packs, next_pack }).unwrap()
    }

    /// The readers of this store see the last commit of both indexes, with the packs that it names.
    fn show(&self) {
        *self.snap.lock().unwrap() = (self.reader.searcher(), self.treader.searcher(), self.pack_set.clone());
    }

    fn merges_run(&self) -> bool {
        self.span_rule.running().0 + self.trace_rule.running().0 > 0
    }

    /// A commit of the writer thread. `pause`: no write came for the time of the commit timer. A load ends at a pause,
    /// and when little came since the last commit. Its merges wait on until the store is calm (`end_load`), so a `close`
    /// right after the load waits for none of them, or until the next commit, when the writes go on in small parts (and
    /// `join_at`).
    fn commit_now(&mut self, pause: bool) -> Result<u64> {
        if self.holding && !self.bulk.on() {
            self.hold_merges(false);
        }
        let ends = pause || self.bulk.limits.is_some_and(|l| self.uncommitted_held < l.start_bytes);
        let res = self.commit();
        if ends {
            if self.holding {
                self.join_at = Some(Instant::now() + crate::bulk::CALM);
            }
            self.bulk.end();
        }
        // A store that never gets calm joins the groups too: at the first commit some time after the load, or after the
        // open if the load was of the process before.
        if res.is_ok() && !self.holding && !self.bulk.on() && self.join_at.is_some_and(|t| Instant::now() >= t) {
            self.join();
        }
        res
    }

    /// Some time after a load, with everything committed: its threads go, and the merges that waited start. Also after
    /// an open, for a load of the process before: a `close` does not wait for those merges (`CommitInfo::after_load`).
    fn end_load(&mut self) {
        self.hold_merges(false);
        self.bulk.end();
        self.join();
    }

    /// No write came for so many minutes: what the store remembers of its texts goes when other stores need the room, and
    /// after `REST_MINUTES` in any case, then with all that is cached of the traces: their tables (D680), their facts
    /// and the rows of the saved sums (D756). A store that is open and has no traffic holds nothing of the spans it got; the
    /// next commit reads what it needs of a trace from the index, as after an open. With a write that is in no commit
    /// yet only the tables go. False: it has nothing more.
    fn rest(&mut self, minutes: u32) -> bool {
        if let Some(s) = &self.seen {
            s.rest(minutes);
        }
        let last = minutes >= crate::seen::REST_MINUTES;
        if last && !self.dirty {
            // (About 450 bytes a span. The allocator of glibc keeps freed memory; not worth the call for a small store.)
            let much = self.cache.spans >= 10_000;
            self.forget();
            if much {
                crate::bulk::give_back();
            }
        } else if last {
            self.cache.forget_tables(|_, _| true);
        }
        !last
    }

    /// The merges after a load (`CappedMerges::join`), in the background.
    fn join(&mut self) {
        (self.join_due, self.join_at) = (false, None);
        for (index, rule) in [(&mut self.index, &self.span_rule), (&mut self.traces, &self.trace_rule)] {
            for ids in rule.join() {
                drop(index.merge(&ids));
                self.joining = true;
            }
        }
    }

    /// Moves the readers of this store to the segments that the merges after a load made: no commit comes that would
    /// do it, and until then every query reads the many small segments, and their files keep their place on the disk.
    /// Says if a merge still runs.
    fn follow_merges(&self) -> Result<bool> {
        let running = self.merges_run(); // asked first: a merge that ends now is looked at again
        for (index, reader) in [(&self.index, &self.reader), (&self.traces, &self.treader)] {
            let now: HashSet<SegmentId> = index.index().searchable_segment_ids()?.into_iter().collect();
            if now != reader.searcher().segment_readers().iter().map(|s| s.segment_id()).collect() {
                reader.reload_changed()?;
                self.show();
            }
        }
        Ok(running)
    }

    /// A minute of the writer's own timers (`rest`, `dead_text_look`).
    fn minute(&self) -> Duration {
        Duration::from_millis(if self.rest_ms > 0 { self.rest_ms } else { testing::REST_MINUTE_MS.load(Relaxed) })
    }

    /// The writer thread: applies writes in order, commits on the timer and on request.
    fn run(mut self, rx: mpsc::Receiver<Msg>, shared: Arc<Shared>) {
        let fail = |shared: &Shared, e: &Error| {
            shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
        };
        let failed = |shared: &Shared| shared.failed.lock().unwrap().clone().map(|m| refuse(format!("the store's writer failed earlier: {m}")));
        let _panicked = Panicked(shared.clone(), "the writer thread panicked");
        let mut deadline: Option<Instant> = None;
        // The retention timer: when the store opens, then every `RETENTION_PERIOD_MS`.
        let mut next_drop: Option<Instant> = self.opts.retention.map(|_| Instant::now());
        // When the merges start that waited for the end of a load (`Writer::end_load`), of this process or of the one
        // before. And when the readers follow them (`follow_merges`).
        let mut calm: Option<Instant> = None;
        // A store that gets quiet: when it looks if it gives its memory back (`Writer::rest`).
        // (From the start: the replay of the log at the open filled the memory with no `Op` message.)
        let mut rest = Some(Instant::now() + self.minute());
        loop {
            shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // for the reserve (space.rs)
            shared.loading.store(self.bulk.on(), Relaxed);
            shared.joining.store(self.join_due || self.joining, Relaxed);
            if (self.join_due || self.joining) && !self.dirty && calm.is_none() {
                calm = Some(Instant::now() + crate::bulk::CALM);
            }
            // (A commit puts its traces into the cache, also one by hand long after the last write: look again.)
            // Not with a write that is in no commit: `rest` keeps them then, and the store would look every minute for ever.
            if !self.dirty && (!self.cache.traces.is_empty() || !self.rows.is_empty()) {
                rest.get_or_insert_with(|| Instant::now() + self.minute());
            }
            // Looked at before every message too: under steady load the wait below never times out.
            if next_drop.is_some_and(|t| Instant::now() >= t) {
                if shared.failed.lock().unwrap().is_none() {
                    if let Err(e) = self.retention_tick() {
                        fail(&shared, &e);
                    }
                }
                next_drop = Some(Instant::now() + Duration::from_millis(testing::RETENTION_PERIOD_MS.load(Relaxed)));
            }
            if self.packer.look_at.is_some_and(|t| Instant::now() >= t) && shared.failed.lock().unwrap().is_none() {
                self.dead_text_look();
                continue; // a rewrite can have started: the top of the loop
            }
            let look_at = self.packer.look_at.filter(|_| shared.failed.lock().unwrap().is_none());
            let msg = match [deadline, next_drop, calm, rest, look_at].into_iter().flatten().min() {
                Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => break,
                },
            };
            match msg {
                Some(Msg::Op { at, bytes, op, ahead }) => {
                    calm = None; // a commit comes after this write, and it asks the merge rule
                    if shared.failed.lock().unwrap().is_none() {
                        let (part, used) = (Instant::now(), testing::usage(true));
                        let applied = self.apply(op, at, bytes > self.opts.max_queued_bytes);
                        testing::add_time(15, part);
                        testing::add_usage(49, true, used);
                        testing::add_count(29, 1);
                        if let Err(e) = applied {
                            // Gate 6 (F69): the caches of the batch go with the error, not with the store.
                            self.batch_words.done();
                            self.batch_texts.clear();
                            fail(&shared, &e);
                        }
                        self.applied_seq = at.seq;
                    }
                    // Before the bytes leave the queue: the sum of the two (`Front::pending`) never dips.
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed);
                    shared.recount(bytes, 0, ahead);
                    self.last_op = Instant::now();
                    rest = Some(self.last_op + self.minute());
                    self.since.get_or_insert(self.last_op);
                    deadline = self.deadline(deadline);
                    // Commit now if the timer ran out (under steady load the queue is never empty, so the
                    // wait above never times out), or if this much is handed to the index and not committed:
                    // the index queues documents by count, not by bytes, and only a commit drains it. While
                    // the commit runs, the queue fills and `write` waits. That is the memory bound.
                    let due = deadline.is_some_and(|d| Instant::now() >= d);
                    let full = self.commit_due();
                    if self.push_out > 0 && self.batch % self.push_out == 0 {
                        let pending = &self.pending;
                        testing::PUSHED_OUT.fetch_add(self.cache.forget_tables(|id, _| !pending.contains_key(id)), Relaxed);
                    }
                    if (due || full) && shared.failed.lock().unwrap().is_none() {
                        if let Err(e) = self.commit_now(false) {
                            fail(&shared, &e);
                        }
                        deadline = None;
                    }
                }
                // the commit timer (the retention timer is at the top of the loop). Never for a store that failed
                // (D68): after an error in `apply` a part of a batch is in the index, and a commit would hold that
                // part with the number of the whole record: the log file would go, and the rest of the batch with
                // it (test `a_failed_store_does_not_commit_on_the_timer`).
                None if deadline.is_some_and(|d| Instant::now() >= d) && shared.failed.lock().unwrap().is_none() => {
                    let pause = self.opts.commit_interval.is_some_and(|every| self.last_op.elapsed() >= every);
                    if let Err(e) = self.commit_now(pause) {
                        fail(&shared, &e);
                    }
                    deadline = None;
                }
                None if deadline.is_some() && shared.failed.lock().unwrap().is_some() => deadline = None,
                None if calm.is_some_and(|c| Instant::now() >= c) => {
                    calm = None;
                    if shared.failed.lock().unwrap().is_some() {
                        self.bulk.end();
                        (self.holding, self.joining, self.join_due) = (false, false, false);
                    } else if self.join_due {
                        self.end_load();
                    } else {
                        // An error here loses nothing: the next commit moves the readers.
                        self.joining = self.follow_merges().unwrap_or(false);
                    }
                }
                None if rest.is_some_and(|t| Instant::now() >= t) => {
                    let quiet = (self.last_op.elapsed().as_millis() / self.minute().as_millis().max(1)) as u32;
                    rest = self.rest(quiet).then(|| Instant::now() + self.minute());
                }
                None => {}
                Some(Msg::Later(_)) => unreachable!("the thread magpie-ahead makes an Op of it"),
                Some(Msg::Drop { seq, cutoff, ack }) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => self.drop_old(cutoff, seq).inspect_err(|e| fail(&shared, e)),
                    };
                    deadline = None; // it committed what was waiting
                    if let Some(ack) = ack {
                        shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                        let _ = ack.send(res);
                    } else if let (Some(tell), Ok(report)) = (&self.opts.on_retention_drop, &res) {
                        // The retention timer: nobody waits for an answer.
                        if report.spans_dropped > 0 {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (tell.0)(report)));
                        }
                    }
                }
                Some(Msg::Delete { seq, what, ack }) => {
                    let res = match failed(&shared) {
                        Some(e) => (Err(e), seq),
                        None => {
                            // `testing::refuse_deletes`, `testing::fail_deletes`: one of the count, if one is set.
                            let take = |count: &std::sync::atomic::AtomicU64| {
                                let left = count.load(Relaxed);
                                left > 0 && count.compare_exchange(left, left - 1, Relaxed, Relaxed).is_ok()
                            };
                            let hook = match (take(&shared.refuse_deletes), take(&shared.fail_deletes)) {
                                (true, _) => delete::Hook::Refuse,
                                (false, true) => delete::Hook::FailRead,
                                (false, false) => delete::Hook::None,
                            };
                            match self.delete_traces(&what, seq, hook, None) {
                                Ok((delete::Deleted::Done(report), last)) => (Ok(report), last),
                                // The query of the delete was refused (D322): the answer of this call, and no
                                // failure of the store. A commit already holds the number of its record.
                                Ok((delete::Deleted::Refused(why), last)) => (Err(why), last),
                                Err(e) => (Err(e).inspect_err(|e| fail(&shared, e)), seq),
                            }
                        }
                    };
                    deadline = None; // it committed what was waiting
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::Purge { first, clean, ack }) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => self.purge_round(first, &clean).inspect_err(|e| fail(&shared, e)),
                    };
                    if first {
                        deadline = None; // it committed what was waiting
                    }
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::Purged(ack)) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => self.purge_end().inspect_err(|e| fail(&shared, e)),
                    };
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::ReadBack(ack)) => {
                    // Also for a store that has failed: a test reads what is still pending then. A span that
                    // cannot be read back fails the store; a store that keeps no references only says so.
                    let res = match self.back {
                        Some(_) => self.read_pending().inspect_err(|e| fail(&shared, e)),
                        None => Err(refuse("this store keeps no references to its pending spans (it has no pieces and makes none)".into())),
                    };
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::Retention(keep)) => {
                    // As a store that opens with this value: the timer looks at once (the top of the loop), and
                    // the merge rule gets the cutoff of the new value (none: as an open with no retention).
                    self.opts.retention = keep;
                    self.retire_before.store(keep.map_or(i64::MIN, too_old), Relaxed);
                    next_drop = keep.map(|_| Instant::now());
                }
                Some(Msg::PackWatch { ask, ack }) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => Ok(self.pack_watch(ask)),
                    };
                    let _ = ack.send(res);
                }
                Some(Msg::PackPublish { ready, ack }) => {
                    // An error before the first change of the index is an answer: the job failed, the store goes
                    // on. After it, the index writer holds a part of the swap: the writer fails (D68), and the next
                    // open applies the log again and removes the file of the pack.
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => match self.pack_publish(*ready) {
                            Ok(done) => Ok(done),
                            Err((false, e)) => Ok(publish::Outcome::Failed(e.to_string())),
                            Err((true, e)) => {
                                fail(&shared, &e);
                                Err(e)
                            }
                        },
                    };
                    deadline = None;
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    // And `testing::joining`: a swap can start the rewrite of a segment (`pack_publish`, step 8).
                    shared.joining.store(self.join_due || self.joining, Relaxed);
                    let _ = ack.send(res);
                }
                Some(Msg::PackAgain { changes, ack }) => {
                    // As a publish: an error before the index writer changed is an answer, one after it fails the
                    // writer (D68), and the next open removes the files that no commit names.
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None => match self.pack_again(changes) {
                            Ok(done) => Ok(done),
                            Err((false, e)) => Ok(pack_again::Changed::Refused(e.to_string())),
                            Err((true, e)) => {
                                fail(&shared, &e);
                                Err(e)
                            }
                        },
                    };
                    deadline = None;
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::Flush(ack)) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None if self.dirty => self.commit_now(false).inspect_err(|e| fail(&shared, e)),
                        // Nothing new: with a log sink, the files that a commit kept for the sink go when the sink
                        // has their records now (`Wal::tidy`; it does nothing with no sink).
                        None => self.wal.lock().unwrap().tidy().map(|()| self.last_opstamp).inspect_err(|e| fail(&shared, e)),
                    };
                    deadline = None;
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                }
                Some(Msg::Close(ack)) => {
                    let mut res = match failed(&shared) {
                        Some(e) => Err(e),
                        None if self.dirty => self.commit().map(|_| ()),
                        None => Ok(()),
                    };
                    self.bulk.end();
                    if let Err(e) = self.index.wait() {
                        res = res.and(Err(e.into()));
                    }
                    if let Err(e) = self.traces.wait() {
                        res = res.and(Err(e.into()));
                    }
                    shared.indexed.store(self.uncommitted_bytes as u64, Relaxed); // before the caller goes on (the reserve)
                    let _ = ack.send(res);
                    return;
                }
            }
        }
        // The store was dropped without `close`: commit what is there, and wait for the merges as `close` does.
        // Tantivy's drop of an index writer frees the folder's lock at once but lets tasks already queued run: the
        // end of a merge then writes `meta.json` and deletes the merged segments' files while a new store opens the
        // folder. That store read the old `meta.json` and could not open its files (found by the model test, F24).
        if self.dirty && shared.failed.lock().unwrap().is_none() {
            let _ = self.commit();
        }
        self.bulk.end();
        let _ = self.index.wait();
        let _ = self.traces.wait();
    }
}

/// The columns of the eight fields of a span document that are not stored (span.rs `before_pieces`), for one
/// segment: a rebuild copies them from here (`copy_document`).
struct CopyColumns {
    numbers: [(Field, tantivy::columnar::Column<u64>); 4],
    flags: [(Field, tantivy::columnar::Column<bool>); 4],
    /// The column of the test format 15 (`f::X_NEXT`), when the schema and the segment have it.
    next: Option<(Field, tantivy::columnar::Column<u64>)>,
    /// The two columns of a packed span (`f::PK_PACK`, `f::PK_ROW`), when the schema has them: a physical copy of a
    /// packed document stays packed.
    pk: Option<[(Field, tantivy::columnar::Column<u64>); 2]>,
}

/// The fields of a span document that are not stored: `copy_document` takes them from their columns. A new field
/// of a span that is not stored must be put here (or `copy_document` must make it in another way): the test
/// `a_rebuild_copies_every_field_that_is_not_stored` walks the schema and fails until it is.
const COPIED_NUMBERS: [&str; 4] = [f::DOC_TYPE, f::TRACE_NUM, f::DURATION_MS, f::TOTAL_TOKENS];
const COPIED_FLAGS: [&str; 4] = [f::IS_ROOT, f::HAS_ERROR, f::HAS_INPUT, f::HAS_OUTPUT];
/// Columns that only the test format 15 has: copied when the schema has them.
#[cfg(test)]
const COPIED_IF_THERE: [&str; 3] = [f::X_NEXT, f::PK_PACK, f::PK_ROW];

impl CopyColumns {
    fn open(seg: &SegmentReader) -> Result<CopyColumns> {
        let (ff, schema) = (seg.fast_fields(), seg.schema());
        let field = |name: &str| schema.get_field(name).expect("a field of the schema");
        let number = |name: &str| Ok::<_, Error>((field(name), ff.u64(name)?));
        let flag = |name: &str| Ok::<_, Error>((field(name), ff.bool(name)?));
        Ok(CopyColumns {
            numbers: [number(COPIED_NUMBERS[0])?, number(COPIED_NUMBERS[1])?, number(COPIED_NUMBERS[2])?, number(COPIED_NUMBERS[3])?],
            flags: [flag(COPIED_FLAGS[0])?, flag(COPIED_FLAGS[1])?, flag(COPIED_FLAGS[2])?, flag(COPIED_FLAGS[3])?],
            next: match schema.get_field(f::X_NEXT) {
                Ok(field) => ff.column_opt::<u64>(f::X_NEXT)?.map(|column| (field, column)),
                Err(_) => None,
            },
            pk: match (schema.get_field(f::PK_PACK), schema.get_field(f::PK_ROW)) {
                (Ok(pack), Ok(row)) => Some([(pack, crate::packs::column(seg, f::PK_PACK)?), (row, crate::packs::column(seg, f::PK_ROW)?)]),
                _ => None,
            },
        })
    }
}

impl CopyColumns {
    /// The facts of `doc` that are not stored, from their columns: the numbers, the flags, and the column of the test
    /// format.
    fn put_facts(&self, new: &mut TantivyDocument, doc: DocId) {
        for (field, column) in &self.numbers {
            if let Some(n) = column.first(doc) {
                new.add_u64(*field, n);
            }
        }
        for (field, column) in &self.flags {
            if let Some(b) = column.first(doc) {
                new.add_bool(*field, b);
            }
        }
        if let Some((field, column)) = &self.next {
            if let Some(n) = column.first(doc) {
                new.add_u64(*field, n);
            }
        }
    }
}

/// The copy of a committed span document that a rebuild writes (docs/DESIGN-PIECES.md 3.7, step 3): a PHYSICAL
/// copy, with its two texts whole. Returns the document and the bytes of its two texts.
///
/// Each stored value goes into the new document as it is stored and in the stored order: an integer as an integer
/// (the three costs are `u64` nano-dollars), the attributes as the stored object. But for the fields of pieces:
/// the values of `input` and of `output` with their end bytes are put together (`Fields::text`) and added as ONE
/// value, at the place of the first of them; a text that is empty gets no value; every other field of pieces, also
/// the stored ones (`r_in_end`, `r_out_end`, `pv_in`, `pv_out`), is left out: the whole text has the end bytes
/// already. The eight fields that are not stored come from their columns.
///
/// Not through `from_doc`, `Span` and `to_doc`: that way divides a cost by 1e9 and multiplies it again
/// (4300341406454789 nano-dollars came back as 4300341406454790), and it checks a span that was accepted long ago.
fn copy_document(fs: &Fields, stored: &TantivyDocument, columns: &CopyColumns, doc: DocId) -> (TantivyDocument, usize) {
    let (mut new, mut done, mut bytes) = (TantivyDocument::default(), [false; 2], 0);
    for (field, value) in stored.field_values() {
        if let Some(which) = (0..2).find(|&i| field == [fs.input, fs.output][i] || field == fs.r_end[i]) {
            if !std::mem::replace(&mut done[which], true) {
                let text = fs.text(stored, which);
                if !text.is_empty() {
                    bytes += text.len();
                    new.add_text([fs.input, fs.output][which], text);
                }
            }
        } else if !fs.pv.contains(&field) {
            new.add_field_value(field, value);
        }
    }
    columns.put_facts(&mut new, doc);
    for (field, column) in columns.pk.iter().flatten() {
        if let Some(n) = column.first(doc) {
            new.add_u64(*field, n);
        }
    }
    (new, bytes)
}

/// The FACTS of a committed span document, for the document of a packed span (docs/pack-design.md 5.2, step 4): every
/// stored value as it is stored and in the stored order, but no text (`input`, `output`), no stored field of pieces
/// (the end bytes, the stored previews), and of the columns only the facts. The fields of pieces that are not stored
/// (own numbers, ends, recipes, `r_piece`, W, the stitches) are in no stored document, so they are left out by
/// themselves. The caller adds `pk_pack` and `pk_row`. Only the publish of the tests calls it (gate 3).
fn facts_document(fs: &Fields, stored: &TantivyDocument, columns: &CopyColumns, doc: DocId) -> TantivyDocument {
    let mut new = TantivyDocument::default();
    let text = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]];
    for (field, value) in stored.field_values().filter(|(field, _)| !text.contains(field)) {
        new.add_field_value(field, value);
    }
    columns.put_facts(&mut new, doc);
    new
}

/// `Writer::text_bytes`, `Writer::spans`, `Writer::next_piece` and `Writer::join_due` as the last commit of the span
/// index holds them. All 0 and false: a new store.
fn span_sizes(index: &Index) -> (u64, u64, u64, bool) {
    let info = index.load_metas().ok().and_then(|m| m.payload).and_then(|p| serde_json::from_str::<CommitInfo>(&p).ok());
    info.map_or((0, 0, 0, false), |c| (c.text_bytes, c.spans, c.next_piece, c.after_load))
}

/// An index writer that waits for its merges when it goes away, however it goes: the end of the writer thread, a
/// panic of that thread, an error in `open`. Tantivy's own drop of an index writer does not wait: a merge that is
/// still running then ends later, writes `meta.json` and deletes files (F24). After a panic of the writer thread
/// that happened with no wait at all: the store closed, its writer lock was free, a new store opened the folder
/// and committed, and then the old merge put its `meta.json` over the new one (`tests/second_writer.rs`, the case
/// `panic`). Every index writer of a store is made by `new_index_writer` and is one of these.
pub(crate) struct Drained(Option<IndexWriter>);

impl Drained {
    /// Waits for the merges. The writer is gone after this: only as the last thing.
    ///
    /// Tantivy's wait can return early, with merges still running: when an indexing worker failed (a full or
    /// read-only disk), it returns that error before it waits (`index_writer.rs`, `wait_merging_threads`). The
    /// fence of the store is what keeps such a merge from the folder then (`Fence`).
    fn wait(&mut self) -> tantivy::Result<()> {
        self.0.take().map_or(Ok(()), IndexWriter::wait_merging_threads)
    }
}

impl std::ops::Deref for Drained {
    type Target = IndexWriter;
    fn deref(&self) -> &IndexWriter {
        self.0.as_ref().expect("an index writer is used after its wait")
    }
}

impl std::ops::DerefMut for Drained {
    fn deref_mut(&mut self) -> &mut IndexWriter {
        self.0.as_mut().expect("an index writer is used after its wait")
    }
}

impl Drop for Drained {
    fn drop(&mut self) {
        let _ = self.wait();
    }
}

/// `threads` indexing workers with `heap_bytes` between them (as `Index::writer_with_num_threads`), and `merges`
/// merge threads (`Options::merge_threads`).
fn new_index_writer(index: &Index, threads: usize, heap_bytes: usize, merges: usize) -> Result<Drained> {
    // With one thread (D4), spans stay in arrival order, so the spans of a trace written together sit together.
    let threads = threads.max(1);
    let options = tantivy::indexer::IndexWriterOptions::builder()
        .num_worker_threads(threads)
        .memory_budget_per_thread(heap_bytes / threads)
        .num_merge_threads(merges.max(1)) // 0 would be rayon's default: one per CPU
        .build();
    let w: IndexWriter = index.writer_with_options(options)?;
    // Use up one operation number. Tantivy 0.27 gives the first operation of a new writer the SAME number as
    // the last commit (`Stamper::new(committed)` + `fetch_add`). A merge then treats segments whose deletes are
    // "up to date as of that number" as done (`advance_deletes` returns early), so if that first operation is a
    // delete, it is never applied to the merged segment: a replaced span comes back. Found by the crash test
    // (first write after a reopen is a replayed upsert) and, earlier, after a rollback. This delete matches no
    // document; it only takes the number.
    let no_such_type = Term::from_field_u64(index.schema().get_field(crate::span::f::DOC_TYPE)?, u64::MAX);
    w.delete_term(no_such_type);
    Ok(Drained(Some(w)))
}

/// Deletes the files of a commit that did not finish (a crash): segment files that the last commit does not name.
/// Tantivy deletes them only after the next commit, and that commit can need the same name and fail: a delete file
/// is `<segment>.<opstamp>.del`, and after a crash the same opstamps come again (found by `magpie-stress crash`).
/// Call it with the index writer open, so no other writer runs.
///
/// `lock` false: the first call of an open (F98), under the writer lock of the store and before any index
/// writer: without Tantivy's lock, which is a file that must be made, and on a volume with not one block free it
/// cannot be made (seen: the open stopped there, with 11 MB of these files on the volume). No reader needs the lock
/// for these files: no `meta.json` names them, and no merge of this store runs yet.
fn remove_unfinished(index: &Index, dir: &Path, lock: bool) -> Result<()> {
    use tantivy::Directory as _;
    // Readers hold this lock while they open the segments of a meta.json; Tantivy's own clean-up takes it too.
    let _lock = match lock {
        true => Some(index.directory().acquire_lock(&tantivy::directory::META_LOCK).map_err(tantivy::TantivyError::from)?),
        false => None,
    };
    let living = index.load_metas()?.list_segment_files();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        let stem = name.split('.').next().unwrap_or("");
        let segment_file = stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit());
        if segment_file && e.file_type().is_ok_and(|t| t.is_file()) && !living.contains(Path::new(&name)) {
            // Gone already: a store dropped without `close` may still be ending a merge, which deletes its files.
            match fs::remove_file(e.path()) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                r => r?,
            }
        }
    }
    Ok(())
}

/// The write-log number in a commit payload. Refuses another format, and another compatibility number (the door,
/// `door::version_error`).
fn payload_seq(payload: &str, what: &str) -> Result<u64> {
    payload_seq_as(payload, what, SCHEMA_VERSION)
}

/// `payload_seq` for a store of the number `number`: this build's, or the number of an older store that the
/// upgrade in place reads (`door::look_source`, upgrade.rs `Source`).
fn payload_seq_as(payload: &str, what: &str, number: u32) -> Result<u64> {
    let info: CommitInfo = serde_json::from_str(payload).map_err(|_| refuse(format!("{what}: not a magpie store")))?;
    if info.format != "magpie" {
        return Err(refuse(format!("{what}: format {:?}, not a magpie store", info.format)));
    }
    if info.schema_version != number {
        if number == SCHEMA_VERSION {
            return Err(crate::door::version_error(what, info.schema_version.into()));
        }
        return Err(refuse(format!("{what}: format version {}, and the record of the store says format version {number}: the files of the store are of two formats. Nothing was changed.", info.schema_version)));
    }
    Ok(info.wal_seq)
}

/// The write-log number of the commit in a `meta.json`. None: no commit of ours yet (a new index). It reads the
/// file as JSON, not with Tantivy: the door asks it before anything opens an index (door.rs).
pub(crate) fn commit_seq(meta: &[u8], what: &str) -> Result<Option<u64>> {
    commit_seq_as(meta, what, SCHEMA_VERSION)
}

/// `commit_seq` for a store of the number `number` (`payload_seq_as`).
pub(crate) fn commit_seq_as(meta: &[u8], what: &str, number: u32) -> Result<Option<u64>> {
    #[derive(Deserialize)]
    struct Meta {
        payload: Option<String>,
        #[serde(default)]
        segments: Vec<serde::de::IgnoredAny>,
    }
    let m: Meta = serde_json::from_slice(meta).map_err(|e| refuse(format!("{what}: meta.json cannot be read: {e}")))?;
    match m.payload {
        Some(p) => payload_seq_as(&p, what, number).map(Some),
        None if m.segments.is_empty() => Ok(None),
        None => Err(refuse(format!("{what}: a Tantivy index, but not a magpie store"))),
    }
}

/// The packs that a commit payload of the span index names, and the id of the next one (packs.rs).
pub(crate) fn payload_packs(payload: &str, what: &str) -> Result<(Vec<crate::packs::Named>, u64)> {
    let info: CommitInfo = serde_json::from_str(payload).map_err(|_| refuse(format!("{what}: not a magpie store")))?;
    Ok((info.packs, info.next_pack))
}

/// The commit payload `payload` of an older store, with the number of this build: what a relink writes into the
/// `meta.json` of the new generation (upgrade.rs). Every other value stays.
fn payload_as_this_build(payload: &str, what: &str) -> Result<String> {
    let mut info: CommitInfo = serde_json::from_str(payload).map_err(|_| refuse(format!("{what}: not a magpie store")))?;
    if info.format != "magpie" {
        return Err(refuse(format!("{what}: format {:?}, not a magpie store", info.format)));
    }
    info.schema_version = SCHEMA_VERSION;
    Ok(serde_json::to_string(&info).map_err(std::io::Error::other)?)
}

/// The packs that a `meta.json` of the span index names. Read from the same bytes as its segment list
/// (docs/pack-design.md 7.1): the pinned file of a read-only store.
fn named_packs(meta: &[u8], what: &str) -> Result<Vec<crate::packs::Named>> {
    #[derive(Deserialize)]
    struct Meta {
        payload: Option<String>,
    }
    let m: Meta = serde_json::from_slice(meta).map_err(|e| refuse(format!("{what}: meta.json cannot be read: {e}")))?;
    Ok(m.payload.map(|p| payload_packs(&p, what)).transpose()?.map_or(Vec::new(), |(packs, _)| packs))
}

fn check_schema(index: &Index, what: &str) -> Result<()> {
    if serde_json::to_value(index.schema()).ok() != serde_json::to_value(schema()).ok() {
        return Err(refuse(format!("{what}: the schema on disk is not the schema of this build")));
    }
    Ok(())
}

/// Opens one of the two indexes of a store for its writer (`i`: 0 spans, 1 traces). Returns it and the
/// write-log number of its last commit (None: no commit of ours yet).
fn open_index(dir: &Path, opts: &Options, commits: &Arc<Commits>, i: usize, packed: &Arc<PackedCache>) -> Result<(Index, Option<u64>)> {
    let mut index = Index::open(Packed::new(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i), packed))?;
    // The doc store settings are not part of the file format: each doc store file names its decompressor and the
    // places of its blocks. So this writer's options hold for the files it writes, whatever the store had before.
    (index.settings_mut().docstore_compression, index.settings_mut().docstore_blocksize) = doc_store(opts, i);
    let meta = index.load_metas()?;
    let what = dir.display().to_string();
    let seq = match &meta.payload {
        Some(p) => Some(payload_seq(p, &what)?),
        None if meta.segments.is_empty() => None,
        None => return Err(refuse(format!("{what}: a Tantivy index, but not a magpie store"))),
    };
    check_schema(&index, &what)?;
    commits.note(i, &index.directory().atomic_read(Path::new("meta.json")).map_err(tantivy::TantivyError::from)?);
    Ok((index, seq))
}

/// The unpacked blocks of stored spans that a store keeps for its reads, in bytes, for all its segments together (F205).
/// A page of the 50 newest results with previews needs up to about 20 blocks of 1 MiB, and the next page or another
/// filter mostly the same ones. The block used longest ago goes first, but the last one stays, whatever its size; a
/// commit takes away only the blocks of segments that are gone. (Before: 4 blocks for each segment, and none after a
/// commit.)
// ponytail: for each open store; one limit for the process when many open tenants need it
pub(crate) const UNPACKED_BYTES: usize = 32 << 20;
/// The same for the traces index, whose blocks are small (`TRACES_DOC_STORE`).
const TRACES_UNPACKED_BYTES: usize = 8 << 20;

/// The readers of the two indexes. They reload only when the store tells them to.
fn readers(spans: &Index, traces: &Index) -> Result<[IndexReader; 2]> {
    let reader = |index: &Index, bytes: usize| index.reader_builder().reload_policy(ReloadPolicy::Manual).doc_store_blocks(SharedBlocks::new(bytes)).try_into();
    Ok([reader(spans, UNPACKED_BYTES)?, reader(traces, TRACES_UNPACKED_BYTES)?])
}

/// The doc store of the traces index: blocks of 16,384 bytes and zstd level 3, whatever
/// `Options::docstore_block_bytes` and the level in `Options::compression` say. Its documents are read one at a time
/// for lists (a summary holds the previews of its trace): a read must unpack little. Big blocks and a high level
/// pay for the stored spans, where the text is; here they would save a few bytes per trace, make every list slower
/// (FINDINGS F46: 17 to 25 times, for spans) and make every commit pack its summaries harder. Only the kind of
/// compression follows the options: a store opened with LZ4 has LZ4 in both indexes.
const TRACES_DOC_STORE: (i32, usize) = (3, 16_384);

/// Tantivy's doc store settings of one index for these options (`i`: 0 spans, 1 traces).
fn doc_store(opts: &Options, i: usize) -> (Compressor, usize) {
    let (compression, block_bytes) = match (i, opts.compression) {
        (0, c) => (c, opts.docstore_block_bytes),
        (_, Compression::Lz4) => (Compression::Lz4, TRACES_DOC_STORE.1),
        (_, Compression::Zstd(_)) => (Compression::Zstd(TRACES_DOC_STORE.0), TRACES_DOC_STORE.1),
    };
    let compressor = match compression {
        Compression::Lz4 => Compressor::Lz4,
        Compression::Zstd(level) => Compressor::Zstd(ZstdCompressor { compression_level: Some(level) }),
    };
    // A block holds the places of its documents in 32 bits: keep it far below 4 GB.
    (compressor, block_bytes.min(1 << 28))
}

/// Called only when the folder has no index yet (no meta.json).
fn create_index(dir: &Path, opts: &Options, sort_by_trace: bool, commits: &Arc<Commits>, i: usize, packed: &Arc<PackedCache>) -> Result<Index> {
    fs::create_dir_all(dir)?;
    let (docstore_compression, docstore_blocksize) = doc_store(opts, i);
    let settings = IndexSettings {
        docstore_compression,
        docstore_blocksize,
        sort_by_field: sort_by_trace.then(|| IndexSortByField { field: crate::span::f::TRACE_ID.into(), order: Order::Asc }),
        ..IndexSettings::default()
    };
    Ok(Index::builder().schema(schema()).settings(settings).open_or_create(Packed::new(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i), packed))?)
}

/// The files of a commit's segments. A segment's delete file only if it has deletes (Tantivy lists one always).
fn live_files(meta: &IndexMeta) -> Vec<PathBuf> {
    let none: HashSet<PathBuf> = meta.segments.iter().filter(|s| !s.has_deletes()).map(|s| s.relative_path(SegmentComponent::Delete)).collect();
    let mut files: Vec<PathBuf> = meta.list_segment_files().into_iter().filter(|f| !none.contains(f)).collect();
    files.sort();
    files
}

/// One segment of a store (`Store::segments`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentInfo {
    /// `"spans"` or `"traces"`: the index it is in.
    pub index: &'static str,
    pub id: String,
    /// Live documents.
    pub docs: u32,
    pub deleted_docs: u32,
    /// The earliest and the latest start (ms) of its documents, deleted ones included: of the spans in the span
    /// index, of the trace summaries in the traces index. None: it has no such document.
    pub from: Option<i64>,
    pub to: Option<i64>,
}

/// Both indexes at one commit, as `Store::on_commit` gives it.
///
/// It is what a reader needs to open the store as of that commit, and what an uploader copies (docs/S3.md).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitPoint {
    /// The last write-log record that the commit holds. Both `meta.json` carry it.
    pub wal_seq: u64,
    /// Tantivy's `meta.json` of the span index (the store folder), as written.
    pub spans_meta: Vec<u8>,
    /// Tantivy's `meta.json` of the traces index (`traces/`), as written.
    pub traces_meta: Vec<u8>,
}

impl CommitPoint {
    /// The segment files the two `meta.json` name, relative to the store folder (`traces/...` for the second
    /// index). A file never changes once a `meta.json` names it; a new state gets new file names.
    ///
    /// After them: each pack file that the payload of the span index names (`packs/<id>-<generation>-<hex>.pack`,
    /// docs/pack-design.md sections 4 and 10). A pack file never changes either: a pack that is made again is a new
    /// file with a new name. None in a build with no packs.
    pub fn files(&self) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for (meta, sub) in [(&self.spans_meta, Path::new("")), (&self.traces_meta, Path::new(TRACES_DIR))] {
            let ram = RamDirectory::create();
            ram.atomic_write(Path::new("meta.json"), meta)?;
            out.extend(live_files(&Index::open(ram)?.load_metas()?).into_iter().map(|f| sub.join(f)));
        }
        out.extend(self.packs()?.into_iter().map(|(_, _, file)| Path::new(crate::packs::DIR).join(file)));
        Ok(out)
    }

    /// The packs that the commit names: (id, generation, the name of the file in `packs/`), by id. A name is checked
    /// here (`<id>-<generation>-<16 hex digits>.pack`): it comes from a file of the store, and a copy joins it onto
    /// a folder. Empty in a build with no packs.
    pub fn packs(&self) -> Result<Vec<(u64, u32, String)>> {
        let named = match named_packs(&self.spans_meta, "the commit") {
            Ok(named) => named,
            // A copy without its packs, and no word of it: never.
            Err(e) => return Err(e),
        };
        named.iter().try_for_each(|n| n.check())?;
        Ok(named.into_iter().map(|n| (n.id, n.generation, n.file)).collect())
    }
}

type Hook = Box<dyn Fn(&CommitPoint) + Send + Sync>;

/// The last `meta.json` that each index of a writer wrote, the last pair at one commit, and the hook
/// (`Store::on_commit`). Both folders tell it of each `meta.json` they write (`IndexDir::telling`): at a commit,
/// and when a merge changes the segment list (same commit, other files).
#[derive(Default)]
pub(crate) struct Commits(Mutex<CommitsInner>, Fence);

/// The end of a writer store, for its two index folders (`IndexDir`): after `close`, nothing of that store may
/// change a file of the folder any more. A thread of the old store can still run then (a merge after an indexing
/// error: Tantivy's wait for merges returns early there; its drop of an index writer never waits). Every change
/// of a file through `IndexDir` holds the read side while it runs; `close` takes the write side (so it waits for a
/// change that is in work) and sets the flag. `WriterLock` closes the fence before it frees the folder.
#[derive(Default)]
pub(crate) struct Fence(std::sync::RwLock<bool>, std::sync::OnceLock<Arc<Shared>>);

impl Fence {
    /// For one change of a file: an error when the store is gone, or else a guard to hold until the change is done.
    pub(crate) fn enter(&self) -> std::io::Result<std::sync::RwLockReadGuard<'_, bool>> {
        let gone = self.0.read().unwrap_or_else(|e| e.into_inner());
        if *gone {
            testing::FENCED.fetch_add(1, Relaxed);
            return Err(std::io::Error::other("the store that this index writer belonged to is closed: its old threads may not change the folder"));
        }
        Ok(gone)
    }

    fn close(&self) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = true;
    }

    /// A `meta.json` has its new name, and the flush of its folder failed (dir.rs, F230): the fence closes, and the
    /// writer has failed from now on. Also when the save was the end of a merge: its error goes to no caller, and a
    /// purge would say that it went well with the old files still in the folder.
    pub(crate) fn fail(&self, why: &std::io::Error) {
        if let Some(shared) = self.1.get() {
            shared.failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| format!("a save of meta.json may or may not be on the disk: {why}"));
        }
        self.close();
    }
}

impl Commits {
    pub(crate) fn fence(&self) -> &Fence {
        &self.1
    }
}

#[derive(Default)]
struct CommitsInner {
    metas: [Option<(u64, Vec<u8>)>; 2],
    last: Option<CommitPoint>,
    hook: Option<Hook>,
}

impl std::fmt::Debug for Commits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Commits")
    }
}

impl Commits {
    /// Index `i` (0 spans, 1 traces) wrote this `meta.json`. The traces index commits first: the pair is at one
    /// commit again when the spans' `meta.json` of that commit comes.
    pub(crate) fn note(&self, i: usize, meta: &[u8]) {
        let Ok(Some(seq)) = commit_seq(meta, "") else { return }; // a new index: no commit yet
        let mut c = self.0.lock().unwrap();
        c.metas[i] = Some((seq, meta.to_vec()));
        if let [Some((a, spans)), Some((b, traces))] = &c.metas {
            if a == b {
                let point = CommitPoint { wal_seq: *a, spans_meta: spans.clone(), traces_meta: traces.clone() };
                if let Some(h) = &c.hook {
                    h(&point); // under the lock: calls come one at a time, in order
                }
                c.last = Some(point);
            }
        }
    }
}

/// Threads that read the ends of new files at once (`prefetch_tails`).
const PREFETCH_THREADS: usize = 128;

/// Reads the last byte of every file, all at once. A folder that fetches blocks over the network then fetches the
/// last block of each file in parallel. It holds the footers that Tantivy reads when it opens a segment, one file
/// after another: at 100 ms per request, the open took 10.8 s without this and 0.8 s with it (FINDINGS F20).
fn prefetch_tails(files: &[(&Pinned, &PathBuf)]) {
    if files.is_empty() {
        return;
    }
    std::thread::scope(|s| {
        for chunk in files.chunks(files.len().div_ceil(PREFETCH_THREADS)) {
            s.spawn(move || {
                for (dir, f) in chunk {
                    // Best effort: an error comes back when Tantivy reads the file.
                    if let Ok(h) = dir.get_file_handle(f) {
                        let n = h.len();
                        if n > 0 {
                            let _ = h.read_bytes(n - 1..n);
                        }
                    }
                }
            });
        }
    });
}

/// How a read-only store follows the writer's commits. The traces index commits first, so for a moment it can be a
/// commit ahead of the spans: its summaries and saved sums then count spans that the span index does not show yet.
/// So a reload reads the newest `meta.json` of both and uses them only when they name the same write-log record;
/// until then it keeps the pair it has (ANU-27). On S3 the pair comes from one manifest (docs/S3.md).
struct Follow {
    /// Spans, traces.
    dirs: [Pinned; 2],
    indexes: [Index; 2],
    readers: [IndexReader; 2],
    snap: Snapshot,
    /// The two `meta.json` of the snapshot, the files they name, and the token of the last switch before it (switch.rs).
    at: Mutex<([Vec<u8>; 2], [Vec<PathBuf>; 2], switch::Token)>,
    /// Read the end of every new file in parallel before Tantivy opens it (`prefetch_tails`).
    prefetch: bool,
    what: String,
    /// A store on a path: its store folder, and the generation that its record named at the open (None: the files
    /// are in the store folder). A reload reads the record again: after an upgrade in place or its undo the store
    /// is in another folder, and the commit number alone does not say so (docs/DESIGN-UPGRADE.md B4, U6).
    home: Option<Home>,
    /// When a read last asked the record for the generation (ms after `born`): `still_live`.
    asked: AtomicU64,
    born: Instant,
}

/// Where a read-only store on a path reads: its store folder, the generation that its record named at the open (None: the
/// files are in the store folder), and the folders of the two indexes.
struct Home {
    root: PathBuf,
    generation: Option<u64>,
    folders: [IndexDir; 2],
}

/// What a reader of the folder knows about the writer of a store whose two `meta.json` are not a whole commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Writing {
    /// A writer holds the store, or may hold it (not asked yet, or it let go a moment ago): read both again.
    Runs,
    /// No writer runs: only the next one that opens the store changes these two `meta.json`.
    Stopped,
    /// Nobody can say: a store opened on folders (`open_on`, a bucket).
    Unknown,
}

/// Asks, now and then, if a writer runs on a store that is not at a whole commit: for the wait of a backup
/// (backup.rs `snapshot`) and of a read-only open (`Follow::open`). ANU-136, D546.
pub(crate) struct WriterLook<'a> {
    /// The store folder, whose writer lock says it. None: a store opened on folders.
    root: Option<&'a Path>,
    pub started: Instant,
    /// When it asks the lock next. Not at once: the time between the two commits is mostly short.
    ask: Instant,
    /// Both `meta.json` as they were read just before a look that found no writer.
    rest: Option<[Vec<u8>; 2]>,
}

impl<'a> WriterLook<'a> {
    pub(crate) fn new(root: Option<&'a Path>) -> WriterLook<'a> {
        let now = Instant::now();
        WriterLook { root, started: now, ask: now + Duration::from_millis(250), rest: None }
    }

    /// `metas`: both `meta.json`, just read, not a whole commit. `Stopped` is sure: they were the same before and
    /// after a moment in which no writer held the lock, so it is not a writer that ended its commit and closed
    /// between the read and the look.
    pub(crate) fn writer(&mut self, metas: &[Vec<u8>; 2]) -> Result<Writing> {
        let Some(root) = self.root else { return Ok(Writing::Unknown) };
        let same = self.rest.as_ref() == Some(metas);
        if Instant::now() >= self.ask {
            self.ask = Instant::now() + Duration::from_secs(1);
            self.rest = (!writer_runs(root)?).then(|| metas.clone());
        }
        Ok(if same && self.rest.is_some() { Writing::Stopped } else { Writing::Runs })
    }
}

/// How long a read-only open waits for a LIVE writer that is between its two commits (D548), in ms.
pub(crate) const OPEN_WAIT_MS: u64 = 60_000;

/// A read of a read-only store asks the record of the store for its generation at most this often.
const GENERATION_ASK_MS: u64 = 50;

pub(crate) fn read_wait() -> Duration {
    Duration::from_millis(testing::READ_WAIT_MS.load(Relaxed))
}

impl Follow {
    /// The newest `meta.json` of both indexes, and: are they at one commit?
    fn newest(dirs: &[Pinned; 2], what: &str) -> Result<([Vec<u8>; 2], bool)> {
        // Spans first: the traces index commits first, so it is then at the same commit or ahead.
        let spans = dirs[0].newest().map_err(tantivy::TantivyError::from)?;
        let traces = dirs[1].newest().map_err(tantivy::TantivyError::from)?;
        match (commit_seq(&spans, what)?, commit_seq(&traces, what)?) {
            (Some(a), Some(b)) => Ok(([spans, traces], a == b)),
            _ => Err(refuse(format!("{what}: the store has no commit yet"))),
        }
    }

    fn apart(what: &str, waited: Duration, writer: Writing) -> Error {
        let why = match writer {
            Writing::Runs => "the writer of the store runs and is between its two commits (a busy machine): try again",
            Writing::Stopped => "no writer runs: the last one stopped between its two commits. Open the store for writing once (start the server on it): that repairs it",
            Writing::Unknown => "a writer is between its two commits, or stopped there (opening the writer repairs it)",
        };
        refuse(format!("{what}: the two indexes stayed at different commits for {waited:?}: {why}"))
    }

    /// Opens both indexes at the newest commit that both hold. While they are apart it waits for one: there is no
    /// older commit to show. Up to `OPEN_WAIT_MS` for a writer that runs (D548), else up to `read_wait()`: a writer
    /// that stopped there may start again and repair the store. A commit whose files cannot be opened is tried
    /// again for `read_wait()`.
    /// While a switch runs (switch.rs) it waits too, up to `read_wait()`.
    fn open(spans: Packed, traces: Packed, what: String, prefetch: bool, home: Option<Home>) -> Result<Follow> {
        let dirs = [Pinned::new(spans), Pinned::new(traces)];
        let root = home.as_ref().map(|h| h.root.clone());
        let mut look = WriterLook::new(root.as_deref());
        let mut not_opened: Option<Instant> = None;
        let mut indexes: Option<[Index; 2]> = None;
        loop {
            let Some(token) = Self::no_switch(&home)? else {
                if look.started.elapsed() >= read_wait() {
                    return Err(Self::switching(&what));
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let (err, deadline) = match Self::newest(&dirs, &what)? {
                (metas, false) => {
                    // A lock that cannot be asked (a file system with no locks): as a store on folders.
                    let writer = look.writer(&metas).unwrap_or(Writing::Unknown);
                    let wait = if writer == Writing::Runs { Duration::from_millis(testing::OPEN_WAIT_MS.get()) } else { read_wait() };
                    (Self::apart(&what, wait, writer), look.started + wait)
                }
                (metas, true) => {
                    Self::pause(&home);
                    for (d, m) in dirs.iter().zip(&metas) {
                        d.pin(m);
                    }
                    let ix = match &indexes {
                        Some(ix) => ix.clone(),
                        None => {
                            let ix = [Index::open(dirs[0].clone())?, Index::open(dirs[1].clone())?];
                            for i in &ix {
                                check_schema(i, &what)?;
                                tokenizer::register(i);
                            }
                            indexes = Some(ix.clone());
                            ix
                        }
                    };
                    let files = [live_files(&ix[0].load_metas()?), live_files(&ix[1].load_metas()?)];
                    if prefetch {
                        prefetch_tails(&Self::new_files(&dirs, &files, &[vec![], vec![]]));
                    }
                    // The packs of this commit are opened as files before it is shown (docs/pack-design.md 7.1). A file
                    // that is not there is tried again with the newest `meta.json`, as a segment file.
                    let opened = (|| -> Result<([IndexReader; 2], Arc<crate::packs::Set>)> {
                        let readers = readers(&ix[0], &ix[1])?;
                        Ok((readers, crate::packs::Set::open(&dirs[0], &named_packs(&metas[0], &what)?, &crate::packs::Set::none())?))
                    })();
                    match opened {
                        Ok(_) if !Self::still(&home, &token)? => {
                            Self::forget(&dirs, &home)?;
                            (Self::switching(&what), look.started + Duration::from_millis(testing::OPEN_WAIT_MS.get()))
                        }
                        Ok((readers, packs)) => {
                            let snap = Arc::new(Mutex::new((readers[0].searcher(), readers[1].searcher(), packs)));
                            return Ok(Follow { dirs, indexes: ix, readers, snap, at: Mutex::new((metas, files, token)), prefetch, what, home, asked: AtomicU64::new(0), born: Instant::now() });
                        }
                        // A merge of the writer may have deleted a file of this commit already: again.
                        Err(e) => (e, *not_opened.get_or_insert_with(Instant::now) + read_wait()),
                    }
                }
            };
            if Instant::now() >= deadline {
                return Err(err);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Is the store still in the folder that this reader opened? An upgrade in place, or its undo, moves the store
    /// to another generation folder: the reader would go on answering from the old files with no word, and a
    /// commit number of the new generation can equal one of the old. Loud: the caller opens the store again.
    fn same_generation(&self) -> Result<()> {
        let Some(Home { root, generation: opened, .. }) = &self.home else { return Ok(()) };
        let now = crate::door::generation_of(root)?;
        if now != *opened {
            // Every read from here on asks again (`still_live`), also a read right after a `refresh` that failed:
            // with the time of the last ask kept, a read in the next `GENERATION_ASK_MS` answered the generation
            // that is gone (seen in `a_reader_fails_loudly_when_the_generation_changes` after a fast undo).
            self.asked.store(u64::MAX, Relaxed);
            let name = |g: &Option<u64>| g.map_or("the store folder itself".to_string(), crate::door::gen_name);
            return Err(refuse(format!(
                "{}: the store moved to another generation: open it again (this reader opened the files in {}, and the record now names {})",
                self.what,
                name(opened),
                name(&now)
            )));
        }
        Ok(())
    }

    /// A read of the store: the record still names the generation that this reader opened. The watch of
    /// `meta.json` cannot tell: after an upgrade in place (or its undo) that file never changes again, and the
    /// reader would answer the old state for ever, with no error (docs/DESIGN-UPGRADE.md, gate C, must 1). One
    /// small read of the record, at most every `GENERATION_ASK_MS`.
    fn still_live(&self) -> Result<()> {
        if self.home.is_none() {
            return Ok(());
        }
        let now = self.born.elapsed().as_millis() as u64;
        let last = self.asked.load(Relaxed);
        if last != u64::MAX && now < last + GENERATION_ASK_MS {
            return Ok(());
        }
        match self.same_generation() {
            Ok(()) => {
                self.asked.store(now, Relaxed);
                Ok(())
            }
            Err(e) => {
                // Every read asks again until the record names this generation again (an undo).
                self.asked.store(u64::MAX, Relaxed);
                Err(e)
            }
        }
    }

    /// `testing::FOLLOW_PAUSE_MS`.
    fn pause(home: &Option<Home>) {
        match testing::FOLLOW_PAUSE_MS.load(Relaxed) {
            ms if ms > 0 && home.is_some() => std::thread::sleep(Duration::from_millis(ms)),
            _ => {}
        }
    }

    /// The token of the last switch of the folder; None while one runs. A store on folders has none.
    fn no_switch(home: &Option<Home>) -> Result<Option<switch::Token>> {
        home.as_ref().map_or(Ok(Some(None)), |h| switch::before(&h.root))
    }

    /// No file of the folder was replaced since `no_switch` gave this token.
    fn still(home: &Option<Home>, token: &switch::Token) -> Result<bool> {
        home.as_ref().map_or(Ok(true), |h| switch::same(&h.root, token))
    }

    fn switching(what: &str) -> Error {
        refuse(format!(
            "{what}: the files of this store are being replaced by a newer state of its bucket, or that stopped in the middle (the file {UNFINISHED_DOWNLOAD} is there): start the program that does it again to finish it"
        ))
    }

    /// Every later open of a file takes the file that has the name now (`IndexDir::forget`).
    fn forget(dirs: &[Pinned; 2], home: &Option<Home>) -> Result<()> {
        for d in dirs {
            d.inner.forget();
        }
        for f in home.iter().flat_map(|h| &h.folders) {
            f.forget().map_err(tantivy::TantivyError::from)?;
        }
        Ok(())
    }

    /// Files of `files` that `had` does not name.
    fn new_files<'a>(dirs: &'a [Pinned; 2], files: &'a [Vec<PathBuf>; 2], had: &[Vec<PathBuf>; 2]) -> Vec<(&'a Pinned, &'a PathBuf)> {
        (0..2).flat_map(|i| files[i].iter().filter(move |f| had[i].binary_search(f).is_err()).map(move |f| (&dirs[i], f))).collect()
    }

    /// Moves both indexes to the newest commit that both hold. Waits up to `read_wait()` while they are apart; then
    /// fails and keeps the commit it has. The same while another program replaces the files of the folder (switch.rs).
    fn reload(&self) -> Result<()> {
        let mut at = self.at.lock().unwrap(); // one reload at a time: the two folder watches, `refresh`
        self.same_generation()?;
        let deadline = Instant::now() + read_wait();
        loop {
            let err = match Self::no_switch(&self.home)? {
                None => Self::switching(&self.what),
                Some(token) => match Self::newest(&self.dirs, &self.what)? {
                    (_, false) => Self::apart(&self.what, read_wait(), Writing::Unknown),
                    (metas, true) if metas == at.0 && token == at.2 => return Ok(()),
                    (metas, true) => {
                        // The folder was switched since the snapshot that is shown (switch.rs).
                        let switched = token != at.2;
                        if switched {
                            Self::forget(&self.dirs, &self.home)?;
                        }
                        match self.load(&metas, &at.1, switched) {
                            Ok(_) if !Self::still(&self.home, &token)? => Self::switching(&self.what),
                            Ok((files, all)) => {
                                // Only now: until both reloaded, queries keep the old pair and its packs.
                                *self.snap.lock().unwrap() = all;
                                *at = (metas, files, token);
                                return Ok(());
                            }
                            Err(e) => e, // a merge may have deleted a file of this commit already: again
                        }
                    }
                },
            };
            if Instant::now() >= deadline {
                return Err(err);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Opens both indexes at these `meta.json`. Returns the files they name, and the pair for the snapshot.
    ///
    /// `switched`: the files of the folder were replaced since the snapshot before (switch.rs). The other state can be
    /// of another writer that began at the same commit: a segment then has the same id and the same delete number,
    /// and other deletes (D62). So nothing of the packs goes on over a switch: not an open file, and not what the
    /// searches kept of the segments (D-pack-fixw-1).
    fn load(&self, metas: &[Vec<u8>; 2], had: &[Vec<PathBuf>; 2], switched: bool) -> Result<([Vec<PathBuf>; 2], (Searcher, Searcher, Arc<crate::packs::Set>))> {
        Self::pause(&self.home);
        for (d, m) in self.dirs.iter().zip(metas) {
            d.pin(m);
        }
        let files = [live_files(&self.indexes[0].load_metas()?), live_files(&self.indexes[1].load_metas()?)];
        if self.prefetch {
            prefetch_tails(&Self::new_files(&self.dirs, &files, had));
        }
        // The packs that this `meta.json` names, before its searcher is shown: those that the snapshot before had open
        // stay open, a new one is opened.
        let before = if switched { crate::packs::Set::none() } else { self.snap.lock().unwrap().2.clone() };
        let packs = crate::packs::Set::open(&self.dirs[0], &named_packs(&metas[0], &self.what)?, &before)?;
        for r in &self.readers {
            r.reload()?;
        }
        Ok((files, (self.readers[0].searcher(), self.readers[1].searcher(), packs)))
    }

    /// Bytes of the files of the snapshot, from the folders' file lengths (on S3: the sizes in the manifest): of a
    /// packed file its length on disk, not its logical length.
    fn bytes(&self) -> u64 {
        let at = self.at.lock().unwrap();
        let metas: u64 = at.0.iter().map(|m| m.len() as u64).sum();
        metas + (0..2).flat_map(|i| at.1[i].iter().map(move |f| (i, f))).filter_map(|(i, f)| self.dirs[i].inner.stored_len(f).ok()).map(|n| n as u64).sum::<u64>()
    }
}

/// A trace store in one directory. One writer per directory (enforced by a lock file); any number of readers.
pub struct Store {
    /// Spans.
    #[allow(dead_code)]
    index: Index,
    /// Trace summaries and scores.
    #[allow(dead_code)]
    tindex: Index,
    pub(crate) fields: Fields,
    /// None for a read-only store.
    front: Option<Front>,
    /// A writer store: the last commit point and the hook (`on_commit`).
    commits: Option<Arc<Commits>>,
    /// A read-only store: how it follows the writer's commits.
    follow: Option<Arc<Follow>>,
    /// A read-only store on a path: the watches of both `meta.json`, which reload it.
    _watches: Vec<WatchHandle>,
    snap: Snapshot,
    /// Threads for queries that visit many documents in many segments.
    pub(crate) executor: Executor,
    /// None: opened on folders (`open_on`). The store folder (the lock, the record), and the folder of the live
    /// files of the store: the same folder, or the generation that the record names (door.rs `live`).
    path: Option<(PathBuf, PathBuf)>,
    /// `Options::prices`, for `write` and `upsert`.
    prices: Option<Prices>,
    /// `Options::mask`, compiled: for `write`, `upsert` and `write_scores`.
    mask: Option<Mask>,
    /// `Options::pieces` (ANU-72 change 3b-2): which texts are cut, and where (`seen.rs`), with the hasher of
    /// the pieces (keys in memory only, D92). That is done before the writer thread, which plans them.
    seen: Option<Arc<Seen>>,
    /// The store keeps a reference for each pending span (docs/DESIGN-PIECES.md 3.2, 3.8): it has pieces or makes
    /// them, or `testing::READ_BACK` is on. Its log records come with the place of each span, and with
    /// `Durability::None` its spans go to the spool.
    refs: bool,
    /// `testing::READ_BACK`: a write also gives the writer thread its spans, for the check before each commit.
    keep: bool,
    /// `testing::read_back_counts`.
    read_back: Arc<[std::sync::atomic::AtomicU64; 6]>,
    /// The scan search of the store (D151: always on for the spans with a pointer) and the test switch
    /// `testing::SCAN_SEARCH`: a text condition is answered by the scan search for every span with a cut text
    /// (query.rs `build`). The writer's view of the store has the same switch.
    pub(crate) scan: Arc<ScanState>,
    /// `testing::DIRTY` of the thread that opened the store, shared with its writer thread (`testing::dirty`).
    force: Arc<std::sync::atomic::AtomicU64>,
    /// `testing::rebuild_counts`.
    rebuilt: Arc<[std::sync::atomic::AtomicU64; 11]>,
    /// `testing::owner_counts`: the resolver of owners of the reads of the store, of its writer and of its scan.
    pub(crate) owner_counts: crate::owners::Counts,
    /// `testing::piece_counts`: what the pointer writer of the store did.
    planned: Arc<[std::sync::atomic::AtomicU64; 32]>,
    /// `testing::reload_accounts`, `budget_counts`: the accounts of the writer (W, its word cache and its reload
    /// sublimit: gate 6); none for a read-only store.
    accounts: Option<crate::plan::Budget>,
    /// The cache of the unpacked blocks of the packed `.idx` and `.pos` files of both indexes (packed.rs).
    packed: Arc<PackedCache>,
    /// The term files of the traces index, for the lists. None: the folders are not our own (`open_on`).
    pub(crate) term_files: Option<Arc<crate::termfile::TermFiles>>,
    /// The same of the span index, for a list of spans with words (word.rs `few`).
    pub(crate) span_files: Option<Arc<crate::termfile::TermFiles>>,
    /// The word limit of a `contains` or `prefix` of several pieces (`contains::MAX_WORDS`). `u32::MAX` only in the
    /// writer's view, for the time of the search of a delete that the log says ran in its first run (ANU-149).
    pub(crate) word_limit: u32,
    /// The work limit of a search in packs (`Options::pack_scan_bytes`, docs/pack-design.md 8.4). `u64::MAX` only in
    /// the writer's view, for the same search of a delete that ran in its first run.
    pub(crate) pack_scan: u64,
}

/// The scan search of one store (scan.rs, scan_stream.rs): if its test switch is on (`testing::SCAN_SEARCH`), its
/// byte lease (S, gate 6), what it read (`testing::scan_read`), and its lock: one run of texts in work at a time for
/// the store (docs/DESIGN-PIECES.md 6.7, points 5 to 7).
#[derive(Default)]
pub(crate) struct ScanState {
    pub on: AtomicBool,
    /// The byte lease of the streaming scan of this store (scan_stream.rs; gate 6 step 4, D-g6s-5): 64 MiB.
    pub stream: Arc<crate::scan_stream::Workspace>,
    pub read: [std::sync::atomic::AtomicU64; 3],
    /// The scan lock, first come first served: (the next ticket, the ticket whose run is in work).
    turn: Mutex<(u64, u64)>,
    turned: Condvar,
    /// `testing::scan_batch_bytes`: the text bytes after which a run ends (0: `scan_stream::RUN_BYTES`).
    pub batch_bytes: std::sync::atomic::AtomicUsize,
    /// `testing::scan_turns`: [the most runs in work at one time, turns that waited for another run, turns].
    pub turns: [std::sync::atomic::AtomicU64; 3],
    in_work: std::sync::atomic::AtomicU64,
    /// `testing::scan_log`: when Some, the name of the thread of each turn, in the order of the turns.
    pub log: Mutex<Option<Vec<String>>>,
    /// `testing::scan_hold`: the next turn waits here once it has the lock.
    pub hold: Mutex<Option<Arc<testing::Hold>>>,
    /// The reader state of the fast search and its budget (fast.rs; docs/DESIGN-PIECES.md 6.7).
    pub reader: crate::fast::ReaderState,
    /// The walks of the word lists by a `contains` or `prefix` of several pieces (expand.rs, `testing::walks`).
    pub walks: crate::expand::Walks,
    /// The one pass over the lists of a word (word.rs).
    pub words: crate::word::State,
}

impl ScanState {
    fn new() -> Arc<ScanState> {
        Arc::new(ScanState { on: AtomicBool::new(testing::SCAN_SEARCH.get()), ..Default::default() })
    }

    /// Takes the scan lock of the store for ONE run of texts, in the order of the callers (a ticket): a worker that
    /// ends a run takes a new ticket for its next one, at the end of the queue. Waits only while another run is in
    /// work: the holder of the lock is a run, which always ends. The lock goes when the `Turn` is dropped.
    pub(crate) fn turn(&self) -> Turn<'_> {
        let mut t = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        let mine = t.0;
        t.0 += 1;
        if t.1 != mine {
            self.turns[1].fetch_add(1, Relaxed);
        }
        while t.1 != mine {
            t = self.turned.wait(t).unwrap_or_else(|e| e.into_inner());
        }
        drop(t);
        let now = self.in_work.fetch_add(1, Relaxed) + 1;
        self.turns[0].fetch_max(now, Relaxed);
        self.turns[2].fetch_add(1, Relaxed);
        if let Some(log) = self.log.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            log.push(std::thread::current().name().unwrap_or("").to_string());
        }
        let turn = Turn(self);
        let hold = self.hold.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = hold {
            h.wait();
        }
        turn
    }
}

/// One run of the scan search in work: it holds the scan lock of its store until it is dropped.
pub(crate) struct Turn<'a>(&'a ScanState);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.in_work.fetch_sub(1, Relaxed);
        let mut t = self.0.turn.lock().unwrap_or_else(|e| e.into_inner());
        t.1 += 1;
        drop(t);
        self.0.turned.notify_all();
    }
}

/// The caller's side of the writer: the log, the queue to the writer thread, and the thread itself.
struct Front {
    /// Held while a record gets its number and enters the queue, so the queue is in record order.
    wal: Arc<Mutex<Wal>>,
    tx: Queue,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The thread next to the caller of a load, from its first large write on (ahead.rs). `tx` then leads to it.
    ahead: Mutex<Option<JoinHandle<()>>>,
    /// The calls of `Store::add` that run now.
    adding: std::sync::atomic::AtomicUsize,
    durability: Durability,
    max_queued_bytes: usize,
    /// The reserve of free space of this store (`Options::min_free_bytes`).
    space: Arc<crate::space::Space>,
    /// The build store of an upgrade (`open_in` with a commit number): see `Store::room`.
    build: bool,
    /// The queue of the log sink and its thread (`Options::log_sink`, sink.rs). None: no sink.
    sink: Option<Arc<crate::sink::Queue>>,
    sink_thread: Mutex<Option<JoinHandle<()>>>,
    /// The pack jobs of the store (store/pack_job.rs), their thread (`Options::pack_after`), and the writer's counts.
    pack: Arc<pack_job::Ctx>,
    pack_thread: Mutex<Option<JoinHandle<()>>>,
    pack_swaps: Arc<[AtomicU64; 5]>,
    /// The last field: freed after everything above (`Store::stop` has joined the writer thread and the thread of
    /// the sink before).
    _lock: WriterLock,
}

/// `LogSink::start` on the thread of the caller of `Store::open`: a panic of it is an error of the open (the caller's
/// thread must not unwind through the open with a half-made store).
fn sink_start(sink: &dyn crate::LogSink) -> std::io::Result<crate::SinkHolds> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.start())).unwrap_or_else(|_| Err(std::io::Error::other("it panicked")))
}

/// Room that a caller reserved for its record in the queue of the log sink (`Options::max_sink_bytes`), given back
/// when this goes: after the append (the record then counts in the queue) or on any return before it.
struct SinkRoom<'a>(Option<(&'a crate::sink::Queue, usize)>);

impl Drop for SinkRoom<'_> {
    fn drop(&mut self) {
        if let Some((q, n)) = self.0 {
            q.release(n);
        }
    }
}

/// The callers' end of the queue to the writer thread, or to the thread before it (ahead.rs). The thread ends when this is
/// empty and the queue is too, so the thread itself holds only this, never a sender of its own.
type Queue = Arc<Mutex<Option<mpsc::Sender<Msg>>>>;

impl Front {
    /// Room in the queue of the log sink for this record: waits at `Options::max_sink_bytes`. No lock may be held.
    fn sink_room(&self, record: &Option<Record>) -> Result<SinkRoom<'_>> {
        match (&self.sink, record) {
            (Some(q), Some(r)) => {
                let n = r.bytes.len();
                q.reserve(n)?;
                Ok(SinkRoom(Some((q, n))))
            }
            _ => Ok(SinkRoom(None)),
        }
    }

    /// The one wait point of the log sink: returns when the sink has record `seq` (no sink: at once). Every write
    /// call that succeeds passes here after its record is in the log (and, for the deletes and the drop, committed).
    fn kept(&self, seq: u64) -> Result<()> {
        match &self.sink {
            Some(q) => q.wait_kept(seq),
            None => Ok(()),
        }
    }

    /// The bytes of this store that still need room on the volume (`pending`).
    fn pending(&self) -> u64 {
        pending(&self.shared)
    }

    /// Appends a record (or takes a number) for a caller that holds the lock of the log.
    ///
    /// The second look at the failed state of the store, under that lock: a caller that passed its first look
    /// while the append of another caller failed must not append after the part of a record that is in the file
    /// now, and must not be answered with success. And an append that fails here fails the store while the lock is
    /// still held: set after the lock is free, a caller could get the lock in between. (Before, an append that
    /// failed left the store open, and the next record went into the file after the cut one: at the next open the
    /// cut record ended its file, and that accepted write was gone. Test
    /// `inflight_submit_after_partial_append_is_refused`.)
    fn append(&self, wal: &mut Wal, record: Option<Record>) -> Result<Appended> {
        if let Some(m) = self.shared.failed.lock().unwrap().clone() {
            return Err(refuse(format!("the store's writer failed earlier: {m}")));
        }
        wal.append(record).inspect_err(|e| {
            self.shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
        })
    }
}

pub(crate) fn refuse(msg: String) -> Error {
    Error::Io(std::io::Error::other(msg))
}

/// The file of `WriterLock`, in the store folder.
const WRITER_LOCK: &str = ".magpie-writer.lock";

/// In a folder while a download of a store from a bucket into it has not finished (`magpie-s3`: its writer makes
/// the file before the first byte and removes it when the folder is whole). Such a folder is not a store yet: no
/// open, of a writer or read-only. A plain writer once opened one, committed and closed; the download was then run
/// again, as it may be for a folder with this file, and put the store of the bucket over that commit.
pub const UNFINISHED_DOWNLOAD: &str = "s3-restoring";

/// One writer for a store folder, across processes and inside one: a lock of the operating system on a file in
/// the folder. A writer `open` takes it BEFORE it reads or changes anything in the folder, and the store holds it
/// until its writer thread has ended. The system frees it when the process ends, however it ends.
///
/// The two writer locks of Tantivy are not enough: an open has work to do before it can ask for them (it makes
/// the indexes of a new store, it reads the commit numbers, it opens the write log). A second writer that was
/// refused only there had already changed files of the live store, or went on with numbers that were old by the
/// time it got the locks (`tests/second_writer.rs`: four ways to lose an accepted write).
pub(crate) struct WriterLock {
    /// The fence of the store that holds this lock (none for a lock that is held without a store). Closed in
    /// `drop`, before the lock below is freed and the folder is free.
    fence: Option<Arc<Commits>>,
    /// Only with the test switch of the generation layout (`testing::GEN_LAYOUT`): the store folder, whose old
    /// store (the decoy) is compared with its source when the store closes.
    decoy: Option<PathBuf>,
    /// None: the caller of `Store::open_in` holds the lock of the store folder (`of_the_caller`).
    #[allow(dead_code)]
    file: Option<FileLock>,
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        if let Some(c) = &self.fence {
            c.fence().close();
        }
        // Under the lock still: no other writer changes the folder while it is compared.
        if let Some(root) = &self.decoy {
            testing::check_decoy(root);
        }
    }
}

impl WriterLock {
    /// For a store that is opened inside a call that holds the writer lock of its store folder already
    /// (`Store::open_in`): the fence of the store, and no lock of its own.
    fn of_the_caller() -> WriterLock {
        WriterLock { fence: None, decoy: None, file: None }
    }

    pub(crate) fn acquire(dir: &Path) -> Result<WriterLock> {
        fs::create_dir_all(dir)?;
        // A leading dot: Tantivy never lists or deletes such a file. It holds nothing. Opened to read and write:
        // a lock on a file that is open only to append is not given on every system.
        let file = fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dir.join(WRITER_LOCK))?;
        let until = Instant::now() + LOOK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(WriterLock { fence: None, decoy: None, file: Some(FileLock::held(file)) }),
                Err(fs::TryLockError::WouldBlock) => {}
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
            // A writer holds it, or only a look at it (`writer_runs`), which takes it shared for a moment and must not
            // stop a writer. The system gives a shared lock next to a look and never next to a writer: that tells
            // the two apart. A look is over at once: try again.
            match file.try_lock_shared() {
                Ok(()) if Instant::now() < until => file.unlock()?,
                Ok(()) | Err(fs::TryLockError::WouldBlock) => {
                    return Err(refuse(format!("{}: another writer has this store open (one store = one writer process)", dir.display())))
                }
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// How long a writer tries again while only looks (`writer_runs`) hold the writer lock. A look holds it for a moment;
/// this is for one whose process was stopped in that moment.
const LOOK_WAIT: Duration = Duration::from_secs(2);

/// Does a writer hold the writer lock of the store in `dir` now (in this process or another)? Makes no file: a folder
/// with no lock file has had no writer. It never waits and never disturbs a writer: the lock of a running one is
/// refused at once, and a free lock is taken shared for a moment, which a writer that starts then waits out
/// (`WriterLock::acquire`).
pub(crate) fn writer_runs(dir: &Path) -> Result<bool> {
    let file = match fs::File::open(dir.join(WRITER_LOCK)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            drop(FileLock::held(file));
            Ok(false)
        }
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// A lock of the operating system on a file (`flock`) that this process holds, freed by an unlock when this value
/// goes, not only by the close of the file: the writer lock of a store, and Tantivy's locks in its index folders
/// (`dir.rs` `IndexDir::acquire_lock`).
///
/// Why: a child process has a copy of every open file of its parent, from its start to its `exec` (a `Command` that
/// another thread starts), or to its end (a fork with no `exec`: Python's `multiprocessing`), and such a lock stays
/// while any copy of its file is open. A store that closed and opened again in that moment was refused: "another
/// writer has this store open" (CI of aa0bf27a, magpie-server `tests/auth.rs`, while another test ran `openssl`). An
/// unlock frees the lock for every copy.
///
/// Never in a forked child (`pid`): its copy of this value is not the lock of the child, and an unlock there would
/// free the lock of the parent's store that is still open.
pub(crate) struct FileLock {
    file: fs::File,
    pid: u32,
}

impl FileLock {
    /// `file`, whose lock this process has just taken.
    pub(crate) fn held(file: fs::File) -> FileLock {
        FileLock { file, pid: std::process::id() }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        if std::process::id() == self.pid {
            let _ = self.file.unlock(); // an error: the close of the file just after frees it as before
        }
    }
}

/// The CPUs of this machine (4 when the system does not say).
fn cpus() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// The threads of the search pool of the process: one for each CPU, at most 8. The server counts them for its
/// thread limit (`internals::search_threads`, `crates/server/src/threads.rs`): the one copy of the rule.
pub(crate) fn search_threads() -> usize {
    cpus().min(8)
}

/// The search pool of the process, for queries that visit many documents in many segments: ONE for all its stores
/// (ANU-51), made at the first open of a store and kept until the process ends. Each open store had a pool of its
/// own before: 8 threads per store, 800 for 100 tenant stores, nearly all of them waiting. A pool that could not
/// be made (no thread from the system) is not kept: the open fails, and the next open tries again.
/// The pool is kept with the id of the process that made it. A child forked with no `exec` (Python's
/// `multiprocessing`, gunicorn with preload) has a copy of this static but none of the pool's threads: a query there
/// waited for ever. So a pool of another process is not used: the child makes its own, and forgets the copy (a drop
/// would signal threads that are not in this process).
static SEARCH_POOL: Mutex<Option<(u32, Executor)>> = Mutex::new(None);

fn search_executor() -> Result<Executor> {
    let mut pool = SEARCH_POOL.lock().unwrap_or_else(|e| e.into_inner());
    let me = std::process::id();
    match pool.take() {
        Some((pid, p)) if pid == me => {
            *pool = Some((pid, p.clone()));
            return Ok(p);
        }
        Some((_, of_the_parent)) => std::mem::forget(of_the_parent),
        None => {}
    }
    let p = Executor::multi_thread(search_threads(), "magpie-search-")?;
    *pool = Some((me, p.clone()));
    Ok(p)
}

/// Does the search pool of this process run (its threads are there)? A pool of the parent of a forked child is not.
pub(crate) fn search_pool_running() -> bool {
    SEARCH_POOL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(pid, _)| *pid == std::process::id())
}

/// `Options::merge_threads` counts at most this many.
const MAX_MERGE_THREADS: usize = 64;

/// The merge threads of the span index with no `Options::merge_threads` (ANU-91): a quarter of the CPUs, at least 4
/// (Tantivy's default, the count of every store before) and at most 16. On the 32 CPUs of the 1 B run (F106) the 4 of
/// before were 41 to 100% busy while the machine was two-thirds idle.
pub(crate) fn default_merge_threads() -> usize {
    (cpus() / 4).clamp(4, 16)
}

/// The merge threads of (the span index, the traces index) of a store with these options.
pub(crate) fn merge_threads(opts: &Options) -> (usize, usize) {
    let spans = opts.merge_threads.unwrap_or_else(default_merge_threads).clamp(1, MAX_MERGE_THREADS);
    (spans, (spans / 2).max(1))
}

/// The threads that one open writer store holds for as long as it is open, with these options: its writer thread,
/// and for each of its two indexes the indexing workers (`indexing_threads`; 1 for the traces index), a segment
/// updater and the merge threads (`merge_threads`). Not in it: the search pool, which all stores of the process
/// share (`search_threads`), the threads that live only while a segment is written or a commit runs, and those that a load
/// with pieces starts for one write (`WORD_THREADS` less one for the words, and one for the cuts). With a log
/// sink (`Options::log_sink`) one more: the thread that calls the sink. A store with pieces has one more from its first load
/// on, until it closes: `magpie-ahead` (store/ahead.rs).
/// With `Options::pack_after` one more: `magpie-pack`, the thread of the pack jobs (none with the option off).
/// `crates/server/tests/threads.rs` measures it.
pub(crate) fn store_threads(opts: &Options) -> usize {
    let (merges, trace_merges) = merge_threads(opts);
    1 + (opts.indexing_threads.max(1) + 1 + merges) + (1 + 1 + trace_merges) + usize::from(opts.log_sink.is_some()) + usize::from(opts.pack_after.is_some())
}

impl Store {
    pub fn open(path: impl AsRef<Path>, opts: Options) -> Result<Store> {
        Store::open_how(path.as_ref(), opts, true)
    }

    /// The repair of a store, and nothing more (`internals::repair`, F98): a commit that stopped between its two
    /// commits is taken back (or, for a drop or a delete, finished), as every open for writing does first; the
    /// write log is NOT applied again, and it stays as it is for the next open. The store is then at one whole
    /// commit, so it opens read-only. For the owner of a store whose open for writing failed for room: the try
    /// itself can stop between the two commits of the commit of its replay, and a store between its two commits
    /// does not open read-only. The repair writes little (one commit of the traces index). Ok also when there is
    /// nothing to repair, and for a folder with no store.
    pub(crate) fn repair_only(path: &Path, opts: &Options) -> Result<()> {
        if !crate::door::live(path)?.join("meta.json").exists() {
            return Ok(());
        }
        // No timer may write: not the retention (a drop is a record and a commit), not the commit timer.
        // And no log sink: this store appends nothing, and its next record number is not the one of the next open.
        let opts = Options { read_only: false, retention: None, on_retention_drop: None, commit_interval: None, log_sink: None, ..opts.clone() };
        // The store is dropped at once: nothing is dirty, so its end commits nothing (`Writer::run`), and no caller
        // ever has it. (A write to it would get a number after the records of the log that were not applied.)
        Store::open_how(path, opts, false).map(drop)
    }

    /// `apply_log` false: `repair_only`.
    fn open_how(root: &Path, opts: Options, apply_log: bool) -> Result<Store> {
        // `root`: the store folder (the lock, the record). `path`, below: the folder of the live files of the store,
        // which the door gives: `root` itself, or the generation that the record names (docs/DESIGN-UPGRADE.md B3).
        // Every file name of a store is joined onto `path`, never onto `root`.
        let root = root.to_path_buf();
        crate::json::check_build()?;
        // First: a wrong rule stops the open before anything is made on disk.
        let mask = opts.mask.as_ref().map(Mask::new).transpose()?;
        // A log sink needs a log: with `Durability::None` scores, deletes and drops make no record but take a number,
        // and spans make none (or one of the spool), so the copy would have gaps. Refused before anything is made.
        if opts.pack_after == Some(Duration::ZERO) {
            return Err(Error::InvalidQuery("the tight pack: the age of the runs to pack (Options::pack_after) must be more than 0; leave it out to make no pack".into()));
        }
        if opts.log_sink.is_some() && !opts.read_only && opts.durability == Durability::None {
            return Err(Error::InvalidQuery(format!("{}: a log sink (Options::log_sink) needs a write log: Durability::None has none", root.display())));
        }
        if opts.read_only {
            // The door first (door.rs): the mark of a download, the record, both payloads, the names of the log.
            let crate::door::Look::Store { live: path } = switch::look(&root)? else {
                return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
            };
            let tpath = path.join(TRACES_DIR);
            // The mark of a damaged write log (wal.rs): a read-only open reads it and refuses. It changes nothing.
            crate::wal::refuse_damaged(&path)?;
            if !path.join("meta.json").exists() {
                return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", root.display()))));
            }
            if !tpath.join("meta.json").exists() {
                return Err(refuse(format!("{}: the traces index is missing", root.display())));
            }
            let dir = |p: &Path| -> Result<IndexDir> { Ok(IndexDir::open(p).map_err(tantivy::TantivyError::from)?) };
            let folders = [dir(&path)?, dir(&tpath)?];
            return Store::read_only(Box::new(folders[0].clone()), Box::new(folders[1].clone()), Some((root, path, folders)), pack_scan_of(&opts));
        }
        // A generation folder is not a store folder (U10): asked before the lock, which makes a file.
        crate::door::not_a_generation(&root)?;
        // One writer, before this open reads or changes anything in the folder. (The lock file is the one thing
        // that an open may make before the door: it is empty.)
        let mut lock = WriterLock::acquire(&root)?;
        // The door (door.rs, docs/DESIGN-UPGRADE.md A3), under the lock (a download holds the lock while it runs):
        // the mark of a download that did not finish, the record, both payloads, the names in `wal/`. A store of
        // another number, or a folder with files and no record, is refused here, before anything below changes a
        // byte. (The spool was once emptied before the payloads were read: a refused store lost its spool.)
        let look = match crate::door::look(&root, false) {
            // An older store, and the caller asked for the upgrade at the open (`Upgrade::Auto`): the upgrade (it
            // takes the writer lock itself), with no old copy kept, then this open again.
            Err(Error::NeedsUpgrade { .. }) if opts.upgrade == Upgrade::Auto => {
                drop(lock);
                upgrade::rebuild(&root, &opts, false, false, &upgrade::UpgradeProgress::new())?;
                return Store::open_how(&root, opts, apply_log);
            }
            look => look?,
        };
        let path = match look {
            crate::door::Look::Store { live } => {
                // The mark of a damaged write log (wal.rs, docs/DESIGN-PIECES.md 3.8): looked for after the writer
                // lock, and before anything reads or changes the log. (`Wal::open` looks again.)
                crate::wal::refuse_damaged(&live)?;
                // The spool of the store that had the folder before: empty, or this open fails, before it makes or
                // changes anything else in the folder (wal.rs `empty_spool`).
                crate::wal::empty_spool(&live)?;
                // What an upgrade that did not finish left (B3): after the door and the two refusals above, so an
                // open that is refused changes nothing.
                crate::upgrade::remove_leftovers(&root, &live)?;
                // The old files of an upgrade at an open (`Upgrade::Auto`), when a stop left them: they go now.
                upgrade::finish_auto(&root, &live)?;
                live
            }
            // A new store: its record first, then its indexes. A stop between the two leaves a folder with the
            // record only, which the next writer makes into the store.
            crate::door::Look::Empty => {
                crate::wal::refuse_damaged(&root)?;
                crate::wal::empty_spool(&root)?;
                if testing::gen_layout() != 0 {
                    testing::new_store_in_a_generation(&root)?
                } else {
                    crate::door::write_record(&root)?;
                    root.clone()
                }
            }
        };
        // The test switch of the generation layout: the old store in the store folder must stay as it is.
        if testing::gen_layout() == 1 && path != root {
            lock.decoy = Some(testing::decoy(&root)?);
        }
        Store::open_live(root, path, lock, mask, opts, apply_log, None, None)
    }

    /// The ONE other way to a writer store, for the upgrade in place (upgrade.rs, docs/DESIGN-UPGRADE.md B4): a
    /// store whose live files are in `live`, a generation folder of the store folder `root` that the record does
    /// NOT name yet. The caller holds the writer lock of `root` for as long as the store lives (a second
    /// `WriterLock::acquire` in one process is refused, and a lock file or a record in a generation folder would
    /// make it a store folder: U10). No look at the record, no leftover rule, no record written. The rest of the
    /// door is asked on `live` (both payloads, the names in `wal/`), then the damaged mark and the spool, as in
    /// every open. `commit_as`: every commit of this store holds this write-log number (the build store of a
    /// rebuild: the commit number of its source). None: the numbers of its own log (the open that applies a tail).
    pub(crate) fn open_in(root: &Path, live: &Path, opts: Options, commit_as: Option<u64>) -> Result<Store> {
        crate::json::check_build()?;
        if opts.read_only {
            return Err(refuse("open_in is for a writer".into()));
        }
        let mask = opts.mask.as_ref().map(Mask::new).transpose()?;
        crate::door::look_live(live)?;
        crate::wal::refuse_damaged(live)?;
        crate::wal::empty_spool(live)?;
        Store::open_live(root.to_path_buf(), live.to_path_buf(), WriterLock::of_the_caller(), mask, opts, true, commit_as, None)
    }

    /// `open_in` for the build store of an upgrade whose source has packs (store/upgrade.rs; docs/pack-design.md
    /// section 10): a NEW store that names `carry` (the packs, the id of the next one) from its first commit on.
    /// Their files are in `live/packs/` already (a hard link or a copy of each), and the open keeps them.
    pub(crate) fn open_carrying(root: &Path, live: &Path, opts: Options, commit_as: Option<u64>, carry: (Vec<crate::packs::Named>, u64)) -> Result<Store> {
        crate::json::check_build()?;
        if opts.read_only {
            return Err(refuse("open_carrying is for a writer".into()));
        }
        let mask = opts.mask.as_ref().map(Mask::new).transpose()?;
        crate::door::look_live(live)?;
        crate::wal::refuse_damaged(live)?;
        crate::wal::empty_spool(live)?;
        Store::open_live(root.to_path_buf(), live.to_path_buf(), WriterLock::of_the_caller(), mask, opts, true, commit_as, Some(carry))
    }

    /// The open of a writer after the door: `root` is the store folder, `path` the folder of its live files, and
    /// `lock` the writer lock of `root` (or the word that the caller holds it).
    #[allow(clippy::too_many_arguments)]
    fn open_live(root: PathBuf, path: PathBuf, mut lock: WriterLock, mask: Option<Mask>, opts: Options, apply_log: bool, commit_as: Option<u64>, carry: Option<(Vec<crate::packs::Named>, u64)>) -> Result<Store> {
        let tpath = path.join(TRACES_DIR);
        let cut = opts.pieces;
        // The hasher of the pieces of this open (D92: its keys are in memory only) and what its texts have in common: for
        // the writes and the replay of the log.
        let seen = cut.then(|| Arc::new(Seen::default()));
        let scan = ScanState::new();
        let commits = Arc::new(Commits::default());
        // From here on, however this open or this store ends: the fence is closed before the folder is free.
        lock.fence = Some(commits.clone());
        // The unpacked blocks of the packed `.idx` and `.pos` files of both indexes (packed.rs, D-s2-4).
        let packed = PackedCache::new(crate::packed::CACHE_BYTES);
        // Write-log number of the last commit of each index. None: no commit of ours yet (a new store, or a crash
        // between creating it and the first commit).
        let (index, span_seq) = if path.join("meta.json").exists() {
            open_index(&path, &opts, &commits, 0, &packed)?
        } else {
            (create_index(&path, &opts, opts.cluster_by_trace, &commits, 0, &packed)?, None)
        };
        let (tindex, trace_seq) = if tpath.join("meta.json").exists() {
            open_index(&tpath, &opts, &commits, 1, &packed)?
        } else if span_seq.is_none() {
            (create_index(&tpath, &opts, false, &commits, 1, &packed)?, None)
        } else {
            return Err(refuse(format!("{}: the traces index is missing", root.display())));
        };
        let fresh = span_seq.is_none();
        // The segment files that no commit names (a commit or a merge that did not end) go FIRST, before this open
        // writes anything: on a full disk they are the room for the rest of the open (F98: 11 MB of them on a
        // volume of 40 MB, and the open stopped for room before it came to them). Again below, with the index
        // writers open, as it was.
        remove_unfinished(&tindex, &tpath, false)?;
        remove_unfinished(&index, &path, false)?;
        // A new store starts at 0, or at the number that its commits hold (`commit_as`).
        let (span_seq, trace_seq) = (span_seq.unwrap_or(commit_as.unwrap_or(0)), trace_seq.unwrap_or(commit_as.unwrap_or(0)));
        // The traces index commits first, so it is never behind.
        if trace_seq < span_seq {
            return Err(refuse(format!("{}: the traces index is behind the spans (commit {trace_seq} < {span_seq})", root.display())));
        }
        for i in [&index, &tindex] {
            tokenizer::register(i);
        }
        let fields = Fields::new(&index.schema())?;
        let [reader, treader] = readers(&index, &tindex)?;
        // The packs that the last commit of the span index names, open as files: a lost one stops the open.
        let (packs, next_pack) = match index.load_metas()?.payload {
            Some(p) => payload_packs(&p, &path.display().to_string())?,
            None => (Vec::new(), 0),
        };
        // The build store of an upgrade: the packs that it carries (`open_carrying`). Only a store that names none.
        let carrying = carry.is_some();
        let (packs, next_pack) = match carry {
            Some(carry) if packs.is_empty() && next_pack == 0 && fields.pk.is_some() => carry,
            Some(_) => return Err(refuse(format!("{}: packs can be carried only into a new store of a format with packs", path.display()))),
            None => (packs, next_pack),
        };
        let pack_dir = IndexDir::open(&path).map_err(tantivy::TantivyError::from)?;
        let pack_set = crate::packs::Set::open(&pack_dir, &packs, &crate::packs::Set::none())?;
        let snap: Snapshot = Arc::new(Mutex::new((reader.searcher(), treader.searcher(), pack_set.clone())));
        let executor = search_executor()?;
        testing::hold(1);
        let read_back: Arc<[std::sync::atomic::AtomicU64; 6]> = Arc::default();
        let rebuilt: Arc<[std::sync::atomic::AtomicU64; 11]> = Arc::default();
        let owner_counts = crate::owners::counts();
        let planned: Arc<[std::sync::atomic::AtomicU64; 32]> = Arc::default();
        // Gate 6: the accounts of the writer, made on the thread that opens the store (the test hooks of
        // `piece_memory` are of the thread).
        let reload = match testing::LOAD_LIMITS.get()[1] {
            0 => crate::plan::budget::RELOAD_BYTES,
            n => usize::try_from(n).unwrap_or(usize::MAX),
        };
        let accounts = match testing::WRITER_BYTES.get() {
            0 => crate::plan::Budget::new(reload),
            w => crate::plan::Budget::of(w, reload),
        };
        let force = Arc::new(std::sync::atomic::AtomicU64::new(testing::DIRTY.get()));
        let (refs, check);
        let front = {
            // The writer locks FIRST. `Wal::open` deletes log files that the last commit covers and starts a new one:
            // a second writer on a live store must be refused before it gets there. It once opened the log with
            // the commit number it had read a moment before, saw a gap, and deleted the log file of the live store.
            let (merges, trace_merges) = merge_threads(&opts);
            let traces = new_index_writer(&tindex, 1, TRACES_HEAP_BYTES, trace_merges)?;
            let spans = new_index_writer(&index, opts.indexing_threads, opts.writer_heap_bytes, merges)?;
            let (text_bytes, spans_sized, next_piece, join_due) = span_sizes(&index);
            // A store that has pieces or makes them keeps a reference for each pending span: its log records come
            // with the place of each span, and with no log its spans go to a spool. A store with no piece runs
            // as it always did: no reference, no spool (docs/DESIGN-PIECES.md 3.2, 3.8, 9).
            // (And a store whose test hook marks hours dirty: its rebuilds read the pending spans back.)
            check = testing::READ_BACK.get();
            let next_piece = next_piece.max(testing::NEXT_PIECE.get());
            refs = cut || next_piece > 0 || check || testing::DIRTY.get() != 0;
            // The log sink (sink.rs) says what it holds before the log is read: `Wal::open` refuses a copy ahead of
            // the log, or one with a gap, before it changes anything. A panic of `start` is an error of the open.
            let holds = match &opts.log_sink {
                Some(s) if apply_log => Some(sink_start(s.as_ref()).map_err(|e| refuse(format!("{}: the log sink cannot tell what it holds (LogSink::start), and the open is refused: {e}", path.display())))?),
                _ => None,
            };
            if apply_log {
                // An undo of an upgrade that lost writes (gate C of ANU-118): a copy that holds them is refused.
                upgrade::sink_after_undo(&root, &path, holds, opts.strict_log, true)?;
            }
            let (wal, replay) = Wal::open(&path, span_seq, opts.durability == Durability::Disk, refs, refs && opts.durability == Durability::None, opts.strict_log, holds)?;
            let sink_from = wal.sink_from();
            let back = refs.then(|| wal.read_back());
            let wal = Arc::new(Mutex::new(wal));
            let tx: Queue = Arc::new(Mutex::new(None));
            remove_unfinished(&tindex, &tpath, true)?;
            remove_unfinished(&index, &path, true)?;
            // The files of `packs/` that the last commit does not name: the pack and the temporary files of a job
            // that did not publish (docs/pack-design.md 5.5). Only a format with packs has the folder.
            if fields.pk.is_some() {
                publish::clean_packs(&path, &packs)?;
            }
            // Segments of at most 1/8 of all summaries: the trace list and the joins run on 8 threads (F21).
            // Summaries are small, and their segments also hold scores, session rows and saved sums, which have
            // no trace time: the traces index writes a segment with many dead documents again, also after a drop.
            let never = Arc::new(AtomicI64::new(i64::MIN));
            // The reserve of free space (space.rs), and what the callers and the writer thread share: both merge
            // rules look at them before they start a merge (`merge_room`).
            let shared = Arc::new(Shared::default());
            let _ = commits.fence().1.set(shared.clone());
            // The queue of the log sink, on the log before the replay and its commit: from here no file of the log
            // goes before the sink has its records (`Wal::committed`).
            let sink = match &opts.log_sink {
                Some(s) if apply_log => {
                    let failing = shared.clone();
                    let on_fail = Box::new(move |why: &str| {
                        failing.failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| format!("the log sink failed: {why}"));
                        // With the lock of the callers' wait for room, so that none misses the call (`Writer::run`).
                        let _queued = failing.queued.lock().unwrap_or_else(|e| e.into_inner());
                        failing.space.notify_all();
                    });
                    let clock = testing::SINK_CLOCK.with(|c| c.borrow().clone());
                    let q = crate::sink::Queue::new(s.clone(), sink_from - 1, opts.max_sink_bytes, on_fail, clock);
                    wal.lock().unwrap().set_sink(q.clone());
                    Some(q)
                }
                _ => None,
            };
            let space = Arc::new(crate::space::Space::new(&path, opts.min_free_bytes, testing::FREE_BYTES.get()));
            // The writer keeps the times of the last writes for the pack jobs only (`publish::Packer::recent`).
            let write_times = testing::PACK_WRITE_TIMES.get().or(opts.pack_after.map(|_| publish::QUIET));
            let trace_rule = CappedMerges::new(Cap::Share(8), segment_times(tindex.clone(), f::TR_STARTED_AT), committed_of(tindex.clone()), never).with_room(crate::merge::segment_bytes(tpath.clone(), 35), merge_room(&space, &shared, 1));
            traces.set_merge_policy(Box::new(trace_rule.clone()));
            // With retention on, the segments with spans that are too old are on their way out from the start.
            let retire_before = Arc::new(AtomicI64::new(opts.retention.map_or(i64::MIN, too_old)));
            // A store that makes pieces, or has some, has the writer's account W next to the groups (bulk.rs), and the
            // memory of what its texts have in common.
            let pieces = if cut || next_piece > 0 { accounts.w().limit() + if cut { SEEN_BYTES } else { 0 } } else { 0 };
            let pieces_bytes = pieces.min(accounts.w().limit());
            let load_limits = testing::BULK.get().or_else(|| {
                let cores = match testing::BULK_CORES.get() {
                    0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
                    n => n,
                };
                crate::bulk::limits(&opts, cores, pieces).map(|l| testing::BulkLimits { pieces_bytes, slow_ms: testing::BULK_SLOW_MS.get(), ..l })
            });
            let mut w = Writer {
                // In a format with packs every delete of the span index knows which segments came after it: a ready
                // segment of a pack job is one (`Bulk::add_ready`).
                bulk: Bulk::new(load_limits, &index, [fields.trace_id, fields.span_id], shared.bulk.clone()).wrap_always(fields.pk.is_some()),
                index: spans,
                traces,
                fields,
                reader: reader.clone(),
                treader: treader.clone(),
                snap: snap.clone(),
                wal: wal.clone(),
                tx: tx.clone(),
                pending: HashMap::new(),
                cache: FactCache::default(),
                known: known::Known::default(),
                known_inline: testing::KNOWN_INLINE_IDS.get(),
                big_from: testing::BIG_TRACE_SPANS.get(),
                panic_in_apply: testing::PANIC_IN_WRITER.get(),
                text_bytes,
                spans: spans_sized,
                next_piece,
                packs,
                next_pack,
                pack_set,
                carrying,
                pack_dir: (pack_dir, path.clone()),
                packer: publish::Packer::new(write_times),
                merge_limit_docs: 0,
                // The cap comes with `update_merge_policy`, below.
                span_rule: CappedMerges::new(Cap::Docs(0), segment_times(index.clone(), f::STARTED_AT), committed_of(index.clone()), retire_before.clone()).with_room(crate::merge::segment_bytes(path.clone(), 34), merge_room(&space, &shared, 0)),
                trace_rule,
                retire_before,
                commit_as,
                applied_seq: span_seq,
                committed_seq: span_seq,
                last_opstamp: 0,
                dirty: false,
                uncommitted_bytes: 0,
                uncommitted_text: 0,
                uncommitted_held: 0,
                groups_committed: 0,
                since: None,
                last_op: Instant::now(),
                holding: false,
                joining: false,
                join_due,
                join_at: join_due.then(|| Instant::now() + crate::bulk::CALM),
                applied_spans: 0,
                next_num: next_trace_num(&treader.searcher())?,
                rows: HashMap::new(),
                repaired_rows: HashMap::new(),
                repaired_sessions: BTreeSet::new(),
                score_keys: Vec::new(),
                // A read-only handle on the same snapshot and the same search threads. It has no writer: its drop does nothing.
                view: Store {
                    index: index.clone(),
                    tindex: tindex.clone(),
                    fields,
                    front: None,
                    commits: None,
                    follow: None,
                    _watches: vec![],
                    snap: snap.clone(),
                    executor: executor.clone(),
                    path: None,
                    prices: None,
                    mask: None,
                    seen: None,
                    refs: false,
                    keep: false,
                    read_back: read_back.clone(),
                    scan: scan.clone(),
                    force: force.clone(),
                    rebuilt: rebuilt.clone(),
                    owner_counts: owner_counts.clone(),
                    planned: planned.clone(),
                    accounts: None,
                    packed: packed.clone(),
                    term_files: None, // the writer asks for no list
                    span_files: None,
                    word_limit: crate::contains::MAX_WORDS,
                    pack_scan: pack_scan_of(&opts),
                },
                opts: opts.clone(),
                back,
                check,
                kept: HashMap::new(),
                read_back: read_back.clone(),
                replaying: true,
                opened_to: 0,
                hold: None,
                fail_apply: false,
                shared: shared.clone(),
                space: space.clone(),
                force: force.clone(),
                force_rng: (0, 0),
                rebuilt: rebuilt.clone(),
                panic_in_rebuild: false,
                pieces: opts.pieces,
                batch: 0,
                batch_texts: Vec::new(),
                batch_words: crate::plan::BatchWords::new(accounts.clone()),
                table_limit: match testing::TABLE_LIMIT.get() {
                    0 => TABLE_LIMIT,
                    n => n,
                },
                hasher: seen.as_ref().map(|s| s.hasher.clone()),
                seen: seen.clone(),
                purse: crate::load::Purse::new(testing::CUT_ALL.get()),
                push_out: testing::PUSH_OUT.get(),
                rest_ms: testing::REST_MS.get(),
                load_limits: {
                    let [recipe, bytes, text, fail_after] = testing::LOAD_LIMITS.get();
                    let or = |v: u64, d: u64| if v == 0 { d } else { v };
                    crate::load::Limits {
                        cache: opts.trace_cache_spans,
                        table: match testing::TABLE_LIMIT.get() {
                            0 => TABLE_LIMIT,
                            n => n,
                        },
                        recipe: or(recipe, crate::load::LOAD_RECIPE),
                        bytes: or(bytes, crate::load::LOAD_BYTES),
                        text: or(text, crate::load::LOAD_TEXT),
                        fail_after,
                    }
                },
                planned: planned.clone(),
            };
            w.update_merge_policy();
            // Before the thread starts: a crash between the two commits of the last commit is repaired, the
            // format version goes on disk (new store), and what the log holds beyond the last commit is applied
            // again (after a crash).
            if trace_seq > span_seq {
                // A delete between its two commits whose outcome is not in the log: the open adds it (ANU-149).
                w.repair(trace_seq, apply_log && !replay.logged(trace_seq))?;
            }
            // `repair_only`: the records stay in their files (`Wal::open` keeps a file whose records no commit
            // holds), and this store ends with no commit.
            let replayed = apply_log && !replay.is_empty();
            // The records come one after the other from the reader of the log (`wal::Replay`: at most two in memory),
            // and the writer commits by its own rule while it applies them (`commit_due`): the memory of the open does
            // not grow with the log (ANU-77, F178; before, it read every record first and committed all of them at the
            // end). The allocator keeps the memory of the records that are done, up to this much (`give_back`, F156).
            const GIVE_BACK_EVERY: usize = 64 << 20;
            let mut done = 0;
            // Not when `repair` has committed every record of the log already: its commit removed their files.
            let mut records = if replayed && replay.last_seq() > w.committed_seq { Some(replay.read()?) } else { None };
            let mut refuse_at_open = testing::REFUSE_AT_OPEN.replace(0);
            for r in records.iter_mut().flatten() {
                let Replayed { seq, op, file, at, spans: places } = r?;
                if seq <= w.committed_seq {
                    continue; // the record of a drop or a delete that `repair` finished
                }
                let op = match op {
                    Op::Spans { replace, spans } => {
                        let marks = seen.as_ref().map(|s| s.cut(&spans)).unwrap_or_default();
                        prepare_spans(&fields, spans, replace, marks, places, check)?.1
                    }
                    Op::Scores(scores) => {
                        let bytes = scores.iter().map(score_bytes).sum();
                        Prepared::Scores(scores.into_iter().map(|s| fields.score_to_doc(s)).collect::<Result<_>>()?, bytes)
                    }
                    Op::DeleteTrace(id) => Prepared::DeleteTrace(id),
                    Op::DropBefore(cutoff) => {
                        w.drop_old(cutoff, seq)?;
                        continue;
                    }
                    // Its delete read it already (below): it changes nothing.
                    Op::DeleteOutcome { .. } => Prepared::Nothing,
                    // The log says that its query was refused in its first run (ANU-149): it changes nothing here,
                    // also where the segments of this replay would let it pass (a restore from a copy of the log).
                    Op::Delete(_) if replay.outcome(seq) == Some(false) => Prepared::Nothing,
                    Op::Delete(what) => {
                        // Done, or refused (D322): a refused record changed nothing and a commit holds its
                        // number. Never an error of this open: the replay goes on with the next record. A delete
                        // that ran in its first run runs with no word limit: on other segments it must find the
                        // same traces, and it cannot be refused. One with no outcome in the log is decided here,
                        // and this open appends its outcome (ANU-149).
                        let logged = replay.outcome(seq);
                        let hook = if logged.is_none() && refuse_at_open > 0 {
                            refuse_at_open -= 1;
                            delete::Hook::Refuse
                        } else {
                            delete::Hook::None
                        };
                        let (delete::Deleted::Done(_) | delete::Deleted::Refused(_), _) = w.delete_traces(&what, seq, hook, logged)?;
                        continue;
                    }
                };
                let bytes = w.uncommitted_held;
                w.apply(op, Appended { seq, file, at }, false)?;
                w.applied_seq = seq;
                done += w.uncommitted_held.saturating_sub(bytes);
                if w.commit_due() {
                    w.commit_now(false)?;
                }
                if done >= GIVE_BACK_EVERY {
                    crate::bulk::give_back();
                    done = 0;
                }
            }
            drop(records);
            // The outcomes that this open appended (`opened_to`) come after the last record of the log, and nothing
            // else appends before the writer thread starts: every record before them is applied now (an error of
            // one stops the open above). They change nothing, so this commit holds them too.
            let appended = w.opened_to > w.applied_seq;
            if appended {
                w.applied_seq = w.opened_to;
            }
            if (fresh || replayed || appended) && apply_log {
                w.commit_now(true)?;
            }
            w.replaying = false;
            // After the commits of this open: the two are for the writer thread.
            w.hold = testing::take_hold(1);
            w.fail_apply = testing::FAIL_APPLY.get();
            w.panic_in_rebuild = testing::PANIC_IN_REBUILD.get();
            w.show();
            // Old text of packed spans that a stop left: the writer thread looks once, when this open is done. Not in
            // the build store of an upgrade.
            w.packer.look_at = (!w.packs.is_empty() && !carrying && apply_log).then(Instant::now);
            let (sender, rx) = mpsc::channel();
            *tx.lock().unwrap() = Some(sender);
            let for_thread = shared.clone();
            let pack_swaps = w.packer.swaps.clone();
            let left = testing::NO_THREAD_AT_OPEN.get();
            if left > 0 {
                testing::NO_THREAD_AT_OPEN.set(left - 1);
                return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock).into());
            }
            // The log sink (sink.rs): after the replay and its commit, and before anything can append (a caller, or
            // the retention timer of the writer thread, which looks at once), it gets every record of the log that it
            // lacks (the review of H1: its `keep` failed, or the process died while it waited), and the open returns
            // only when it has them. Its own thread gives them, as every record.
            let sink = match sink {
                Some(q) => {
                    let thread = q.spawn()?;
                    let to = wal.lock().unwrap().next_seq() - 1;
                    let caught_up = wal.lock().unwrap().give_to_sink(sink_from, to).and_then(|()| q.wait_kept(to));
                    if let Err(e) = caught_up {
                        q.close();
                        let _ = thread.join();
                        return Err(refuse(format!("{}: the log sink did not take the records {sink_from} to {to} of the write log, which it lacks: {e}", path.display())));
                    }
                    Some((q, thread))
                }
                None => None,
            };
            let thread = match std::thread::Builder::new().name("magpie-writer".into()).spawn(move || w.run(rx, for_thread)) {
                Ok(t) => t,
                Err(e) => {
                    if let Some((q, t)) = sink {
                        q.close();
                        let _ = t.join();
                    }
                    return Err(e.into());
                }
            };
            let (sink, sink_thread) = sink.map_or((None, None), |(q, t)| (Some(q), Some(t)));
            // The pack jobs (store/pack_job.rs): with `Options::pack_after` a thread makes them. A store with no
            // log to apply (the build store of an upgrade, a repair) makes none.
            let (pack, pack_thread) = {
                let ctx = Arc::new(pack_job::Ctx::new(index.clone(), fields, snap.clone(), tx.clone(), owner_counts.clone(), path.clone(), space.clone(), shared.clone(), write_times.is_some(), opts.on_pack_error.clone()));
                let thread = match opts.pack_after.filter(|_| apply_log && commit_as.is_none() && fields.pk.is_some()) {
                    Some(after) => {
                        let ctx = ctx.clone();
                        // (No thread: the store runs with no pack job, as with the option off.)
                        std::thread::Builder::new().name("magpie-pack".into()).spawn(move || pack_job::thread(ctx, after)).ok()
                    }
                    None => None,
                };
                (ctx, thread)
            };
            Some(Front {
                wal,
                tx,
                shared,
                thread: Mutex::new(Some(thread)),
                ahead: Mutex::new(None),
                adding: Default::default(),
                durability: opts.durability,
                max_queued_bytes: opts.max_queued_bytes,
                space,
                build: commit_as.is_some(),
                sink,
                sink_thread: Mutex::new(sink_thread),
                pack,
                pack_thread: Mutex::new(pack_thread),
                pack_swaps,
                _lock: lock,
            })
        };
        let (term_files, span_files) = (crate::termfile::TermFiles::new(&tindex, false), crate::termfile::TermFiles::new(&index, true));
        Ok(Store {
            index,
            tindex,
            fields,
            front,
            commits: Some(commits),
            follow: None,
            term_files: Some(term_files),
            span_files: Some(span_files),
            word_limit: crate::contains::MAX_WORDS,
            pack_scan: pack_scan_of(&opts),
            _watches: vec![],
            snap,
            executor,
            path: Some((root, path)),
            prices: opts.prices,
            mask,
            seen,
            refs,
            keep: check,
            read_back,
            scan,
            force,
            rebuilt,
            owner_counts,
            planned,
            accounts: Some(accounts),
            packed,
        })
    }

    /// Opens a store read-only on two Tantivy folders: its span index (the store folder) and its traces index
    /// (`traces/`).
    ///
    /// It is for a store on S3: folders that read files by range. Such a store does not watch its folders: `refresh`
    /// moves it to the newest commit.
    ///
    /// When the two indexes are at different commits (a writer is between its two commits), it waits up to 10 s, then
    /// fails. (`Store::open` read-only waits up to 60 s for a writer that runs.)
    // docs/S3.md. Before Tantivy opens the segments of a commit, the end of each of their files is read, all files at
    // once. `Store::open` read-only asks the writer lock of the store folder if a writer runs.
    pub fn open_on(spans: impl Directory, traces: impl Directory) -> Result<Store> {
        Store::read_only(Box::new(spans), Box::new(traces), None, PACK_SCAN_BYTES)
    }

    /// `path`: on local disk; the store then watches both `meta.json` and reloads on its own. `pack_scan`: the work
    /// limit of a search in packs: `Options::pack_scan_bytes` of `Store::open`, the start value for `open_on`, which
    /// takes no options.
    fn read_only(spans: Box<dyn Directory>, traces: Box<dyn Directory>, on: Option<(PathBuf, PathBuf, [IndexDir; 2])>, pack_scan: u64) -> Result<Store> {
        crate::json::check_build()?;
        let (path, folders) = on.map(|(root, live, folders)| ((root, live), folders)).unzip();
        let what = path.as_ref().map_or("the store".to_string(), |p| p.0.display().to_string());
        // Also for `open_on`, which gets no path: the mark of a download that did not finish is a file of the span
        // folder. (A folder that does not know the name says "not there".)
        if spans.exists(Path::new(UNFINISHED_DOWNLOAD)).unwrap_or(false) {
            return Err(refuse(format!("{what}: a download of this store from a bucket did not finish (the file {UNFINISHED_DOWNLOAD} is there)")));
        }
        // And the mark of a backup that did not finish (backup.rs): a path was asked at the door already.
        if spans.exists(Path::new(crate::backup::UNFINISHED_BACKUP)).unwrap_or(false) {
            return Err(crate::door::unfinished_backup(&what));
        }
        // The record, when the span folder has one (a folder of a bucket has none: there both payloads are the
        // door, in `Follow::open`, before Tantivy opens an index).
        let record = Path::new(crate::door::RECORD);
        if spans.exists(record).unwrap_or(false) {
            let (bytes, what) = (spans.atomic_read(record).map_err(tantivy::TantivyError::from)?, format!("{what}: {}", crate::door::RECORD));
            crate::door::check_record(&bytes, &what)?;
            // A span folder with a record is a store folder. When its record names a generation, the files of the
            // store are not in it: the old files of before an upgrade may be (`open_on` on a store folder).
            if let (_, Some(g)) = crate::door::read_record(&bytes, &what)? {
                return Err(refuse(format!("{what}: the files of this store are in its folder {}: give that folder and its traces/ (or open the store folder with Store::open). Nothing was changed.", crate::door::gen_name(g))));
            }
        }
        // Every read of the two folders goes through the folder of the packed `.idx` and `.pos` files (packed.rs),
        // also on S3: the bucket holds the files as the writer made them.
        let packed = PackedCache::new(crate::packed::CACHE_BYTES);
        // The generation of a store on a path: the folder of its live files says it.
        let home = path.as_ref().zip(folders).map(|((root, live), folders)| Home { root: root.clone(), generation: (live != root).then(|| crate::upgrade::generation(root, live)), folders });
        let follow = Arc::new(Follow::open(Packed::new(spans, &packed), Packed::new(traces, &packed), what, path.is_none(), home)?);
        // No path: folders given by the caller (S3, a folder of a test), whose reads may allocate: a `.fast` file is
        // not packed, so its reads are the folder's own (D302, the review of `cef2d4c`, M1).
        let owned_reads = path.is_none();
        let mut watches = vec![];
        if path.is_some() {
            for d in &follow.dirs {
                let f: Weak<Follow> = Arc::downgrade(&follow);
                // Errors are dropped: the store keeps the commit it has, and the next change tries again.
                watches.push(d.inner.watch(WatchCallback::new(move || {
                    if let Some(f) = f.upgrade() {
                        let _ = f.reload();
                    }
                }))?);
            }
        }
        Ok(Store {
            index: follow.indexes[0].clone(),
            tindex: follow.indexes[1].clone(),
            term_files: path.is_some().then(|| crate::termfile::TermFiles::new(&follow.indexes[1], false)),
            span_files: path.is_some().then(|| crate::termfile::TermFiles::new(&follow.indexes[0], true)),
            word_limit: crate::contains::MAX_WORDS,
            pack_scan,
            fields: Fields::new(&follow.indexes[0].schema())?,
            front: None,
            commits: None,
            snap: follow.snap.clone(),
            follow: Some(follow),
            _watches: watches,
            executor: search_executor()?,
            path,
            prices: None,
            mask: None,
            seen: None,
            refs: false,
            keep: false,
            read_back: Arc::default(),
            scan: {
                let scan = ScanState::new();
                scan.reader.owned_reads.store(owned_reads, std::sync::atomic::Ordering::Relaxed);
                scan
            },
            force: Arc::default(),
            rebuilt: Arc::default(),
            owner_counts: crate::owners::counts(),
            planned: Arc::default(),
            accounts: None,
            packed,
        })
    }

    /// Calls `f` with the store's current commit point, then with every new one. Writer stores only.
    ///
    /// A new one comes after each commit, and when a merge rewrites one index's `meta.json` (same commit, other files).
    /// An uploader copies the files of each point, then the point itself.
    ///
    /// `f` runs on the writer's threads, inside the commit:
    ///
    /// - Keep it short: open the files, hand them to another thread.
    /// - Open the files in `f`: a merge may delete them soon after.
    /// - Do not call the store from it, and do not panic.
    ///
    /// A new `f` replaces the one before.
    // An uploader: docs/S3.md.
    pub fn on_commit(&self, f: impl Fn(&CommitPoint) + Send + Sync + 'static) -> Result<()> {
        let c = self.commits.as_ref().ok_or(Error::ReadOnly)?;
        let mut c = c.0.lock().unwrap();
        if let Some(p) = &c.last {
            f(p);
        }
        c.hook = Some(Box::new(f));
        Ok(())
    }

    /// The log record of a write, or None when the log is off. Made outside every lock: it is the slow part.
    /// With no log: only the spans of a store that keeps references get a record, for the spool.
    fn record(&self, op: &OpRef<'_>) -> Result<Option<Record>> {
        let Some(f) = &self.front else { return Ok(None) };
        if f.durability == Durability::None && !(self.refs && matches!(op, OpRef::Spans { .. })) {
            return Ok(None);
        }
        Ok(Some(match op {
            OpRef::Spans { spans, .. } if f.durability == Durability::None => Wal::raw(spans)?,
            _ => Wal::encode(op, self.refs)?,
        }))
    }

    /// The log record of a write, and how its texts are cut (none in a store that makes no pieces).
    fn record_and_marks(&self, replace: bool, spans: &[Span]) -> Result<(Option<Record>, Cuts)> {
        let op = OpRef::Spans { replace, spans };
        let Some(seen) = &self.seen else { return Ok((self.record(&op)?, Cuts::new())) };
        if !self.loading() || text_bytes(spans) < CUT_ASIDE {
            return Ok((self.record(&op)?, seen.cut(spans)));
        }
        let (record, marks) = record_next_to_cuts(seen, spans, || self.record(&op));
        Ok((record?, marks))
    }

    /// Puts one write in the log and in the queue to the writer thread. `msg`: with the number of the write.
    fn submit(&self, bytes: usize, record: Option<Record>, msg: impl FnOnce(Appended) -> Msg) -> Result<()> {
        self.submit_under(None, bytes, record, msg)
    }

    /// `submit`. `window`: for a write that goes through the thread next to the caller, how much such writes may have in the
    /// queue (ahead.rs `queue_limit`). Other work does not count there: it could keep the write out for as long as it comes.
    fn submit_under(&self, window: Option<usize>, bytes: usize, record: Option<Record>, msg: impl FnOnce(Appended) -> Msg) -> Result<()> {
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        if let Some(m) = f.shared.failed.lock().unwrap().clone() {
            return Err(refuse(format!("the store's writer failed earlier: {m}")));
        }
        // Wait for room first, with no lock held. A write larger than the whole limit goes in alone.
        {
            let full = |has: usize, limit: usize| has > 0 && has + bytes > limit;
            let mut queued = f.shared.queued.lock().unwrap();
            while full(*queued, f.max_queued_bytes) || window.is_some_and(|w| full(f.shared.ahead.load(Relaxed), w)) {
                // The writer thread makes the room. If it ended by a panic, no room comes (`Writer::run`).
                if let Some(m) = f.shared.failed.lock().unwrap().clone() {
                    return Err(refuse(format!("the store's writer failed earlier: {m}")));
                }
                queued = f.shared.space.wait(queued).unwrap();
            }
            *queued += bytes;
            if window.is_some() {
                f.shared.ahead.fetch_add(bytes, Relaxed);
            }
        }
        testing::hold_here(2);
        let sent = (|| {
            // Room in the queue of the log sink, with no lock held; given back after the append.
            let _room = f.sink_room(&record)?;
            let mut wal = f.wal.lock().unwrap();
            let wait = record.is_some() && wal.sync();
            let at = f.append(&mut wal, record)?;
            let tx = f.tx.lock().unwrap();
            tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?.send(msg(at)).map_err(|_| refuse("the store's writer has stopped".into()))?;
            Ok((wait.then(|| wal.flusher.clone()), at.seq))
        })();
        match sent {
            // Durability::Disk: wait until the record is on disk, with no lock held. One flush serves every
            // caller that is waiting. The writer thread may already be indexing the record; that is fine. Then the
            // log sink (its thread calls it while the disk flushes): one wait point for every write path.
            Ok((flusher, seq)) => {
                if let Some(flusher) = flusher {
                    flusher.wait_synced(seq, &f.wal)?;
                }
                f.kept(seq)
            }
            Err(e) => {
                f.shared.recount(bytes, 0, window.is_some());
                Err(e)
            }
        }
    }

    fn ask<T>(&self, make: impl FnOnce(mpsc::SyncSender<Result<T>>) -> Msg) -> Result<T> {
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        let (ack, answer) = mpsc::sync_channel(1);
        {
            // Under the log's lock, like a write: everything accepted before this call is before it in the queue.
            let _wal = f.wal.lock().unwrap();
            let tx = f.tx.lock().unwrap();
            tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?.send(make(ack)).map_err(|_| refuse("the store's writer has stopped".into()))?;
        }
        answer.recv().map_err(|_| refuse("the store's writer has stopped".into()))?
    }

    /// The reserve of free space (`Options::min_free_bytes`, space.rs): is there room on the volume for a write of
    /// `bytes` bytes of new data? The error `DISK_FULL` when not. Asked before the record of the write is made.
    fn room(&self, bytes: usize) -> Result<()> {
        match &self.front {
            // The build store of an upgrade holds no write that somebody was told is accepted, and the upgrade asked for
            // the room of all its files before it began (`upgrade::room`): only the reserve counts (D635).
            Some(f) if f.build => f.space.room(0, 0),
            // The write's own room: its record in the write log, and the commit of its bytes.
            Some(f) => f.space.room(f.pending(), (bytes as u64).saturating_mul(1 + COMMIT_ROOM)),
            None => Ok(()),
        }
    }

    /// Copies the store into `to`, a new or empty folder, while it takes writes (`magpiedb::backup`).
    ///
    /// A writer commits first, so the copy holds every write that was accepted before the call (and maybe some that
    /// came during it). A read-only store copies the newest commit of its folder.
    ///
    /// The copy is a store of its own: it opens for writing and read-only. The answer says which commit the copy holds
    /// (`wal_seq`) and counts its spans and traces.
    ///
    /// A store opened on folders (`open_on`, a bucket) has no folder to copy: refused.
    pub fn backup(&self, to: impl AsRef<Path>) -> Result<crate::BackupReport> {
        let Some((path, _)) = &self.path else {
            return Err(refuse("a store opened on folders (open_on, a bucket) has no store folder to back up: back up the bucket".into()));
        };
        if self.front.is_some() {
            self.commit()?;
        }
        crate::backup::backup_keeping(path, to, self.front.as_ref().map(|f| f.space.min()), &mut |_| {})
    }

    /// The old copy that an upgrade in place kept (docs/DESIGN-UPGRADE.md B10): its bytes, and when the upgrade
    /// was published (ms, Unix time; None: not known). None: the store has no old copy. The copy holds the store
    /// as it was before the upgrade, also text that was deleted since: `upgrade::finalize` (or a purge) removes it.
    #[doc(hidden)]
    pub fn old_copy(&self) -> Result<Option<(u64, Option<i64>)>> {
        match &self.path {
            Some((root, live)) => upgrade::old_copy(root, live),
            None => Ok(None),
        }
    }

    /// The packs of the store (`Options::pack_after`; docs/pack-design.md section 11): how many the last commit
    /// names, their bytes and rows, and what the pack jobs of this process did. A store that never made a pack: all
    /// 0. A read-only store has no jobs: it gives the packs and their bytes, and 0 for the rest.
    pub fn pack_status(&self) -> Result<PackStatus> {
        match &self.front {
            Some(f) => f.pack.status(),
            None => {
                let named = self.spans().1.named();
                Ok(PackStatus { packs: named.len() as u64, bytes: named.iter().map(|n| n.len).sum(), ..Default::default() })
            }
        }
    }

    /// Can the store take writes? It reads memory and the free space of the volume (one `statvfs`, at most every
    /// 50 ms): cheap enough for a health check. `Health::Failed` stays until the store is closed and opened again.
    pub fn health(&self) -> Health {
        let Some(f) = &self.front else { return Health::ReadOnly };
        if let Some(why) = f.shared.failed.lock().unwrap().clone() {
            return Health::Failed(why);
        }
        match f.space.low(f.pending()) {
            Some((free, min)) => Health::LowSpace { free, min },
            None => Health::Ok,
        }
    }

    /// How many writes the reserve refused (`DISK_FULL`) since this store opened.
    pub fn refused_writes(&self) -> u64 {
        self.front.as_ref().map_or(0, |f| f.space.refused())
    }

    /// Adds spans. With `Durability::Os` or `Disk` they are in the write log when this returns; with `None` there is
    /// no log.
    ///
    /// They become searchable at the next commit: on the commit timer, at `Options::max_queued_bytes`, or when `commit`
    /// is called. A batch with one invalid span is refused whole.
    ///
    /// The cost of a span is settled here, once: a `cost` that was not given is the sum of its given parts, or comes
    /// from the price table (`Options::prices`).
    ///
    /// This is the fast path for spans that are written once, when they are complete. Use `upsert` otherwise: `write`
    /// does not look for an older version of a span, so writing the same span twice stores it twice.
    ///
    /// Then `get_trace` and the lists give each copy, and `get_span` gives the copy that started last. Where an answer
    /// takes one of several copies with one start, the choice does not depend on the order in which they came.
    // The cost: `Span::settle_cost`. The choice: the least by the copy order (trace.rs `fact_cmp`, D140, D143).
    pub fn write(&self, spans: impl IntoIterator<Item = Span>) -> Result<usize> {
        self.add(spans, false)
    }

    /// Adds spans, each replacing the stored span with the same `trace_id` and `span_id`, if there is one.
    /// Use it for a span that is written when it starts and again when it ends, and for writes that may be retried.
    pub fn upsert(&self, spans: impl IntoIterator<Item = Span>) -> Result<usize> {
        self.add(spans, true)
    }

    fn add(&self, spans: impl IntoIterator<Item = Span>, replace: bool) -> Result<usize> {
        let spans = spans.into_iter().collect();
        let _adding = self.front.as_ref().map(|f| {
            f.adding.fetch_add(1, Relaxed);
            Adding(&f.adding)
        });
        let Some((spans, masked)) = self.checked(spans)? else { return Ok(0) };
        if let Some(f) = self.ahead(&spans) {
            return self.add_ahead(f, spans, masked, replace);
        }
        self.put(self.prepare_checked(spans, masked, replace)?)
    }

    /// The thread next to the caller of a load, when it takes this write (ahead.rs): a large one of a load with pieces, or any
    /// one behind a write that the thread still has, and no other call writes now. It starts here.
    fn ahead(&self, spans: &[Span]) -> Option<&Front> {
        let (f, seen) = (self.front.as_ref()?, self.seen.as_ref()?);
        let behind = f.shared.later.load(SeqCst) > 0;
        let large = self.loading() && text_bytes(spans) >= CUT_ASIDE;
        // (Calls that overlap have no order: each one makes its documents itself, and waits for nobody.)
        if !(large || behind) || f.adding.load(Relaxed) > 1 || testing::lays_out_by_hand() {
            return None;
        }
        let mut thread = f.ahead.lock().unwrap();
        if thread.is_none() {
            let mut tx = f.tx.lock().unwrap();
            let to = tx.clone()?;
            let (sender, rx) = mpsc::channel();
            let ahead = ahead::Ahead { fields: self.fields, seen: seen.clone(), keep: self.keep, wal: f.wal.clone(), shared: f.shared.clone(), fail: testing::FAIL_AHEAD.get() };
            // (No thread left in the system: the caller does the work, as before.)
            *thread = Some(std::thread::Builder::new().name("magpie-ahead".into()).spawn(move || ahead.run(rx, to)).ok()?);
            // What was sent before is in the queue of the writer thread; from here on everything goes through the new one.
            *tx = Some(sender);
        }
        Some(f)
    }

    /// The part of a write that its caller waits for, when `Ahead` does the rest: every check that can refuse it, the reserve,
    /// and with a log its record.
    fn add_ahead(&self, f: &Front, spans: Vec<Span>, masked: Option<Vec<u64>>, replace: bool) -> Result<usize> {
        spans.iter().try_for_each(Span::rules)?;
        let mut record = match f.durability {
            Durability::None => None,
            _ => self.record(&OpRef::Spans { replace, spans: &spans })?,
        };
        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans));
        let (n, bytes) = (spans.len(), spans.iter().map(queued_bytes).sum::<usize>() + ahead::cuts_room(&spans));
        let spool = if record.is_none() { crate::wal::raw_bytes(&spans)? } else { 0 };
        self.room(record.as_ref().map_or(spool, |r| r.bytes.len()).max(bytes))?;
        let held = ahead::Held::new(&f.shared, spool as u64);
        self.submit_under(Some(ahead::queue_limit(f.max_queued_bytes, bytes)), bytes, record, |at| Msg::Later(ahead::Later { at, bytes, replace, spans, places, held }))?;
        if let (Some(m), Some(tally)) = (&self.mask, masked) {
            m.count(&tally);
        }
        Ok(n)
    }

    /// The first half of a write: all that needs no order (checks, cost, masking, the log record, the documents).
    /// Any thread may do it, side by side with others (`internals::prepare_upsert`). None: no spans.
    pub(crate) fn prepare(&self, spans: Vec<Span>, replace: bool) -> Result<Option<Batch>> {
        self.checked(spans)?.map(|(spans, masked)| self.prepare_checked(spans, masked, replace)).transpose()
    }

    /// The spans of a write as the store takes them (checks, cost, masking), and what was masked. None: no spans.
    #[allow(clippy::type_complexity)]
    fn checked(&self, mut spans: Vec<Span>) -> Result<Option<(Vec<Span>, Option<Vec<u64>>)>> {
        // The depth rule, for every way a span comes in, before the log record: a record of the log puts levels
        // of its own around a span, and a span that the log cannot read back stops the next open (span.rs).
        // It is the FIRST thing, before every other reason to return (a read-only store, a store that has
        // failed, a span that is invalid in another way): the store took the spans over, and whatever it answers,
        // a value that is very deep must go level by level, or its own drop (which calls itself for each level)
        // ends the process before the caller has the answer. (A read-only store once answered `ReadOnly` first.)
        if let Err(e) = spans.iter().try_for_each(Span::check_depth) {
            for s in &mut spans {
                [s.attributes.take(), s.events.take()].into_iter().flatten().for_each(crate::json::drop_flat);
            }
            return Err(e);
        }
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        if !testing::OLD_IDS.get() {
            spans.iter().try_for_each(Span::check_ids)?;
        }
        spans.iter_mut().for_each(Span::normalize);
        // Before the log record is made: the log and the index hold the cost as it was computed now.
        spans.iter_mut().for_each(|s| s.settle_cost(self.prices.as_ref()));
        // Also before the log record: the log, the index and everything made from the spans hold masked text only.
        let masked = self.mask.as_ref().map(|m| {
            let mut tally = m.tally();
            spans.iter_mut().for_each(|s| m.span(s, &mut tally));
            tally
        });
        Ok((!spans.is_empty()).then_some((spans, masked)))
    }

    fn prepare_checked(&self, spans: Vec<Span>, masked: Option<Vec<u64>>, replace: bool) -> Result<Batch> {
        let n = spans.len();
        // The log record is made from the spans before they are turned into documents (which uses them up).
        let (mut record, marks) = self.record_and_marks(replace, &spans)?;
        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans)).unwrap_or_default();
        let (bytes, op) = prepare_spans(&self.fields, spans, replace, marks, places, self.keep)?;
        Ok(Batch { spans: n, bytes, record, op, masked })
    }

    /// The second half: the log and the queue to the writer thread. The calls of it are the order of the writes.
    pub(crate) fn put(&self, batch: Batch) -> Result<usize> {
        let Batch { spans, bytes, record, op, masked } = batch;
        // The reserve: new data is refused here, before its record, while the volume has no room for it. The room
        // of the write is never less than its record in the write log: the count of a span has its input, its
        // output and its error, and its record has its attributes and its events too.
        self.room(bytes.max(record.as_ref().map_or(0, |r| r.bytes.len())))?;
        self.submit(bytes, record, |at| Msg::Op { at, bytes, op, ahead: false })?;
        // Counted when the write is accepted: a batch that was refused masked nothing in the store.
        if let (Some(m), Some(tally)) = (&self.mask, masked) {
            m.count(&tally);
        }
        Ok(spans)
    }

    /// Does this store take a bulk load now, with groups (bulk.rs)? It then commits by itself where that costs least.
    pub(crate) fn loading(&self) -> bool {
        self.front.as_ref().is_some_and(|f| f.shared.loading.load(Relaxed))
    }

    /// The THIRD way into the index, after `add` and `write_scores` (D77; docs/DESIGN-UPGRADE.md B6, B11): spans
    /// that come OUT OF A STORE, for the rebuild of an upgrade in place. `pub(crate)`, and only `store/upgrade.rs`
    /// calls it. Their text was masked when the source took them, their cost was settled then, and the build that
    /// wrote them accepted them: so no mask, no price table, no `normalize`, no depth rule and no `Span::rules`
    /// here. A span is carried as it is, also one that the rules of this build would refuse. Never a replace: every
    /// stored copy of the source is a copy of the new store.
    #[cfg(test)]
    pub(crate) fn replay(&self, spans: Vec<Span>) -> Result<usize> {
        self.prepare_replay(spans)?.map_or(Ok(0), |b| self.put(b))
    }

    /// The first half of `replay`, as `prepare`: any thread may do it. `put` gives the batch to the store.
    pub(crate) fn prepare_replay(&self, spans: Vec<Span>) -> Result<Option<Batch>> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let n = spans.len();
        if n == 0 {
            return Ok(None);
        }
        let (mut record, marks) = self.record_and_marks(false, &spans)?;
        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans)).unwrap_or_default();
        let (bytes, op) = prepare_spans_how(&self.fields, spans, false, marks, places, self.keep, false)?;
        Ok(Some(Batch { spans: n, bytes, record, op, masked: None }))
    }

    /// `prepare_replay` for the spans of an upgrade whose source has packs (docs/pack-design.md section 10). A span
    /// with `Carried` is a PACKED span: its two texts are empty here, and its document gets the facts, the two
    /// numbers of its row, and what the source said of "has an input" and "has an output". No text of it is read,
    /// cut or indexed. The file of its pack is in `packs/` of this store (`open_carrying`).
    pub(crate) fn prepare_carry(&self, spans: Vec<(Span, Option<Carried>)>) -> Result<Option<Batch>> {
        if spans.iter().all(|s| s.1.is_none()) {
            return self.prepare_replay(spans.into_iter().map(|s| s.0).collect());
        }
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let Some(pk) = self.fields.pk else {
            return Err(refuse("the schema of this store has no columns for a packed span".into()));
        };
        let n = spans.len();
        let (spans, carried): (Vec<Span>, Vec<Option<Carried>>) = spans.into_iter().unzip();
        if let Some(s) = spans.iter().zip(&carried).find(|(s, c)| c.is_some() && !(s.input.is_empty() && s.output.is_empty())) {
            return Err(refuse(format!("span {:?} of trace {:?} is carried as a packed span and has a text", s.0.span_id, s.0.trace_id)));
        }
        let (mut record, marks) = self.record_and_marks(false, &spans)?;
        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans)).unwrap_or_default();
        let (bytes, mut op) = prepare_spans_how(&self.fields, spans, false, marks, places, self.keep, false)?;
        let Prepared::Spans { items, .. } = &mut op else { unreachable!("prepare_spans_how makes spans") };
        for (item, c) in items.iter_mut().zip(carried) {
            let Some(c) = c else { continue };
            (item.fact.has_input, item.fact.has_output) = (c.has[0], c.has[1]);
            item.fact.texts = c.kept.map(Box::new);
            item.doc = self.fields.carried_doc(&item.doc, c.has, pk, [c.pack, c.row]);
        }
        Ok(Some(Batch { spans: n, bytes, record, op, masked: None }))
    }

    /// `replay` for scores: no `Score::normalized`, no mask.
    #[cfg(test)]
    pub(crate) fn replay_scores(&self, scores: Vec<Score>) -> Result<usize> {
        self.prepare_replay_scores(scores)?.map_or(Ok(0), |b| self.put(b))
    }

    pub(crate) fn prepare_replay_scores(&self, scores: Vec<Score>) -> Result<Option<Batch>> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let n = scores.len();
        if n == 0 {
            return Ok(None);
        }
        let record = self.record(&OpRef::Scores(&scores))?;
        let bytes = scores.iter().map(score_bytes).sum::<usize>().max(record.as_ref().map_or(0, |r| r.bytes.len()));
        let docs = scores.into_iter().map(|s| self.fields.score_doc_as_it_is(s)).collect::<Result<Vec<_>>>()?;
        Ok(Some(Batch { spans: n, bytes, record, op: Prepared::Scores(docs, bytes), masked: None }))
    }

    /// How much `Options::mask` masked since this store opened: matches replaced per rule, and attribute values
    /// removed. Counts only, never a value. None: the store has no mask policy (or is read-only).
    pub fn mask_counts(&self) -> Option<MaskCounts> {
        self.mask.as_ref().map(Mask::counts)
    }

    /// Adds scores. A score replaces the stored score with the same target (trace, span or session), name, source,
    /// author and eval id. A batch with one invalid score is refused whole (`Score`: the rules of the types). These parts
    /// have at most 65,530 bytes together, and 3 bytes between them count too, or 6 when the score has a session, an author
    /// or an eval id: the index cannot hold a longer key.
    pub fn write_scores(&self, scores: impl IntoIterator<Item = Score>) -> Result<usize> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        // Normalized before the log record is made: the record then holds what the index holds (and no NaN).
        let mut scores: Vec<Score> = scores.into_iter().map(Score::normalized).collect::<Result<_>>()?;
        if !testing::OLD_IDS.get() {
            scores.iter().try_for_each(Score::check_key)?;
        }
        // Masked before the log record too (`Options::mask`): the label and the comment.
        let masked = self.mask.as_ref().map(|m| {
            let mut tally = m.tally();
            scores.iter_mut().for_each(|s| m.score(s, &mut tally));
            (m, tally)
        });
        let docs = scores.iter().cloned().map(|s| self.fields.score_to_doc(s)).collect::<Result<Vec<_>>>()?;
        let n = docs.len();
        if n > 0 {
            let record = self.record(&OpRef::Scores(&scores))?;
            // What the scores count (`score_bytes`), or the bytes of their record when those are more (JSON makes
            // some characters longer). The reserve, as for spans: new data is refused here, before its record is
            // in the log, and what is accepted counts in the queue and in the index until its commit.
            let bytes = scores.iter().map(score_bytes).sum::<usize>().max(record.as_ref().map_or(0, |r| r.bytes.len()));
            self.room(bytes)?;
            self.submit(bytes, record, |at| Msg::Op { at, bytes, op: Prepared::Scores(docs, bytes), ahead: false })?;
        }
        if let Some((m, tally)) = masked {
            m.count(&tally);
        }
        Ok(n)
    }

    /// Removes a trace: its spans, its scores and its summary. Takes effect at the next commit. The scores on its
    /// session stay, also when it was the last trace of the session (`delete_traces` takes them). To delete for
    /// privacy (many traces, a user, a session, an answer that says what went, the bytes off the disk), use
    /// `delete_traces` and `purge_deleted`.
    pub fn delete_trace(&self, trace_id: &str) -> Result<()> {
        self.submit(0, self.record(&OpRef::DeleteTrace(trace_id))?, |at| Msg::Op { at, bytes: 0, op: Prepared::DeleteTrace(trace_id.to_string()), ahead: false })
    }

    /// Retention: removes every span that started before `cutoff_ms`, rounded DOWN to a whole hour (the saved sums
    /// are per hour, so whole rows go and the sums stay exact). Returns what went, with the cutoff used.
    ///
    /// - A trace with all its spans before the cutoff goes whole: its spans, its summary and its scores.
    /// - A session that has no trace left after the drop loses the scores on it (`Score::session_id`). A score on
    ///   a session that never had a trace stays: nothing says how old it is.
    /// - A trace with spans on both sides keeps the spans from the cutoff on. Its summary is made again from those
    ///   (so its start, its root and its sums can change), and it keeps its scores.
    /// - Session rows and saved sums are exact after it.
    ///
    /// It commits: first everything written so far, then the drop as a commit of its own, and returns when the drop is
    /// durable and searchable. A crash at any point leaves the store before the drop or after it, never between.
    /// `Options::retention` calls this on a timer.
    ///
    /// The disk: segments that hold old spans only go as whole files, with no merge. The one segment that crosses the
    /// cutoff keeps its old spans, hidden, until it is wholly old. If that is more than 7 days away, it is written
    /// again when a third of it is deleted spans.
    // The rule of that segment: merge.rs (`RETIRE_WITHIN_MS`, `DEAD_RATIO`).
    pub fn drop_before(&self, cutoff_ms: i64) -> Result<DropReport> {
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        let cutoff = whole_hour(cutoff_ms);
        let record = self.record(&OpRef::DropBefore(cutoff))?;
        let (ack, answer) = mpsc::sync_channel(1);
        let seq = {
            let _room = f.sink_room(&record)?;
            // Under the log's lock, like a write: the drop is behind everything accepted before this call.
            let mut wal = f.wal.lock().unwrap();
            let tx = f.tx.lock().unwrap();
            let tx = tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?;
            let seq = f.append(&mut wal, record)?.seq;
            tx.send(Msg::Drop { seq, cutoff, ack: Some(ack) }).map_err(|_| refuse("the store's writer has stopped".into()))?;
            seq
        };
        let report = answer.recv().map_err(|_| refuse("the store's writer has stopped".into()))??;
        // After its commit, and after the log sink has its record.
        f.kept(seq)?;
        Ok(report)
    }

    /// Changes `Options::retention` of this open store, with no close.
    ///
    /// `Some(keep)` keeps spans this long from now on, `None` keeps everything. The writer looks at once, as when a
    /// store opens with the value, and then on its timer. This call does not wait for the drop.
    ///
    /// It is behind everything accepted before it, so a drop of the old value that is already in the queue still runs.
    /// Nothing is written to the store: the next open takes its own `Options::retention`. A read-only store refuses the
    /// call.
    pub fn set_retention(&self, keep: Option<Duration>) -> Result<()> {
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        let _wal = f.wal.lock().unwrap(); // the order of the locks of every caller (`ask`)
        let tx = f.tx.lock().unwrap();
        tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?.send(Msg::Retention(keep)).map_err(|_| refuse("the store's writer has stopped".into()))
    }

    /// Makes everything written so far durable and searchable. Returns the commit's operation stamp.
    pub fn commit(&self) -> Result<u64> {
        self.ask(Msg::Flush)
    }

    /// Commits, waits for background merges and releases the writer lock.
    pub fn close(self) -> Result<()> {
        if self.front.is_none() {
            return Ok(());
        }
        let res = self.ask(Msg::Close);
        let sunk = self.stop();
        res.and(sunk)
    }

    /// Ends the writer thread and waits for it, so the directory lock is free when this returns. Then the thread of
    /// the log sink gives the sink what is left (a record of the retention timer) and ends: an error of the sink is
    /// the answer.
    fn stop(&self) -> Result<()> {
        let Some(f) = &self.front else { return Ok(()) };
        // The thread of the pack jobs ends first: a job that waits for the writer gets no answer and ends.
        f.pack.end();
        f.tx.lock().unwrap().take(); // the thread sees the queue close, commits what is left, and ends
        for thread in [&f.ahead, &f.thread] {
            if let Some(t) = thread.lock().unwrap().take() {
                let _ = t.join();
            }
        }
        if let Some(t) = f.pack_thread.lock().unwrap().take() {
            let _ = t.join();
        }
        let Some(q) = &f.sink else { return Ok(()) };
        q.close();
        if let Some(t) = f.sink_thread.lock().unwrap().take() {
            let _ = t.join();
        }
        match q.failed() {
            Some(why) => Err(refuse(format!("the log sink failed: {why}"))),
            // The sink has every record now: the files of the log that the last commit holds too go.
            None => f.wal.lock().unwrap().tidy(),
        }
    }

    /// Read-only: moves to the newest commit that both indexes hold.
    ///
    /// A read-only store on a path also does this on its own, within about 0.5 s of a commit. A writer store sees each
    /// commit when it made it: nothing to do.
    ///
    /// While the writer is between its two commits (the traces index is a commit ahead), the call waits up to 10 s.
    /// Then it fails, and the store keeps the commit it has.
    pub fn refresh(&self) -> Result<()> {
        match &self.follow {
            Some(f) => f.reload(),
            None => Ok(()),
        }
    }

    /// Is the store still in the files that this store reads? An error: an upgrade in place (or its undo) moved it to
    /// other files since a read-only store was opened, so open it again. Every read that can fail asks this by
    /// itself. A writer store: always Ok (nobody moves a store that has a writer).
    pub fn check_live(&self) -> Result<()> {
        self.still_live()
    }

    /// The spans of the commit that this store shows. It cannot fail, so it cannot say that a read-only store is of
    /// the past: where an upgrade in place can run next to a reader, ask `check_live` first (the Node and Python
    /// packages do).
    pub fn span_count(&self) -> u64 {
        self.searcher().num_docs() // the span index holds spans only
    }

    /// The traces of the commit that this store shows. As `span_count`: `check_live` says if it is of the past.
    pub fn trace_count(&self) -> u64 {
        let q = TermQuery::new(Term::from_field_u64(self.fields.doc_type, DOC_TRACE), IndexRecordOption::Basic);
        self.tsearcher().search(&q, &Count).unwrap_or(0) as u64
    }

    pub fn segment_count(&self) -> usize {
        self.searcher().segment_readers().len()
    }

    /// Every segment of both indexes at the commit this store shows: its size and the time range of its documents.
    /// For tools and tests (how well segments follow time, ANU-35); reads only column headers.
    pub fn segments(&self) -> Result<Vec<SegmentInfo>> {
        let (spans, traces) = self.both();
        let mut out = Vec::new();
        for (index, searcher, time) in [("spans", &spans, f::STARTED_AT), ("traces", &traces, f::TR_STARTED_AT)] {
            for seg in searcher.segment_readers() {
                let col = seg.fast_fields().i64(time)?;
                let range = (col.values.num_vals() > 0).then(|| (col.min_value(), col.max_value()));
                out.push(SegmentInfo {
                    index,
                    id: seg.segment_id().uuid_string(),
                    docs: seg.num_docs(),
                    deleted_docs: seg.num_deleted_docs(),
                    from: range.map(|r| r.0),
                    to: range.map(|r| r.1),
                });
            }
        }
        Ok(out)
    }

    /// Bytes of all files of the store. On folders (`open_on`): of the files of the commit it shows.
    pub fn disk_bytes(&self) -> Result<u64> {
        self.still_live()?;
        // The live files: not the old files that an upgrade keeps in the store folder until it is finalized.
        let Some((_, path)) = &self.path else {
            return Ok(self.follow.as_ref().map_or(0, |f| f.bytes()) + self.pack_bytes());
        };
        let mut n = 0;
        for dir in [path.clone(), path.join(TRACES_DIR)] {
            for e in fs::read_dir(dir)? {
                // A merge may delete a file between the listing and the size call: skip it.
                if let Ok(m) = e?.metadata() {
                    if m.is_file() {
                        n += m.len();
                    }
                }
            }
        }
        // The packs that the snapshot names (docs/pack-design.md section 10), by the length that the commit says.
        // Not the other names of `packs/`: the files of a job in work, a new generation that no commit names yet,
        // an old generation that waits for its removal. 0 in a build with no packs.
        n += self.pack_bytes();
        if let Some(f) = &self.front {
            n += f.wal.lock().unwrap().bytes();
        }
        Ok(n)
    }

    /// Bytes of the pack files that the snapshot of the store names.
    fn pack_bytes(&self) -> u64 {
        self.spans().1.named().iter().map(|p| p.len).sum()
    }

    /// The first thing of every read call: a read-only store whose store folder moved to another generation (an
    /// upgrade in place, its undo) fails, and names what to do (`Follow::still_live`). A writer: nothing.
    pub(crate) fn still_live(&self) -> Result<()> {
        match &self.follow {
            Some(f) => f.still_live(),
            None => Ok(()),
        }
    }

    /// (span index, traces index) at the same commit.
    pub(crate) fn both(&self) -> (Searcher, Searcher) {
        let snap = self.snap.lock().unwrap();
        (snap.0.clone(), snap.1.clone())
    }

    /// Both indexes and the packs, at one commit: for a list of traces or of sessions that reads a text of a span.
    pub(crate) fn all(&self) -> (Searcher, Searcher, Arc<crate::packs::Set>) {
        self.snap.lock().unwrap().clone()
    }

    /// The span index and the packs of its commit, taken together (docs/pack-design.md 7.1): for every read of a text
    /// of a stored span (`owners::Texts`). A pack list taken apart from its searcher could be of another commit.
    pub(crate) fn spans(&self) -> (Searcher, Arc<crate::packs::Set>) {
        let snap = self.snap.lock().unwrap();
        (snap.0.clone(), snap.2.clone())
    }

    /// The span index.
    pub(crate) fn searcher(&self) -> Searcher {
        self.both().0
    }

    /// The traces index: summaries, scores and saved sums.
    pub(crate) fn tsearcher(&self) -> Searcher {
        self.both().1
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// How the input and the output of each span of a write are cut (`Seen::cut`). Empty: a store that makes no pieces.
type Cuts = Vec<[Option<Marks>; 2]>;

/// A log record, and how the texts of its spans are cut by a thread next to this one. Each of the two reads every byte of the
/// texts.
fn record_next_to_cuts<R>(seen: &Seen, spans: &[Span], record: impl FnOnce() -> R) -> (R, Cuts) {
    std::thread::scope(|scope| {
        let aside = std::thread::Builder::new().name("magpie-cuts".into()).spawn_scoped(scope, || seen.cut(spans));
        let record = record();
        let marks = match aside {
            Ok(t) => {
                seen.aside.fetch_add(1, Relaxed);
                t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            }
            Err(_) => seen.cut(spans), // no thread left in the system
        };
        (record, marks)
    })
}

fn text_bytes(spans: &[Span]) -> usize {
    spans.iter().map(|s| s.input.len() + s.output.len()).sum()
}

/// What one queued span holds in memory: its texts once (in the document, or cut), plus the document's own structure and the
/// summary fact. 4 KB for those was measured on 1 KB spans (stress `memory`).
fn queued_bytes(s: &Span) -> usize {
    span_texts(s) + 4096
}

/// One call of `Store::add` (`Front::adding`).
struct Adding<'a>(&'a std::sync::atomic::AtomicUsize);

impl Drop for Adding<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

/// Spans -> (bytes held while queued, the write ready for the index). The spans must be normalized. `marks` (a store
/// with `Options::pieces`): how the long texts that repeat are cut into pieces (`Seen::cut`), with the identity of each
/// piece; the writer thread plans them. `places`: of the spans in their log record. `keep`:
/// `testing::READ_BACK`.
fn prepare_spans(fields: &Fields, spans: Vec<Span>, replace: bool, marks: Cuts, places: Vec<Place>, keep: bool) -> Result<(usize, Prepared)> {
    prepare_spans_how(fields, spans, replace, marks, places, keep, true)
}

/// `rules` false: no question to `Span::rules` (`Store::replay` only: a span out of a store is carried as it is).
fn prepare_spans_how(fields: &Fields, spans: Vec<Span>, replace: bool, marks: Cuts, places: Vec<Place>, keep: bool, rules: bool) -> Result<(usize, Prepared)> {
    let mut bytes = 0;
    let mut marks = marks.into_iter();
    let items = spans
        .into_iter()
        .map(|s| {
            let marks = marks.next().unwrap_or_default();
            let (text, texts) = ((s.input.len() + s.output.len()) as u64, span_texts(&s));
            // What a cut text holds next to its text (its pieces and their identities) is counted below.
            bytes += queued_bytes(&s);
            let (trace_id, fact) = (s.trace_id.clone(), SpanFact::of(&s));
            let kept = keep.then(|| Box::new(s.clone()));
            #[cfg(any(test, feature = "test-pieces-by-hand"))]
            if let Some(layout) = testing::by_hand(&s.trace_id, &s.span_id) {
                let both = [s.input.clone(), s.output.clone()];
                let (doc, _) = fields.to_doc(s, [None, None])?;
                let (doc, at_least) = crate::hand::lay_out(fields, doc, &both, &layout)?;
                return Ok(Item { trace_id, fact, text, texts, held: doc.held_bytes(), doc, cuts: [None, None], kept, at_least });
            }
            let (doc, cuts) = if rules { fields.to_doc(s, marks)? } else { fields.to_doc_as_it_is(s, marks)? };
            bytes += cuts.iter().flatten().map(|c| c.side_bytes()).sum::<usize>();
            // As a store with no pieces counts it: the two start and end a load at the same writes.
            let held = doc.held_bytes() + cuts.iter().flatten().map(|c| c.text.len()).sum::<usize>();
            Ok(Item { trace_id, fact, text, texts, held, doc, cuts, kept, at_least: 0 })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((bytes, Prepared::Spans { replace, items, places }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(trace: &str, id: &str, at: i64) -> Span {
        Span::new(trace, id, "tool_call", at)
    }

    /// A text is cut where the stored one is, also where an earlier text ended inside it. Another text is cut too, and is not
    /// taken for the stored one (it stopped the writer: a stored end that was behind the piece before it).
    #[test]
    fn a_text_is_cut_as_the_stored_one() {
        use crate::cut::{tests::{mixed_text, Rng}, Cutter, PieceHasher, TARGET};
        let (hasher, mut r) = (PieceHasher::default(), Rng(7));
        let mut inside = 0;
        for case in 0..300 {
            let n = 50 + r.below(600);
            let earlier = mixed_text(&mut r, n);
            let text = format!("{earlier}{}", mixed_text(&mut r, n));
            let ends = Cutter::new(TARGET).cut(&earlier).pieces;
            let cut = Cutter::new(TARGET).cut_after(&text, None, |p, _| ends.get(p.len()).map(|e| e.0)).0;
            inside += usize::from(cut.pieces != Cutter::new(TARGET).cut(&text).pieces);
            let stored = crate::seen::Marks::of(&text, cut, 5, &hasher);
            let mut tables = Tables::new(TABLE_LIMIT, crate::piece_memory::unmetered());
            tables.make(5, crate::piece_memory::Why::Plan).unwrap();
            tables.table_mut(5).unwrap().room(stored.ids.len(), stored.ids.len(), false).unwrap();
            (100..).zip(&stored.ids).for_each(|(number, id)| tables.add(5, id, number, true));
            let numbers = [100..100 + stored.ids.len() as u64];
            let again = cut_as(&text, &numbers, 5, &tables, &hasher).unwrap();
            assert_eq!((&again.pieces, again.end, again.hash), (&stored.pieces, stored.end, stored.hash), "case {case}");
            let longer = 3 * n;
            let other = cut_as(&mixed_text(&mut r, longer), &numbers, 5, &tables, &hasher);
            assert!(other.is_none_or(|m| m.hash != stored.hash), "case {case}");
        }
        assert!(inside > 50, "{inside} texts have an end that their content alone does not give");
    }

    /// The queue counts what a cut text holds next to its text (D646): its pieces and their identities, as many as
    /// there are. A queue that does not count them holds more than `max_queued_bytes`.
    #[test]
    fn the_queue_counts_the_pieces_of_a_cut_text() {
        let (fields, seen) = (Fields::new(&schema()).unwrap(), Seen::default());
        let mut a = span("t", "a", 1);
        a.input = (0..60_000).map(|k| format!("w{k} ")).collect();
        let mut b = span("t", "b", 2);
        (b.input, b.output) = (format!("{}and more", a.input), "short".into());
        let (off, _) = prepare_spans(&fields, vec![a.clone(), b.clone()], false, vec![], vec![], false).unwrap();
        let marks = seen.cut(&[a.clone(), b.clone()]);
        let (on, prepared) = prepare_spans(&fields, vec![a.clone(), b.clone()], false, marks, vec![], false).unwrap();
        let Prepared::Spans { items, .. } = prepared else { panic!("spans") };
        let sides: Vec<usize> = items.iter().flat_map(|i| i.cuts.iter().flatten()).map(|c| c.side_bytes()).collect();
        assert!(sides.len() == 2 && sides.iter().all(|s| *s > 5_000), "{sides:?}");
        assert_eq!(on, off + sides.iter().sum::<usize>());
    }

    /// A crash: the files as they are now. Nothing commits in these tests (no timer), and the log is written when
    /// `write` returns.
    fn crash_copy(dir: &Path, copy: &Path) -> Result<()> {
        // The files of the store are in its live folder, and the copy has the layout of the store.
        let (dir, copy) = (&testing::live(dir), &testing::copy_layout(dir, copy)?);
        for sub in ["", "wal", TRACES_DIR] {
            fs::create_dir_all(copy.join(sub))?;
            for e in fs::read_dir(dir.join(sub))? {
                let e = e?;
                let name = e.file_name().to_string_lossy().to_string();
                // Not the lock files, and not a file the writer thread is just writing (it is in no commit).
                if e.file_type().is_ok_and(|t| t.is_file()) && !name.contains("lock") && !name.ends_with(".tmp") {
                    match fs::copy(e.path(), copy.join(sub).join(&name)) {
                        Err(x) if x.kind() == std::io::ErrorKind::NotFound => {}
                        r => drop(r?),
                    }
                }
            }
        }
        Ok(())
    }

    /// A delete of traces that is in the log but in no commit (the store stopped before it ran) is done when the
    /// log is applied again, in its place among the writes: it finds its traces in the store as it was at its turn.
    /// A trace written before it goes, with the spans that were only in the log; a span of the same user written
    /// after it stays. For a delete by user and for one by filter.
    #[test]
    fn a_delete_in_the_log_is_applied_again_in_its_place() -> Result<()> {
        let by_filter: DeleteTraces = serde_json::from_str(r#"{"filter": {"anySpan": [{"userId": "ann"}], "to": 100}}"#).unwrap();
        for (tag, what) in [("user", DeleteTraces::UserId("ann".into())), ("filter", by_filter)] {
            let dir = std::env::temp_dir().join(format!("magpie-store-test-delete-{tag}-{}", std::process::id()));
            let copy = dir.with_extension("copy");
            for d in [&dir, &copy] {
                let _ = fs::remove_dir_all(d);
            }
            let of = |trace: &str, id: &str, at: i64, user: &str| Span { user_id: Some(user.into()), ..span(trace, id, at) };
            let opts = Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
            let st = Store::open(&dir, opts.clone())?;
            st.write(vec![of("committed", "a", 5, "ann"), of("other", "a", 6, "bob")])?;
            st.write_scores(vec![Score::new("committed", "q", 1.0, 1), Score::new("other", "q", 1.0, 1)])?;
            st.commit()?;
            // In the log only: a new trace of ann, and a span of ann in bob's trace (the trace then goes whole).
            st.write(vec![of("logged", "a", 7, "ann"), of("other", "b", 8, "ann")])?;
            {
                // The record of a delete, with no message to the writer thread: as if the store stopped before it ran.
                let f = st.front.as_ref().unwrap();
                f.wal.lock().unwrap().append(Some(Wal::encode(&OpRef::Delete(&what), false)?))?;
            }
            st.write(vec![of("late", "a", 9, "ann"), of("committed", "z", 10, "ann")])?; // of ann too, written after the delete
            crash_copy(&dir, &copy)?;
            drop(st);
            let st = Store::open(&copy, opts)?;
            let ids = |t: &str| -> Result<Vec<String>> { Ok(st.get_trace(t)?.into_iter().map(|s| s.span_id).collect()) };
            assert_eq!((ids("committed")?, ids("logged")?, ids("other")?, ids("late")?), (vec!["z".to_string()], vec![], vec![], vec!["a".to_string()]), "{tag}");
            assert_eq!((st.span_count(), st.trace_count(), st.get_scores("committed")?.len(), st.get_scores("other")?.len()), (2, 2, 0, 0), "{tag}");
            st.close()?;
            for d in [&dir, &copy] {
                fs::remove_dir_all(d)?;
            }
        }
        Ok(())
    }

    /// A drop that is in the log but in no commit (the store stopped before it ran: a crash, or a close while the
    /// retention timer's drop was waiting) is done when the log is applied again, in its place among the writes:
    /// the spans written before it go, a span written after it stays. And `whole_hour`.
    #[test]
    fn a_drop_in_the_log_is_applied_again_in_its_place() -> Result<()> {
        assert_eq!([whole_hour(HOUR_MS + 5), whole_hour(HOUR_MS), whole_hour(-1), whole_hour(i64::MIN + 1), whole_hour(i64::MAX)], [
            HOUR_MS,
            HOUR_MS,
            -HOUR_MS,
            i64::MIN,
            i64::MAX - i64::MAX % HOUR_MS
        ]);
        let dir = std::env::temp_dir().join(format!("magpie-store-test-{}", std::process::id()));
        let copy = dir.with_extension("copy");
        for d in [&dir, &copy] {
            let _ = fs::remove_dir_all(d);
        }
        let opts = Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
        let st = Store::open(&dir, opts.clone())?;
        st.write(vec![span("committed", "a", 5), span("cut", "a", 6)])?;
        st.commit()?;
        st.write(vec![span("logged", "a", 7), span("cut", "b", HOUR_MS + 1)])?;
        {
            // The record of a drop, with no message to the writer thread: as if the store stopped before it ran.
            let f = st.front.as_ref().unwrap();
            f.wal.lock().unwrap().append(Some(Wal::encode(&OpRef::DropBefore(HOUR_MS), false)?))?;
        }
        st.write(vec![span("late", "a", 8)])?; // an old span, written after the drop
        crash_copy(&dir, &copy)?;
        drop(st);
        let st = Store::open(&copy, opts)?;
        let ids = |t: &str| -> Result<Vec<String>> { Ok(st.get_trace(t)?.into_iter().map(|s| s.span_id).collect()) };
        assert_eq!((ids("committed")?, ids("logged")?, ids("cut")?, ids("late")?), (vec![], vec![], vec!["b".to_string()], vec!["a".to_string()]));
        assert_eq!((st.span_count(), st.trace_count()), (2, 2));
        st.close()?;
        for d in [&dir, &copy] {
            fs::remove_dir_all(d)?;
        }
        Ok(())
    }
    /// What the cache holds for one trace of 100,000 spans, as the big-trace test writes them: the bytes by
    /// capacity, and how much the memory of the process (`phys_footprint`, macOS) grows when it is built. Prints.
    /// `CACHE_LAYOUT=list` builds the plain list that the cache held before ANU-64, for the comparison. Run each in
    /// a process of its own:

    fn words(tag: &str, n: usize) -> String {
        (0..n).map(|i| format!("{tag}{}", (i * 7_919 + tag.len()) % 997)).collect::<Vec<_>>().join(" ")
    }

    /// Gate 3d (the review of F79): a store with these spans committed (pieces on), open again read-only.
    fn load_store(tag: &str, spans: Vec<Span>) -> Result<(Store, std::path::PathBuf)> {
        let dir = std::env::temp_dir().join(format!("magpie-store-test-load-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let st = Store::open(&dir, Options { pieces: true, commit_interval: None, durability: Durability::Os, ..Default::default() })?;
        for batch in spans.chunks(1_000) {
            st.write(batch.to_vec())?;
        }
        st.commit()?;
        st.close()?;
        Ok((Store::open(&dir, Options { read_only: true, ..Default::default() })?, dir))
    }

    fn open_limits() -> crate::load::Limits {
        crate::load::Limits { cache: usize::MAX, table: TABLE_LIMIT, recipe: u64::MAX, bytes: u64::MAX, text: u64::MAX, fail_after: 0 }
    }

    /// Gate 3d, the review of F79 (M1): a load refused over a limit stops there. It holds no memory in the measure
    /// of the trace: not the facts of 20,000 spans under a cache of 8 spans, not the recipes of a chat of 400 spans
    /// under 10 recipe numbers. Measured with the counting allocator of the unit tests (`load::counting`, this
    /// thread only).
    #[test]
    fn a_refused_load_stops_at_its_limit() -> Result<()> {
        use crate::load::{counting, load, Limits, Refused};
        let shared = words("shared", 1_500);
        let mut spans: Vec<Span> = (0..20_000).map(|i| span("big", &format!("s{i:05}"), i)).collect();
        spans.extend((0..400).map(|i| Span { input: format!("{shared} {}", words(&format!("m{i}"), 12)), ..span("chat", &format!("c{i:03}"), i) }));
        let (st, dir) = load_store("refused", spans)?;
        let (s, hasher) = (st.searcher(), crate::cut::PieceHasher::default());
        for (trace, lim) in [("big", Limits { cache: 8, ..open_limits() }), ("chat", Limits { recipe: 10, ..open_limits() })] {
            let warm = load(&s, &st.fields, &hasher, trace, &open_limits(), &mut Default::default())?; // the reader's blocks
            assert!(warm.is_ok(), "{trace}: loads with no limit");
            drop(warm);
            let (from, mut work) = (counting::mark(), crate::load::Work::default());
            let got = load(&s, &st.fields, &hasher, trace, &lim, &mut work)?;
            let (_, peak) = counting::since(from);
            assert!(matches!(got, Err(Refused::Limit)), "{trace}: refused over its limit");
            drop(got);
            assert!(peak <= 64 << 10, "{trace}: a load refused over its limit held {peak} bytes at its peak");
            // The cache of 8 spans: the 9th span is over it. The chat: its second span points to more than 10 numbers.
            assert!(work.visited <= 9 && work.docs == 0, "{trace}: the refused load looked at {} documents and read {}", work.visited, work.docs);
            eprintln!("{trace}: refused after {} documents, {peak} bytes at its peak", work.visited);
        }
        drop(st);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// D677: when the writer has no room, the tables of a cached trace go and its facts stay; the account has the bytes
    /// back, and the cache counts what is left.
    #[test]
    fn the_tables_of_a_cached_trace_go_alone() {
        use crate::piece_memory::{Account, Phase, Why};
        let w = Account::new("test", Phase::Writer, usize::MAX);
        let mut cache = FactCache::default();
        for (num, trace) in ["a", "b"].into_iter().enumerate() {
            let mut tables = Tables::new(1_000, &w);
            tables.make(0, Why::Hours).unwrap();
            tables.table_mut(0).unwrap().room(32, 32, false).unwrap();
            (0..32).for_each(|i| tables.add(0, &crate::cut::PieceId { hash: i as u128, len: 9 }, i, true));
            cache.put(trace.into(), Facts { tables: Some(tables), ..Default::default() }, num as u64);
        }
        let held = w.reserved();
        assert_eq!((cache.spans, cache.forget_tables(|id, _| id == "a")), (8, 1));
        assert_eq!((cache.spans, cache.traces.len(), w.reserved()), (4, 2, held / 2));
        assert_eq!(cache.forget_tables(|id, _| id == "a"), 0, "it has none any more");
        assert!(cache.take("a").unwrap().tables.is_none() && cache.take("b").unwrap().tables.is_some());
        assert_eq!((cache.spans, w.reserved()), (0, 0));
    }

    /// Gate 3d, the review of F79 (M2, D249): a published load holds no more than it charges to `uncommitted_bytes`,
    /// and no more than its admission counted; under a limit of half that it is refused. At its peak it holds at most
    /// what it counted (or the limit) and what the reader takes of its own: the most that one read of a stored
    /// document of the trace takes (measured here: a block of 1 MiB that is not in the reader's cache of 4 is
    /// unpacked before the oldest goes), and 256 KiB for the column handles and the one document of phase B.
    /// Spans with 20 tags of 32 bytes in several hours; a small and a big trace (`BIG_TRACE_SPANS`), and counts at
    /// the edges where a table grows. Counting allocator of the unit tests (`load::counting`, this thread only).
    #[test]
    fn a_load_holds_no_more_than_it_charges() -> Result<()> {
        use crate::load::{counting, Limits, Refused};
        const HANDLES: isize = 256 << 10;
        let shared = words("shared", 400);
        for (n, hours, tags) in [(255usize, 3i64, 20usize), (257, 3, 20), (3_000, 5, 20), (16, 1, 0), (15, 2, 7)] {
            let spans = (0..n)
                .map(|i| Span {
                    tags: (0..tags).map(|j| format!("{i:05}-{j:02}-{}", "x".repeat(23))).collect(),
                    input: format!("{shared} {}", words(&format!("m{i}"), 40)),
                    ..span("t", &format!("s{i:05}"), (i as i64 % hours) * HOUR_MS + i as i64)
                })
                .collect();
            let (st, dir) = load_store(&format!("charge-{n}"), spans)?;
            let (s, hasher) = (st.searcher(), crate::cut::PieceHasher::default());
            let load = |lim: &Limits| crate::load::load(&s, &st.fields, &hasher, "t", lim, &mut Default::default());
            drop(load(&open_limits())?); // the reader's blocks
            // The most one read of a stored document of the trace takes, each document once.
            let all = s.search(&TermQuery::new(Term::from_field_text(st.fields.trace_id, "t"), IndexRecordOption::Basic), &DocSetCollector)?;
            let from = counting::mark();
            for a in &all {
                drop(s.doc::<TantivyDocument>(*a)?);
            }
            let (_, read) = counting::since(from);
            drop(all);
            let reader = read + HANDLES;
            // (The account is the writer's, not the load's: made before the count.)
            let room = crate::piece_memory::Account::new("test-reload", crate::piece_memory::Phase::Load, usize::MAX);
            let from = counting::mark();
            let Ok(l) = crate::load::load_in(&s, &st.fields, &hasher, "t", &open_limits(), &room, &mut Default::default())? else { panic!("{n} spans: loads with no limit") };
            let (counted, count) = (l.peak, l.publish);
            let (facts, tables, charge) = publish(l, BIG_TRACE_SPANS);
            let (held, peak) = counting::since(from);
            assert!(held <= charge as isize, "{n} spans in {hours} hours, {tags} tags: the load holds {held} bytes and charges {charge}");
            assert!(charge <= count && peak <= counted as isize + reader, "{n} spans: admission counted {counted} bytes, the load charges {charge} and held {peak} at its peak (a read: {read})");
            // The first pass counts the list of facts with room for exactly them: a list that grew would hold up to
            // twice that, and both blocks for a moment (planted bug 18 after the review: the slack of the summary's
            // count hid it from the checks above).
            assert_eq!((facts.len, facts.slots.capacity()), (n, n), "{n} spans: the list of facts the cache takes has room for exactly them");
            eprintln!("{n} spans in {hours} hours, {tags} tags: held {held}, charged {charge}, peak {peak}, counted {counted}, a read {read}");
            drop((facts, tables));
            let limit = charge as u64 / 2;
            let from = counting::mark();
            let got = load(&Limits { bytes: limit, ..open_limits() })?;
            let (_, peak) = counting::since(from);
            assert!(matches!(got, Err(Refused::Limit)), "{n} spans: admitted under {limit} bytes, half of what it charges");
            drop(got);
            assert!(peak <= limit as isize + reader, "{n} spans: refused under {limit} bytes, held {peak} at its peak (a read: {read})");
            drop(st);
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }

    /// Gate 3d, the re-review of F79 (M2): copies of one span on a pick of the summary (a `write` retried: one span
    /// id and one start twice, D140). The summary that publication makes then holds whole copies of the span (`Tie`,
    /// with its tags and strings), and the facts of a big trace clone them again into `last`. A load is refused before
    /// it makes that summary, or its publication holds no more than the load counted, with NO allowance for the
    /// reader (publication reads nothing; the store is small, its blocks stay in the reader's cache). Spans with 128
    /// tags of 32 bytes, an input and an output, written twice: the root (the picks of the root, the user, the session
    /// and the input), or a child that ended (the picks of the input and the output, not the root); with 253 and 254
    /// spans more (the small and the big path). And two such spans that are not copies (they load), under no limit
    /// and under a byte limit at exactly what the load counts.
    #[test]
    fn copies_on_a_pick_stay_inside_the_count() -> Result<()> {
        use crate::load::{counting, Limits, Refused};
        for (more, twice) in [(253usize, "root"), (254, "root"), (253, "child"), (254, "child"), (253, ""), (254, "")] {
            let copies = !twice.is_empty();
            let heavy = |id: &str, parent: Option<&str>| Span {
                tags: (0..128).map(|j| format!("heavy-{j:03}-{}", "y".repeat(22))).collect(),
                input: "the question of the user".into(),
                output: "the answer of the model".into(),
                user_id: Some("user-1".into()),
                session_id: Some("session-1".into()),
                parent_span_id: parent.map(str::to_string),
                ended_at: parent.map(|_| 1_000),
                ..span("t", id, 0)
            };
            let dir = std::env::temp_dir().join(format!("magpie-store-test-load-copies-{more}-{twice}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let st = Store::open(&dir, Options { pieces: true, commit_interval: None, durability: Durability::Os, ..Default::default() })?;
            if twice == "child" {
                st.write(vec![span("t", "root", 0)])?;
                st.write(vec![heavy("c", Some("root"))])?;
                st.write(vec![heavy("c", Some("root"))])?; // a retry of the same span
            } else {
                st.write(vec![heavy("root", None)])?;
                st.write(vec![heavy(if copies { "root" } else { "root-b" }, None)])?; // a retry of the same span, or another root
            }
            st.write((0..more).map(|i| Span { parent_span_id: Some("root".into()), ..span("t", &format!("s{i:03}"), 1 + i as i64) }).collect::<Vec<_>>())?;
            st.commit()?;
            st.close()?;
            let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
            let (s, hasher) = (st.searcher(), crate::cut::PieceHasher::default());
            let load = |lim: &Limits| crate::load::load(&s, &st.fields, &hasher, "t", lim, &mut Default::default());
            drop(load(&open_limits())?); // the reader's blocks
            // 1. With no limit: refused (copies only), or its publication inside its count.
            let mut counted = None;
            for limit in [u64::MAX, 0] {
                // 2. Then under a byte limit at exactly what the load counted: it loads again (its count is the
                // most that any of its checks asked for).
                let limit = if limit == 0 { match counted { Some(c) => c, None => break } } else { limit };
                let from = counting::mark();
                let got = load(&Limits { bytes: limit, ..open_limits() })?;
                let (held, _) = counting::since(from);
                match got {
                    Err(Refused::Limit) => assert!(copies, "{more} spans more: two spans that are not copies are refused under {limit} bytes"),
                    Err(r) => panic!("{more} spans more, copies of {twice:?}: {r:?}"),
                    Ok(l) => {
                        let (peak, count) = (l.peak, l.publish);
                        let at = counting::mark();
                        let (facts, tables, charge) = publish(l, BIG_TRACE_SPANS);
                        let (_, published) = counting::since(at);
                        eprintln!("{more} spans more, copies of {twice:?}, limit {limit}: the load held {held}, its publication {published} more at its peak, counted {count} for publication ({peak} at most), charged {charge}");
                        assert!(held + published <= count as isize, "{more} spans more, copies of {twice:?}: the load held {held} bytes and its publication {published} more at its peak; it counted {count} for publication");
                        assert!(charge <= count, "{more} spans more, copies of {twice:?}: charged {charge}, counted {count} for publication");
                        drop((facts, tables));
                        counted = Some(peak as u64);
                    }
                }
            }
            drop(st);
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }

    /// `CACHE_LAYOUT=facts cargo test --release -p magpiedb --lib cache_memory -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cache_memory() {
        fn footprint() -> u64 {
            #[cfg(target_os = "macos")]
            unsafe {
                let mut info: libc::rusage_info_v4 = std::mem::zeroed();
                if libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) == 0 {
                    return info.ri_phys_footprint;
                }
            }
            0
        }
        const N: u64 = 100_000;
        let fact = |i: u64| {
            let mut s = Span::new("big", format!("s{i:06}"), if i % 2 == 0 { "tool_call" } else { "model_generation" }, (i / 2) as i64);
            s.parent_span_id = Some("s000000".into());
            s.name = format!("step{}", i % 7);
            (s.user_id, s.session_id) = (Some("user42".into()), Some("sess42".into()));
            s.model = (i % 2 == 1).then(|| "gpt-x".into());
            (s.ended_at, s.input_tokens, s.output_tokens) = (Some(i as i64), i % 500, i % 200);
            SpanFact::of(&s)
        };
        let layout = std::env::var("CACHE_LAYOUT").unwrap_or_else(|_| "facts".into());
        let before = footprint();
        let (bytes, held): (usize, Box<dyn std::any::Any>) = if layout == "list" {
            let list: Vec<SpanFact> = (0..N).map(fact).collect();
            (list.capacity() * size_of::<SpanFact>() + list.iter().map(SpanFact::heap_bytes).sum::<usize>(), Box::new(list))
        } else {
            let mut facts = Facts::of((0..N).map(fact), BIG_TRACE_SPANS);
            assert_eq!((facts.len as u64, facts.summary().map(|s| s.span_count), facts.has("s099999"), facts.has("nope")), (N, Some(N), true, false));
            (facts.bytes(), Box::new(facts))
        };
        let grew = footprint().saturating_sub(before);
        eprintln!("cache layout {layout}: {N} spans, size_of::<SpanFact>() = {}, {bytes} bytes by capacity ({} per span), the footprint grew by {grew} bytes ({} per span)", size_of::<SpanFact>(), bytes / N as usize, grew / N);
        drop(held);
    }
    /// `Facts` against a plain list: spans come (`push`, also a twin of a span that is there) and go by id (`take`)
    /// at random. After each step: the same spans in the same order, the same answer of `has`, and the summary of
    /// the plain list. For a trace that is big from its first span, one that turns big at 6 spans, and a small one.
    /// The holes of the big ones must be closed often, or the test would not reach that code.
    #[test]
    fn facts_are_the_plain_list() {
        let mut closed = 0;
        for (seed, big_from) in (1..=60u64).map(|s| (s, [1, 6, BIG_TRACE_SPANS][s as usize % 3])) {
            let mut r = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut below = |n: u64| {
                r ^= r << 13;
                r ^= r >> 7;
                r ^= r << 17;
                r % n
            };
            let (mut facts, mut list) = (Facts::default(), Vec::<SpanFact>::new());
            for step in 0..400 {
                let id = format!("s{}", below(40));
                let slots = facts.slots.len();
                if below(3) == 0 {
                    let (gone, stay): (Vec<SpanFact>, Vec<SpanFact>) = std::mem::take(&mut list).into_iter().partition(|x| x.span_id == id);
                    list = stay;
                    let took: Vec<i64> = facts.take(&id).iter().map(|x| x.started_at).collect();
                    assert_eq!(took, gone.iter().map(|x| x.started_at).collect::<Vec<_>>(), "seed {seed} step {step}: take({id})");
                    closed += usize::from(facts.big.is_some() && facts.slots.len() < slots);
                } else {
                    let mut sp = span("t", &id, step); // the start says which twin it is
                    sp.parent_span_id = (below(3) > 0).then(|| "p".into());
                    sp.user_id = (below(2) == 0).then(|| format!("u{}", below(3)));
                    sp.ended_at = (below(2) == 0).then(|| step + below(50) as i64);
                    sp.input_tokens = below(100);
                    list.push(SpanFact::of(&sp));
                    facts.push(SpanFact::of(&sp), big_from);
                }
                let ctx = format!("seed {seed} step {step} big from {big_from}");
                let order = |it: &mut dyn Iterator<Item = &SpanFact>| it.map(|x| (x.span_id.clone(), x.started_at)).collect::<Vec<_>>();
                assert_eq!(order(&mut facts.iter()), order(&mut list.iter()), "{ctx}");
                assert_eq!((facts.len, facts.big.is_some()), (list.len(), facts.big.is_some() || list.len() >= big_from), "{ctx}");
                for i in 0..40 {
                    let id = format!("s{i}");
                    assert_eq!(facts.has(&id), list.iter().any(|x| x.span_id == id), "{ctx}: has({id})");
                }
                let copies = |id: &str| list.iter().filter(|x| x.span_id == id).collect();
                assert_eq!(facts.summary(), Running::of(&list).summary(copies), "{ctx}");
                assert_eq!(facts.last, Running::of(&list).summary(copies).map(|s| Last { started_at: s.started_at, session: s.session, texts: [s.input, s.output] }), "{ctx}");
            }
        }
        assert!(closed >= 100, "the holes of a big trace were closed {closed} times only");
    }
    /// The physical copy of a rebuild (`copy_document`) copies every stored value as it is, whatever its field. A
    /// field that is NOT stored must be named: this test walks the schema, and each such field is in the copy
    /// list, or is a field of pieces (a rebuilt text is whole and has none), or is a field of the documents of the
    /// traces index (by its name). A new field of a span that is not stored fails here until somebody decides.
    #[test]
    fn a_rebuild_copies_every_field_that_is_not_stored() {
        let pieces: Vec<&str> = f::PIECE_COLUMNS.into_iter().chain([f::R_PIECE]).chain(f::PIECE_WORDS).chain(f::PIECE_STITCHES).collect();
        let not_of_a_span = ["tr_", "sc_", "cm_", "ru_", "ss_"];
        let (schema, mut copied) = (schema(), 0);
        for (_, entry) in schema.fields().filter(|(_, entry)| !entry.is_stored()) {
            let name = entry.name();
            let is_copied = COPIED_NUMBERS.contains(&name) || COPIED_FLAGS.contains(&name);
            copied += is_copied as usize;
            assert!(is_copied || COPIED_IF_THERE.contains(&name) || pieces.contains(&name) || not_of_a_span.iter().any(|p| name.starts_with(p)), "the field {name:?} is not stored, and a rebuild does not copy it from its column");
        }
        assert_eq!(copied, 8, "a name of the copy list is not a field that is not stored");
    }

    /// A writer thread that ends by a panic must not leave a caller waiting for room in the queue. The queue holds
    /// one write here: the first write goes in and the writer panics on it, so the room of the second never comes.
    /// Before ANU-64 the second write waited for ever.
    #[test]
    fn a_writer_that_panics_fails_the_callers() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("magpie-writer-panic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        testing::PANIC_IN_WRITER.set(true);
        let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, max_queued_bytes: 1, ..Default::default() });
        testing::PANIC_IN_WRITER.set(false);
        let st = Arc::new(st?);
        st.write([span("t", "a", 1)])?;
        let (tx, rx) = mpsc::channel();
        let second = st.clone();
        std::thread::spawn(move || tx.send(second.write([span("t", "b", 2)])));
        let got = rx.recv_timeout(Duration::from_secs(30)).expect("the second write still waits for room in the queue");
        assert!(matches!(&got, Err(e) if e.to_string().contains("the writer thread panicked")), "{got:?}");
        assert!(st.commit().is_err());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    /// A child process of this test, made by `fork`, that only waits: it has a copy of every file this process has
    /// open, as any child has from its start to its `exec` (a `Command` that another thread starts) or to its end
    /// (a fork with no `exec`). Ended by the drop (also of a failed assert), and by itself after `secs`.
    #[cfg(unix)]
    struct Child(libc::pid_t);

    #[cfg(unix)]
    impl Child {
        fn start(secs: u32) -> Child {
            // SAFETY: the child calls only `sleep` and `_exit`, which are safe in the child of a process with threads.
            match unsafe { libc::fork() } {
                0 => unsafe {
                    libc::sleep(secs);
                    libc::_exit(0)
                },
                -1 => panic!("fork: {}", std::io::Error::last_os_error()),
                pid => Child(pid),
            }
        }
    }

    #[cfg(unix)]
    impl Drop for Child {
        fn drop(&mut self) {
            // SAFETY: the pid of this test's own child, waited for once.
            unsafe {
                libc::kill(self.0, libc::SIGKILL);
                libc::waitpid(self.0, std::ptr::null_mut(), 0);
            }
        }
    }

    /// `close` frees the folder for the next writer also while a child process has copies of the lock files: the
    /// writer lock and the two of Tantivy's index writers. A lock of the system stays while any copy of its file is
    /// open, and magpie-server's `tests/auth.rs` was refused that way in CI ("another writer has this store open"
    /// right after a close, while another test ran `openssl`). Still one writer: a second open is refused.
    #[cfg(unix)]
    #[test]
    fn a_closed_store_opens_again_while_a_child_has_copies_of_its_lock_files() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("magpie-store-child-copies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let opts = Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
        let st = Store::open(&dir, opts.clone())?;
        st.write([span("t", "a", 1)])?;
        let child = Child::start(20);
        st.close()?;
        let st = Store::open(&dir, opts.clone())?;
        assert_eq!(st.span_count(), 1);
        let second = Store::open(&dir, opts.clone()).err().expect("a second writer is refused");
        assert!(second.to_string().contains("another writer has this store open"), "{second}");
        drop(child);
        st.close()?;
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    /// A child forked with no `exec` (Python's `multiprocessing`, gunicorn with preload) has none of the threads of its
    /// parent's search pool: a query of the child on that pool waited for ever (the review of 2026-12-10, 18 of 18
    /// runs). The child gets a pool of its own. An alarm ends a child that hangs, so the test fails, not hangs.
    #[cfg(unix)]
    #[test]
    fn a_forked_child_gets_a_search_pool_of_its_own() {
        let parent = search_executor().unwrap();
        assert_eq!(parent.map(|x: u32| Ok(x * 2), 0..64).unwrap().len(), 64);
        // SAFETY: the child runs the pool, then `_exit`; the alarm ends it after 10 s if it hangs.
        match unsafe { libc::fork() } {
            0 => {
                unsafe { libc::alarm(10) };
                let ok = !search_pool_running()
                    && search_executor().is_ok_and(|e| e.map(|x: u32| Ok(x + 1), 0..64).is_ok_and(|v| v.iter().sum::<u32>() == 2080));
                unsafe { libc::_exit(if ok { 0 } else { 3 }) }
            }
            -1 => panic!("fork: {}", std::io::Error::last_os_error()),
            pid => {
                let mut status = 0;
                // SAFETY: the pid of this test's own child, waited for once.
                unsafe { libc::waitpid(pid, &mut status, 0) };
                assert!(libc::WIFEXITED(status), "the child did not end by itself (signal {}): it hung on the search pool", libc::WTERMSIG(status));
                assert_eq!(libc::WEXITSTATUS(status), 0, "the child's query on the search pool failed");
            }
        }
        // The parent's pool is the same one.
        assert!(search_pool_running());
        assert_eq!(search_executor().unwrap().map(|x: u32| Ok(x), 0..8).unwrap(), (0..8).collect::<Vec<_>>());
    }

    /// A forked child that drops its copy of a `FileLock` (a fork with no `exec` that ends with its copy of the
    /// parent's store) must not free the lock: the store of the parent is still open, and a second writer would get
    /// the folder.
    #[cfg(unix)]
    #[test]
    fn a_forked_child_does_not_free_the_lock_of_its_parent() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("magpie-store-child-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let path = dir.join("lock");
        let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
        file.try_lock().unwrap();
        let lock = FileLock::held(file);
        // SAFETY: the child drops its copy (the system calls `getpid`, `flock` and `close`) and calls `_exit`.
        match unsafe { libc::fork() } {
            0 => {
                drop(lock);
                unsafe { libc::_exit(0) }
            }
            -1 => panic!("fork: {}", std::io::Error::last_os_error()),
            // SAFETY: the pid of this test's own child, waited for once.
            pid => unsafe {
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            },
        }
        let other = fs::OpenOptions::new().write(true).open(&path)?;
        assert!(matches!(other.try_lock(), Err(fs::TryLockError::WouldBlock)), "the child freed the lock of its parent");
        drop(lock);
        other.try_lock().expect("free when its owner drops it");
        drop(other);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
