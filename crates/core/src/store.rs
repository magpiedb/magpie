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
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use hashbrown::HashTable;
use serde::{Deserialize, Serialize};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, EnableScoring, Query, TermQuery, TermSetQuery, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::store::{Compressor, ZstdCompressor};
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
use crate::seen::{Seen, SEEN_BYTES};
use crate::session::{self, Part};
use crate::prices::Prices;
use crate::span::{f, schema, Fields, DOC_COMMIT, DOC_SCORE, DOC_SESSION, DOC_TRACE, SCHEMA_VERSION};
use crate::trace::{committed_facts, next_trace_num, trace_doc, trace_nums, trace_nums_counted, Running, Source, SpanFact, Summary, KEPT_PREVIEW_CHARS};
use crate::wal::{Appended, Bad, Op, OpRef, Place, ReadBack, Record, Ref, Replayed, Wal, DAMAGED};
use crate::bulk::Bulk;
use crate::one_span::{OneSpan, DELETE_BYTES};
use crate::{switch, tokenizer, Error, Result, Score, Span};

mod delete;
mod known;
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
    /// - less than about 1.4 GB, with the other options as they are (about 1.2 GB with `pieces: false`)
