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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, Query, TermQuery, TermSetQuery};
use tantivy::schema::IndexRecordOption;
use tantivy::store::{Compressor, ZstdCompressor};
use tantivy::schema::Value;
use tantivy::directory::{Directory, RamDirectory, WatchCallback, WatchHandle};
use tantivy::index::{IndexMeta, SegmentComponent};
use tantivy::{Executor, Index, IndexReader, IndexSettings, IndexSortByField, IndexWriter, Order, ReloadPolicy, Searcher, TantivyDocument, Term};

use crate::dir::{IndexDir, Pinned};
use crate::merge::{committed_of, newest_time, Cap, CappedMerges, Committed, TimeOf};
use crate::rollup::{self, Delta, RowKey, Totals};
use crate::session::{self, Part};
use crate::span::{f, schema, Fields, DOC_COMMIT, DOC_SCORE, DOC_TRACE, SCHEMA_VERSION};
use crate::trace::{committed_facts, next_trace_num, session_of, summarize, trace_doc, trace_nums, SpanFact};
use crate::wal::{Op, OpRef, Wal};
use crate::{tokenizer, Error, Result, Score, Span};

/// Doc store compression. Chosen when the store is created; it cannot change later.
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

#[derive(Clone, Debug)]
pub struct Options {
    pub durability: Durability,
    /// Commit this long after the first write that is not yet committed, so new spans become searchable on
    /// their own. None: no timer. The store then commits when `commit` is called, and when `max_queued_bytes`
    /// of spans are indexed but not committed.
    pub commit_interval: Option<Duration>,
    /// `write` waits when this many bytes of spans are accepted but not yet indexed (a queued span counts its
    /// text plus 4 KB). Also, a commit is made when this many bytes are handed to the index but not yet
    /// committed (a span counts its text plus `FACT_BYTES`). Together they bound the memory of the write path to
    /// about 2 to 3 times this value plus `writer_heap_bytes`.
    pub max_queued_bytes: usize,
    /// Memory the writer may use before it flushes a segment. Not a hard cap on process memory (F9).
    pub writer_heap_bytes: usize,
    /// Threads that build the index. More threads write faster on many-core machines.
    pub indexing_threads: usize,
    pub compression: Compression,
    /// Keep every segment sorted by trace, so the spans of a trace sit together on disk even when many traces
    /// are written at the same time. Costs write and merge speed. Chosen when the store is created.
    pub cluster_by_trace: bool,
    /// A segment with more span text than this is not merged again, and no merge makes a segment of more than
    /// twice this size (`merge.rs`). Bigger segments make queries a little faster and merges much more costly.
    pub final_segment_bytes: u64,
    /// How many spans of recently written traces the writer remembers (about 200 bytes each). A commit rebuilds
    /// the summary of each trace it touched; for a remembered trace it does not read the index to do so.
    pub trace_cache_spans: usize,
    /// Open without a writer. Many read-only processes can open one store; they see new commits within ~0.5 s.
    pub read_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            durability: Durability::Disk,
            commit_interval: Some(Duration::from_millis(500)),
            max_queued_bytes: 256 << 20,
            writer_heap_bytes: 256 << 20,
            indexing_threads: 1,
            // zstd(3): 17 to 29% less disk than LZ4 on the benchmark, same query times (FINDINGS F15).
            compression: Compression::Zstd(3),
            cluster_by_trace: false,
            final_segment_bytes: 1 << 30,
            trace_cache_spans: 500_000,
            read_only: false,
        }
    }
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
}

/// Spans of one trace written since the last commit.
#[derive(Default)]
struct PendingTrace {
    facts: Vec<SpanFact>,
    /// Span ids written with `upsert`: their versions in the index are gone after the commit.
    replaced: HashSet<String>,
    /// The trace was deleted since the last commit: nothing in the index counts.
    reset: bool,
    /// The summary in the traces index may not match the spans (`repair`): delete it even if no span is left.
    stale: bool,
    /// The trace's number (`Writer::number`). 0: not given yet.
    num: u64,
    /// The trace had no summary in the index when it got its number, so no span there either.
    new: bool,
}

/// The facts of the spans in the index, for recently written traces. Always equal to what the last commit holds.
#[derive(Default)]
struct FactCache {
    traces: HashMap<String, Cached>,
    spans: usize,
    clock: u64,
}

struct Cached {
    facts: Vec<SpanFact>,
    num: u64,
    used: u64,
}

impl FactCache {
    fn put(&mut self, trace_id: String, facts: Vec<SpanFact>, num: u64) {
        self.clock += 1;
        self.spans += facts.len();
        if let Some(old) = self.traces.insert(trace_id, Cached { facts, num, used: self.clock }) {
            self.spans -= old.facts.len();
        }
    }
    fn take(&mut self, trace_id: &str) -> Option<Vec<SpanFact>> {
        let c = self.traces.remove(trace_id)?;
        self.spans -= c.facts.len();
        Some(c.facts)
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
const TRACES_DIR: &str = "traces";

/// Memory of the traces index writer. Summaries and scores are small documents.
const TRACES_HEAP_BYTES: usize = 64 << 20;
/// What a span handed to the index holds in memory until the next commit, besides its text: its summary fact.
/// The 4 KB a queued span counts also covers its document, which the index takes over when the span is applied.
/// Counting those 4 KB here too made bulk loads of 1 KB spans commit five times too often (FINDINGS F21).
const FACT_BYTES: usize = 512;

/// Both indexes at one commit. The writer puts a new pair here after it reloaded both, and a read-only store after
/// it loaded both at one commit (`Follow`), so a query that reads both (a join, a sum with rows and spans) never
/// mixes two commits (ANU-27).
type Snapshot = Arc<Mutex<(Searcher, Searcher)>>;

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
}

/// For tests only.
#[doc(hidden)]
pub mod testing {
    /// Abort the process between the two commits of a store commit.
    pub static ABORT_BETWEEN_COMMITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// How long a read-only store waits for both indexes to reach one commit, in ms (`Follow`).
    pub static READ_WAIT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(10_000);
}

/// A write, ready for the index: validated, documents built.
enum Prepared {
    Spans { replace: bool, items: Vec<(String, SpanFact, u64, TantivyDocument)> },
    Scores(Vec<(Term, TantivyDocument)>),
    DeleteTrace(String),
}

enum Msg {
    Op { seq: u64, bytes: usize, op: Prepared },
    /// Commit everything before this message, then answer.
    Flush(mpsc::SyncSender<Result<u64>>),
    /// Commit, wait for merges, answer, stop.
    Close(mpsc::SyncSender<Result<()>>),
}

/// Shared by the callers and the writer thread.
#[derive(Default)]
struct Shared {
    /// Bytes of spans accepted but not yet indexed.
    queued: Mutex<usize>,
    space: Condvar,
    /// The first error of the writer thread. After it, every write and commit fails with this text.
    failed: Mutex<Option<String>>,
}

/// The writer thread's state. It owns the index writers: no lock is held while it indexes or commits.
struct Writer {
    /// Spans.
    index: IndexWriter,
    /// Trace summaries, scores and the commit record.
    traces: IndexWriter,
    fields: Fields,
    reader: IndexReader,
    treader: IndexReader,
    snap: Snapshot,
    wal: Arc<Mutex<Wal>>,
    pending: HashMap<String, PendingTrace>,
    cache: FactCache,
    /// Span text bytes and spans written since open: the average span size sets the merge limit.
    text_bytes: u64,
    spans: u64,
    merge_limit_docs: usize,
    /// The newest span time of each span segment, for the merge rule (`merge.rs`). Kept across rule changes.
    span_time: TimeOf,
    /// All committed span segments, for the same rule.
    span_segments: Committed,
    /// Number of the last write-log record applied, and of the last one committed.
    applied_seq: u64,
    committed_seq: u64,
    last_opstamp: u64,
    dirty: bool,
    /// Bytes of spans handed to the index since the last commit: text plus `FACT_BYTES` per span.
    uncommitted_bytes: usize,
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
    opts: Options,
}

impl Writer {
    /// Tantivy limits merges by document count. Spans go from 1 KB to many MB, so we turn our byte limit into a
    /// document count from the average span size seen so far.
    fn update_merge_policy(&mut self) {
        let avg = (self.text_bytes / self.spans.max(1)).max(1);
        let docs = (self.opts.final_segment_bytes / avg).clamp(1_000, 10_000_000) as usize;
        // Only when it moved by more than a quarter: the policy is swapped under a lock.
        if docs.abs_diff(self.merge_limit_docs) > self.merge_limit_docs / 4 {
            // Segments over `docs` are done; replaced spans leave deleted documents, and a third dead merges again.
            self.index.set_merge_policy(Box::new(CappedMerges::new(Cap::Docs(2 * docs), self.span_time.clone(), self.span_segments.clone())));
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
            if p.num == 0 {
                match self.cache.traces.get(id) {
                    Some(c) => p.num = c.num,
                    None => unknown.push(id),
                }
            }
        }
        if unknown.is_empty() {
            return Ok(());
        }
        unknown.sort_unstable();
        unknown.dedup();
        let found = trace_nums(&self.treader.searcher(), self.fields.tr_id, &unknown)?;
        // After a crash between the two commits (`repair`), a trace can have spans and no summary: the delete of
        // the trace reached the traces index, not the span index. Its number is then on its spans.
        let orphans: Vec<&str> = unknown.iter().copied().filter(|id| !found.contains_key(*id) && self.pending[*id].stale).collect();
        let on_spans = if orphans.is_empty() { HashMap::new() } else { trace_nums(&self.reader.searcher(), self.fields.trace_id, &orphans)? };
        for id in unknown {
            let p = self.pending.get_mut(id).expect("entry made above");
            match found.get(id).or_else(|| on_spans.get(id)) {
                Some(n) => p.num = *n,
                None => {
                    (p.num, p.new) = (self.next_num, !p.stale);
                    self.next_num += 1;
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, op: Prepared) -> Result<()> {
        self.dirty = true;
        match op {
            Prepared::Spans { replace, items } => {
                self.number(items.iter().map(|(id, ..)| id.as_str()))?;
                for (trace_id, fact, text, mut doc) in items {
                    self.text_bytes += text;
                    self.spans += 1;
                    self.uncommitted_bytes += text as usize + FACT_BYTES;
                    let p = self.pending.get_mut(&trace_id).expect("numbered above");
                    doc.add_u64(self.fields.trace_num, p.num);
                    if replace {
                        let before = p.facts.len();
                        p.facts.retain(|x| x.span_id != fact.span_id);
                        // No delete when the span is surely new: not written since the last commit, and its trace
                        // is either remembered without it or was deleted in this commit. A delete costs a lookup
                        // in every segment at commit time, and most upserts are the first write of a span.
                        // ponytail: linear scan of the trace's spans per upsert; a set per trace if traces get huge.
                        let in_index = !p.reset
                            && self.cache.traces.get(&trace_id).is_none_or(|c| c.facts.iter().any(|x| x.span_id == fact.span_id));
                        if before != p.facts.len() || in_index {
                            p.replaced.insert(fact.span_id.clone());
                            let key: Vec<Box<dyn Query>> = vec![
                                Box::new(TermQuery::new(Term::from_field_text(self.fields.trace_id, &trace_id), IndexRecordOption::Basic)),
                                Box::new(TermQuery::new(Term::from_field_text(self.fields.span_id, &fact.span_id), IndexRecordOption::Basic)),
                            ];
                            self.index.delete_query(Box::new(BooleanQuery::intersection(key)))?;
                        }
                    }
                    p.facts.push(fact);
                    self.index.add_document(doc)?;
                }
            }
            Prepared::Scores(docs) => {
                for (key, doc) in docs {
                    self.score_keys.push(key.value().as_str().unwrap_or_default().to_string());
                    self.traces.delete_term(key);
                    self.traces.add_document(doc)?;
                }
            }
            Prepared::DeleteTrace(trace_id) => {
                // spans in one index; summary and scores in the other
                self.index.delete_term(Term::from_field_text(self.fields.trace_id, &trace_id));
                self.traces.delete_term(Term::from_field_text(self.fields.trace_id, &trace_id));
                self.pending.insert(trace_id, PendingTrace { reset: true, ..Default::default() });
            }
        }
        Ok(())
    }

    /// The last commit stopped between its two commits: the traces index has it, the span index does not. Take it
    /// back in the traces index with its commit record: the scores it wrote go, the scores it replaced or deleted
    /// come back, and the summaries and saved sums it changed are computed again from the spans. Then commit the
    /// traces index alone, so both indexes hold the same commit. The write log (if on) applies it again after.
    fn repair(&mut self) -> Result<()> {
        let s = self.treader.searcher();
        let q = TermQuery::new(Term::from_field_u64(self.fields.doc_type, DOC_COMMIT), IndexRecordOption::Basic);
        for addr in s.search(&q, &DocSetCollector)? {
            let doc: TantivyDocument = s.doc(addr)?;
            let Some(text) = doc.get_first(self.fields.cm_undo).and_then(|v| v.as_str()) else { continue };
            let undo: Undo = serde_json::from_str(text).map_err(|e| refuse(format!("the last commit record cannot be read: {e}")))?;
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
        self.commit_inner(true)?;
        Ok(())
    }

    fn commit(&mut self) -> Result<u64> {
        let res = self.commit_inner(false);
        if res.is_err() {
            // They may no longer match the index: read from the index again.
            self.cache = FactCache::default();
            self.rows.clear();
        }
        res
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

    /// `traces_only`: commit the traces index alone (`repair`).
    fn commit_inner(&mut self, traces_only: bool) -> Result<u64> {
        self.update_merge_policy();
        let touched: Vec<String> = self.pending.keys().cloned().collect();
        self.number(touched.iter().map(String::as_str))?; // traces marked by `repair` have no number yet
        // Rebuild the summary of every trace touched since the last commit: the spans in the index, minus the
        // replaced ones, plus the new ones. And move the saved sums by the same spans.
        let pending = std::mem::take(&mut self.pending);
        let deleted: Vec<&str> = pending.iter().filter(|(_, p)| p.reset).map(|(id, _)| id.as_str()).collect();
        // Facts of the spans in the index come from the cache, or else from the index itself.
        let mut ids: Vec<&str> =
            pending.iter().filter(|(id, p)| !p.new && !self.cache.traces.contains_key(*id)).map(|(id, _)| id.as_str()).collect();
        ids.sort_unstable();
        let mut stored = committed_facts(&self.reader.searcher(), &self.fields, &ids)?;
        let mut now: Vec<(String, Vec<SpanFact>, u64)> = Vec::with_capacity(pending.len());
        let mut deltas: HashMap<RowKey, Delta> = HashMap::new();
        // Sessions whose rows change: of every touched trace before (its summary in the last commit equals the one
        // of its committed facts) and after, and those `repair` names. New summaries by session.
        let mut sessions = std::mem::take(&mut self.repaired_sessions);
        let mut parts: HashMap<String, Vec<Part>> = HashMap::new();
        for (trace_id, p) in &pending {
            let committed = self.cache.take(trace_id).or_else(|| stored.remove(trace_id)).unwrap_or_default();
            sessions.extend(session_of(&committed));
            for x in committed.iter().filter(|x| p.reset || p.replaced.contains(&x.span_id)) {
                deltas.entry(RowKey::of(x)).or_default().add(x, -1);
            }
            for x in &p.facts {
                deltas.entry(RowKey::of(x)).or_default().add(x, 1);
            }
            let old = if p.reset { vec![] } else { committed };
            if !old.is_empty() || p.stale {
                self.traces.delete_term(Term::from_field_text(self.fields.tr_id, trace_id)); // the summary of the last commit
            }
            let mut all: Vec<SpanFact> = old.into_iter().filter(|x| !p.replaced.contains(&x.span_id)).collect();
            all.extend(p.facts.iter().cloned());
            if !all.is_empty() {
                let sm = summarize(&all);
                self.traces.add_document(trace_doc(&self.fields, trace_id, p.num, &sm))?;
                if let Some(id) = &sm.session {
                    sessions.insert(id.clone());
                    parts.entry(id.clone()).or_default().push(Part::of(trace_id, &sm));
                }
                now.push((trace_id.clone(), all, p.num));
            }
        }
        if !sessions.is_empty() {
            // The summaries of touched traces in the last commit are replaced: leave them out by number.
            let skip: HashSet<u64> = pending.values().map(|p| p.num).collect();
            for (id, row) in session::rebuild(&self.treader.searcher(), &self.fields, &sessions, &skip, parts)? {
                self.traces.delete_term(Term::from_field_text(self.fields.ss_id, &id));
                if let Some(doc) = row {
                    self.traces.add_document(doc)?;
                }
            }
        }
        let rows = self.write_rows(deltas)?;
        // The two indexes commit one after the other: traces first, then spans. A crash between them leaves the
        // traces index one commit ahead. Its commit record says what that commit changed, so that `open` can take
        // it back (`repair`).
        let undo = if traces_only {
            Undo::default() // after it, the traces index holds the same commit as the spans
        } else {
            let score_keys = std::mem::take(&mut self.score_keys);
            let old_scores = self.scores_now(&score_keys, &deleted)?;
            Undo { traces: touched, rows: rows.iter().map(|(k, _)| k.term()).collect(), score_keys, old_scores, sessions: sessions.into_iter().collect() }
        };
        self.traces.delete_term(Term::from_field_u64(self.fields.doc_type, DOC_COMMIT));
        let mut record = TantivyDocument::default();
        record.add_u64(self.fields.doc_type, DOC_COMMIT);
        record.add_text(self.fields.cm_undo, serde_json::to_string(&undo).map_err(std::io::Error::other)?);
        self.traces.add_document(record)?;
        let seq = self.applied_seq;
        let payload = serde_json::to_string(&CommitInfo { format: "magpie".into(), schema_version: SCHEMA_VERSION, wal_seq: seq }).unwrap();
        let mut prepared = self.traces.prepare_commit()?;
        prepared.set_payload(&payload);
        prepared.commit()?;
        if testing::ABORT_BETWEEN_COMMITS.load(std::sync::atomic::Ordering::Relaxed) {
            std::process::abort();
        }
        if !traces_only {
            let mut prepared = self.index.prepare_commit()?;
            prepared.set_payload(&payload);
            self.last_opstamp = prepared.commit()?;
            self.reader.reload()?;
        }
        self.treader.reload()?;
        *self.snap.lock().unwrap() = (self.reader.searcher(), self.treader.searcher());
        self.committed_seq = seq;
        self.dirty = false;
        self.uncommitted_bytes = 0;
        self.wal.lock().unwrap().committed(seq)?; // the log up to here is no longer needed
        for (trace_id, facts, num) in now {
            self.cache.put(trace_id, facts, num);
        }
        self.cache.shrink(self.opts.trace_cache_spans);
        if self.rows.len() + rows.len() > ROW_CACHE {
            self.rows.clear(); // ponytail: forget all; an LRU if lookups of saved rows show up in commit time
        }
        for (k, t) in rows {
            match t.count {
                0 => self.rows.remove(&k),
                _ => self.rows.insert(k, t),
            };
        }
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

    /// The writer thread: applies writes in order, commits on the timer and on request.
    fn run(mut self, rx: mpsc::Receiver<Msg>, shared: Arc<Shared>) {
        let fail = |shared: &Shared, e: &Error| {
            shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
        };
        let failed = |shared: &Shared| shared.failed.lock().unwrap().clone().map(|m| refuse(format!("the store's writer failed earlier: {m}")));
        let mut deadline: Option<Instant> = None;
        loop {
            let msg = match deadline {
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
                Some(Msg::Op { seq, bytes, op }) => {
                    if shared.failed.lock().unwrap().is_none() {
                        if let Err(e) = self.apply(op) {
                            fail(&shared, &e);
                        }
                        self.applied_seq = seq;
                    }
                    *shared.queued.lock().unwrap() -= bytes;
                    shared.space.notify_all();
                    if deadline.is_none() {
                        deadline = self.opts.commit_interval.map(|iv| Instant::now() + iv);
                    }
                    // Commit now if the timer ran out (under steady load the queue is never empty, so the
                    // wait above never times out), or if this much is handed to the index and not committed:
                    // the index queues documents by count, not by bytes, and only a commit drains it. While
                    // the commit runs, the queue fills and `write` waits. That is the memory bound.
                    let due = deadline.is_some_and(|d| Instant::now() >= d);
                    if (due || self.uncommitted_bytes >= self.opts.max_queued_bytes) && shared.failed.lock().unwrap().is_none() {
                        if let Err(e) = self.commit() {
                            fail(&shared, &e);
                        }
                        deadline = None;
                    }
                }
                None => {
                    // the commit timer
                    if let Err(e) = self.commit() {
                        fail(&shared, &e);
                    }
                    deadline = None;
                }
                Some(Msg::Flush(ack)) => {
                    let res = match failed(&shared) {
                        Some(e) => Err(e),
                        None if self.dirty => self.commit().inspect_err(|e| fail(&shared, e)),
                        None => Ok(self.last_opstamp),
                    };
                    deadline = None;
                    let _ = ack.send(res);
                }
                Some(Msg::Close(ack)) => {
                    let mut res = match failed(&shared) {
                        Some(e) => Err(e),
                        None if self.dirty => self.commit().map(|_| ()),
                        None => Ok(()),
                    };
                    if let Err(e) = self.index.wait_merging_threads() {
                        res = res.and(Err(e.into()));
                    }
                    if let Err(e) = self.traces.wait_merging_threads() {
                        res = res.and(Err(e.into()));
                    }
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
        let _ = self.index.wait_merging_threads();
        let _ = self.traces.wait_merging_threads();
    }
}

fn new_index_writer(index: &Index, threads: usize, heap_bytes: usize) -> Result<IndexWriter> {
    // With one thread (D4), spans stay in arrival order, so the spans of a trace written together sit together.
    let w: IndexWriter = index.writer_with_num_threads(threads.max(1), heap_bytes)?;
    // Use up one operation number. Tantivy 0.27 gives the first operation of a new writer the SAME number as
    // the last commit (`Stamper::new(committed)` + `fetch_add`). A merge then treats segments whose deletes are
    // "up to date as of that number" as done (`advance_deletes` returns early), so if that first operation is a
    // delete, it is never applied to the merged segment: a replaced span comes back. Found by the crash test
    // (first write after a reopen is a replayed upsert) and, earlier, after a rollback. This delete matches no
    // document; it only takes the number.
    let no_such_type = Term::from_field_u64(index.schema().get_field(crate::span::f::DOC_TYPE)?, u64::MAX);
    w.delete_term(no_such_type);
    Ok(w)
}

/// Deletes the files of a commit that did not finish (a crash): segment files that the last commit does not name.
/// Tantivy deletes them only after the next commit, and that commit can need the same name and fail: a delete file
/// is `<segment>.<opstamp>.del`, and after a crash the same opstamps come again (found by `magpie-stress crash`).
/// Call it with the index writer open, so no other writer runs.
fn remove_unfinished(index: &Index, dir: &Path) -> Result<()> {
    use tantivy::Directory as _;
    // Readers hold this lock while they open the segments of a meta.json; Tantivy's own clean-up takes it too.
    let _lock = index.directory().acquire_lock(&tantivy::directory::META_LOCK).map_err(tantivy::TantivyError::from)?;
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

/// The write-log number in a commit payload. Refuses another format or schema version.
fn payload_seq(payload: &str, what: &str) -> Result<u64> {
    let info: CommitInfo = serde_json::from_str(payload).map_err(|_| refuse(format!("{what}: not a magpie store")))?;
    if info.format != "magpie" || info.schema_version != SCHEMA_VERSION {
        return Err(refuse(format!("{what}: format {} schema {}, this build reads magpie schema {SCHEMA_VERSION}", info.format, info.schema_version)));
    }
    Ok(info.wal_seq)
}

/// The write-log number of the commit in a `meta.json`. None: no commit of ours yet (a new index).
fn commit_seq(meta: &[u8], what: &str) -> Result<Option<u64>> {
    #[derive(Deserialize)]
    struct Meta {
        payload: Option<String>,
    }
    let m: Meta = serde_json::from_slice(meta).map_err(|e| refuse(format!("{what}: meta.json cannot be read: {e}")))?;
    m.payload.map(|p| payload_seq(&p, what)).transpose()
}

fn check_schema(index: &Index, what: &str) -> Result<()> {
    if serde_json::to_value(index.schema()).ok() != serde_json::to_value(schema()).ok() {
        return Err(refuse(format!("{what}: the schema on disk is not the schema of this build")));
    }
    Ok(())
}

/// Opens one of the two indexes of a store for its writer (`i`: 0 spans, 1 traces). Returns it and the
/// write-log number of its last commit (None: no commit of ours yet).
fn open_index(dir: &Path, commits: &Arc<Commits>, i: usize) -> Result<(Index, Option<u64>)> {
    let index = Index::open(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i))?;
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

/// Called only when the folder has no index yet (no meta.json).
fn create_index(dir: &Path, opts: &Options, sort_by_trace: bool, commits: &Arc<Commits>, i: usize) -> Result<Index> {
    fs::create_dir_all(dir)?;
    let settings = IndexSettings {
        docstore_compression: match opts.compression {
            Compression::Lz4 => Compressor::Lz4,
            Compression::Zstd(level) => Compressor::Zstd(ZstdCompressor { compression_level: Some(level) }),
        },
        sort_by_field: sort_by_trace.then(|| IndexSortByField { field: crate::span::f::TRACE_ID.into(), order: Order::Asc }),
        ..IndexSettings::default()
    };
    Ok(Index::builder().schema(schema()).settings(settings).open_or_create(IndexDir::open(dir).map_err(tantivy::TantivyError::from)?.telling(commits, i))?)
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

/// Both indexes at one commit: what a reader needs to open the store as of that commit, and what an uploader copies
/// (docs/S3.md). Given by `Store::on_commit`.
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
    pub fn files(&self) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for (meta, sub) in [(&self.spans_meta, Path::new("")), (&self.traces_meta, Path::new(TRACES_DIR))] {
            let ram = RamDirectory::create();
            ram.atomic_write(Path::new("meta.json"), meta)?;
            out.extend(live_files(&Index::open(ram)?.load_metas()?).into_iter().map(|f| sub.join(f)));
        }
        Ok(out)
    }
}

type Hook = Box<dyn Fn(&CommitPoint) + Send + Sync>;

/// The last `meta.json` that each index of a writer wrote, the last pair at one commit, and the hook
/// (`Store::on_commit`). Both folders tell it of each `meta.json` they write (`IndexDir::telling`): at a commit,
/// and when a merge changes the segment list (same commit, other files).
#[derive(Default)]
pub(crate) struct Commits(Mutex<CommitsInner>);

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
    /// The two `meta.json` of the snapshot, and the files they name.
    at: Mutex<([Vec<u8>; 2], [Vec<PathBuf>; 2])>,
    /// Read the end of every new file in parallel before Tantivy opens it (`prefetch_tails`).
    prefetch: bool,
    what: String,
}

fn read_wait() -> Duration {
    Duration::from_millis(testing::READ_WAIT_MS.load(Relaxed))
}

impl Follow {
    /// The newest `meta.json` of both indexes, if they are at one commit.
    fn newest(dirs: &[Pinned; 2], what: &str) -> Result<Option<[Vec<u8>; 2]>> {
        // Spans first: the traces index commits first, so it is then at the same commit or ahead.
        let spans = dirs[0].newest().map_err(tantivy::TantivyError::from)?;
        let traces = dirs[1].newest().map_err(tantivy::TantivyError::from)?;
        match (commit_seq(&spans, what)?, commit_seq(&traces, what)?) {
            (Some(a), Some(b)) if a == b => Ok(Some([spans, traces])),
            (Some(_), Some(_)) => Ok(None),
            _ => Err(refuse(format!("{what}: the store has no commit yet"))),
        }
    }

    fn apart(what: &str) -> Error {
        refuse(format!(
            "{what}: the two indexes stayed at different commits for {:?}: a writer is between its two commits, or stopped there (opening the writer repairs it)",
            read_wait()
        ))
    }

    /// Opens both indexes at the newest commit that both hold. Waits up to `read_wait()` for one.
    fn open(spans: Box<dyn Directory>, traces: Box<dyn Directory>, what: String, prefetch: bool) -> Result<Follow> {
        let dirs = [Pinned::new(spans), Pinned::new(traces)];
        let deadline = Instant::now() + read_wait();
        let mut indexes: Option<[Index; 2]> = None;
        loop {
            let err = match Self::newest(&dirs, &what)? {
                None => Self::apart(&what),
                Some(metas) => {
                    for (d, m) in dirs.iter().zip(&metas) {
                        d.pin(m);
                    }
                    let ix = match &indexes {
                        Some(ix) => ix.clone(),
                        None => {
                            let ix = [Index::open(dirs[0].clone())?, Index::open(dirs[1].clone())?];
                            for i in &ix {
                                check_schema(i, &what)?;
                                i.tokenizers().register(tokenizer::NAME, tokenizer::analyzer());
                            }
                            indexes = Some(ix.clone());
                            ix
                        }
                    };
                    let files = [live_files(&ix[0].load_metas()?), live_files(&ix[1].load_metas()?)];
                    if prefetch {
                        prefetch_tails(&Self::new_files(&dirs, &files, &[vec![], vec![]]));
                    }
                    let opened = (|| -> Result<[IndexReader; 2]> {
                        let r = |i: &Index| i.reader_builder().reload_policy(ReloadPolicy::Manual).try_into();
                        Ok([r(&ix[0])?, r(&ix[1])?])
                    })();
                    match opened {
                        Ok(readers) => {
                            let snap = Arc::new(Mutex::new((readers[0].searcher(), readers[1].searcher())));
                            return Ok(Follow { dirs, indexes: ix, readers, snap, at: Mutex::new((metas, files)), prefetch, what });
                        }
                        Err(e) => e, // a merge of the writer may have deleted a file of this commit already: again
                    }
                }
            };
            if Instant::now() >= deadline {
                return Err(err);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Files of `files` that `had` does not name.
    fn new_files<'a>(dirs: &'a [Pinned; 2], files: &'a [Vec<PathBuf>; 2], had: &[Vec<PathBuf>; 2]) -> Vec<(&'a Pinned, &'a PathBuf)> {
        (0..2).flat_map(|i| files[i].iter().filter(move |f| had[i].binary_search(f).is_err()).map(move |f| (&dirs[i], f))).collect()
    }

    /// Moves both indexes to the newest commit that both hold. Waits up to `read_wait()` while they are apart; then
    /// fails and keeps the commit it has.
    fn reload(&self) -> Result<()> {
        let mut at = self.at.lock().unwrap(); // one reload at a time: the two folder watches, `refresh`
        let deadline = Instant::now() + read_wait();
        loop {
            let err = match Self::newest(&self.dirs, &self.what)? {
                None => Self::apart(&self.what),
                Some(metas) if metas == at.0 => return Ok(()),
                Some(metas) => match self.load(&metas, &at.1) {
                    Ok(files) => {
                        *at = (metas, files);
                        return Ok(());
                    }
                    Err(e) => e, // a merge may have deleted a file of this commit already: again
                },
            };
            if Instant::now() >= deadline {
                return Err(err);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Opens both indexes at these `meta.json` and makes them the snapshot. Returns the files they name.
    fn load(&self, metas: &[Vec<u8>; 2], had: &[Vec<PathBuf>; 2]) -> Result<[Vec<PathBuf>; 2]> {
        for (d, m) in self.dirs.iter().zip(metas) {
            d.pin(m);
        }
        let files = [live_files(&self.indexes[0].load_metas()?), live_files(&self.indexes[1].load_metas()?)];
        if self.prefetch {
            prefetch_tails(&Self::new_files(&self.dirs, &files, had));
        }
        for r in &self.readers {
            r.reload()?;
        }
        // Only now: until both reloaded, queries keep the old pair.
        *self.snap.lock().unwrap() = (self.readers[0].searcher(), self.readers[1].searcher());
        Ok(files)
    }

    /// Bytes of the files of the snapshot, from the folders' file lengths (on S3: the sizes in the manifest).
    fn bytes(&self) -> u64 {
        let at = self.at.lock().unwrap();
        let metas: u64 = at.0.iter().map(|m| m.len() as u64).sum();
        metas + (0..2).flat_map(|i| at.1[i].iter().map(move |f| (i, f))).filter_map(|(i, f)| self.dirs[i].get_file_handle(f).ok()).map(|h| h.len() as u64).sum::<u64>()
    }
}

/// A trace store in one directory. One writer per directory (enforced by a lock file); any number of readers.
pub struct Store {
    /// Spans.
    pub(crate) index: Index,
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
    /// None: opened on folders (`open_on`).
    path: Option<PathBuf>,
}

/// The caller's side of the writer: the log, the queue to the writer thread, and the thread itself.
struct Front {
    /// Held while a record gets its number and enters the queue, so the queue is in record order.
    wal: Arc<Mutex<Wal>>,
    tx: Mutex<Option<mpsc::Sender<Msg>>>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    durability: Durability,
    max_queued_bytes: usize,
}

fn refuse(msg: String) -> Error {
    Error::Io(std::io::Error::other(msg))
}

/// Threads for queries that visit many documents in many segments.
fn search_executor() -> Result<Executor> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    Ok(Executor::multi_thread(threads, "magpie-search-")?)
}

impl Store {
    pub fn open(path: impl AsRef<Path>, opts: Options) -> Result<Store> {
        let path = path.as_ref().to_path_buf();
        let tpath = path.join(TRACES_DIR);
        if opts.read_only {
            if !path.join("meta.json").exists() {
                return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", path.display()))));
            }
            if !tpath.join("meta.json").exists() {
                return Err(refuse(format!("{}: the traces index is missing", path.display())));
            }
            let dir = |p: &Path| -> Result<Box<dyn Directory>> { Ok(Box::new(IndexDir::open(p).map_err(tantivy::TantivyError::from)?)) };
            return Store::read_only(dir(&path)?, dir(&tpath)?, Some(path));
        }
        let commits = Arc::new(Commits::default());
        // Write-log number of the last commit of each index. None: no commit of ours yet (a new store, or a crash
        // between creating it and the first commit).
        let (index, span_seq) = if path.join("meta.json").exists() {
            open_index(&path, &commits, 0)?
        } else {
            (create_index(&path, &opts, opts.cluster_by_trace, &commits, 0)?, None)
        };
        let (tindex, trace_seq) = if tpath.join("meta.json").exists() {
            open_index(&tpath, &commits, 1)?
        } else if span_seq.is_none() {
            (create_index(&tpath, &opts, false, &commits, 1)?, None)
        } else {
            return Err(refuse(format!("{}: the traces index is missing", path.display())));
        };
        let fresh = span_seq.is_none();
        let (span_seq, trace_seq) = (span_seq.unwrap_or(0), trace_seq.unwrap_or(0));
        // The traces index commits first, so it is never behind.
        if trace_seq < span_seq {
            return Err(refuse(format!("{}: the traces index is behind the spans (commit {trace_seq} < {span_seq})", path.display())));
        }
        for i in [&index, &tindex] {
            i.tokenizers().register(tokenizer::NAME, tokenizer::analyzer());
        }
        let fields = Fields::new(&index.schema())?;
        let reader: IndexReader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        let treader: IndexReader = tindex.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        let snap: Snapshot = Arc::new(Mutex::new((reader.searcher(), treader.searcher())));
        let front = {
            let (wal, replay) = Wal::open(&path, span_seq, opts.durability == Durability::Disk)?;
            let wal = Arc::new(Mutex::new(wal));
            let traces = new_index_writer(&tindex, 1, TRACES_HEAP_BYTES)?;
            let spans = new_index_writer(&index, opts.indexing_threads, opts.writer_heap_bytes)?;
            remove_unfinished(&tindex, &tpath)?;
            remove_unfinished(&index, &path)?;
            // Segments of at most 1/8 of all summaries: the trace list and the joins run on 8 threads (F21).
            traces.set_merge_policy(Box::new(CappedMerges::new(Cap::Share(8), newest_time(tindex.clone(), f::TR_STARTED_AT), committed_of(tindex.clone()))));
            let mut w = Writer {
                index: spans,
                traces,
                fields,
                reader: reader.clone(),
                treader: treader.clone(),
                snap: snap.clone(),
                wal: wal.clone(),
                pending: HashMap::new(),
                cache: FactCache::default(),
                text_bytes: 0,
                spans: 0,
                merge_limit_docs: 0,
                span_time: newest_time(index.clone(), f::STARTED_AT),
                span_segments: committed_of(index.clone()),
                applied_seq: span_seq,
                committed_seq: span_seq,
                last_opstamp: 0,
                dirty: false,
                uncommitted_bytes: 0,
                next_num: next_trace_num(&treader.searcher())?,
                rows: HashMap::new(),
                repaired_rows: HashMap::new(),
                repaired_sessions: BTreeSet::new(),
                score_keys: Vec::new(),
                opts: opts.clone(),
            };
            w.update_merge_policy();
            // Before the thread starts: a crash between the two commits of the last commit is repaired, the
            // format version goes on disk (new store), and what the log holds beyond the last commit is applied
            // again (after a crash).
            if trace_seq > span_seq {
                w.repair()?;
            }
            let replayed = !replay.is_empty();
            for (seq, op) in replay {
                let op = match op {
                    Op::Spans { replace, spans } => prepare_spans(&fields, spans, replace)?.1,
                    Op::Scores(scores) => Prepared::Scores(scores.into_iter().map(|s| fields.score_to_doc(s)).collect::<Result<_>>()?),
                    Op::DeleteTrace(id) => Prepared::DeleteTrace(id),
                };
                w.apply(op)?;
                w.applied_seq = seq;
            }
            if fresh || replayed {
                w.commit()?;
            }
            *snap.lock().unwrap() = (reader.searcher(), treader.searcher());
            let (tx, rx) = mpsc::channel();
            let shared = Arc::new(Shared::default());
            let for_thread = shared.clone();
            let thread = std::thread::Builder::new().name("magpie-writer".into()).spawn(move || w.run(rx, for_thread))?;
            Some(Front {
                wal,
                tx: Mutex::new(Some(tx)),
                shared,
                thread: Mutex::new(Some(thread)),
                durability: opts.durability,
                max_queued_bytes: opts.max_queued_bytes,
            })
        };
        Ok(Store {
            index,
            tindex,
            fields,
            front,
            commits: Some(commits),
            follow: None,
            _watches: vec![],
            snap,
            executor: search_executor()?,
            path: Some(path),
        })
    }

    /// Opens a store read-only on two Tantivy folders: its span index (the store folder) and its traces index
    /// (`traces/`). For a store on S3, folders that read files by range (docs/S3.md). Such a store does not watch
    /// its folders: `refresh` moves it to the newest commit. Before Tantivy opens the segments of a commit, the end
    /// of each of their files is read, all files at once. Waits up to 10 s if the two indexes are at different
    /// commits (a writer between its two commits), then fails.
    pub fn open_on(spans: impl Directory, traces: impl Directory) -> Result<Store> {
        Store::read_only(Box::new(spans), Box::new(traces), None)
    }

    /// `path`: on local disk; the store then watches both `meta.json` and reloads on its own.
    fn read_only(spans: Box<dyn Directory>, traces: Box<dyn Directory>, path: Option<PathBuf>) -> Result<Store> {
        let what = path.as_ref().map_or("the store".to_string(), |p| p.display().to_string());
        let follow = Arc::new(Follow::open(spans, traces, what, path.is_none())?);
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
            fields: Fields::new(&follow.indexes[0].schema())?,
            front: None,
            commits: None,
            snap: follow.snap.clone(),
            follow: Some(follow),
            _watches: watches,
            executor: search_executor()?,
            path,
        })
    }

    /// Calls `f` with the store's current commit point, then with every new one: after each commit, and when a
    /// merge rewrites one index's `meta.json` (same commit, other files). An uploader copies the files of each
    /// point, then the point itself (docs/S3.md). `f` runs on the writer's threads, inside the commit: keep it
    /// short (open the files, hand them to another thread), do not call the store from it, and do not panic. Open
    /// the files in `f`: a merge may delete them soon after. Replaces an earlier hook. Writer stores only.
    pub fn on_commit(&self, f: impl Fn(&CommitPoint) + Send + Sync + 'static) -> Result<()> {
        let c = self.commits.as_ref().ok_or(Error::ReadOnly)?;
        let mut c = c.0.lock().unwrap();
        if let Some(p) = &c.last {
            f(p);
        }
        c.hook = Some(Box::new(f));
        Ok(())
    }

    /// Puts one write in the log and in the queue to the writer thread.
    /// The log record of a write, or None when the log is off. Made outside every lock: it is the slow part.
    fn record(&self, op: &OpRef<'_>) -> Result<Option<Vec<u8>>> {
        match self.front.as_ref().map(|f| f.durability) {
            None | Some(Durability::None) => Ok(None),
            Some(_) => Ok(Some(Wal::encode(op)?)),
        }
    }

    fn submit(&self, bytes: usize, record: Option<Vec<u8>>, op: Prepared) -> Result<()> {
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        if let Some(m) = f.shared.failed.lock().unwrap().clone() {
            return Err(refuse(format!("the store's writer failed earlier: {m}")));
        }
        // Wait for room first, with no lock held. A write larger than the whole limit goes in alone.
        {
            let mut queued = f.shared.queued.lock().unwrap();
            while *queued > 0 && *queued + bytes > f.max_queued_bytes {
                queued = f.shared.space.wait(queued).unwrap();
            }
            *queued += bytes;
        }
        let sent = (|| {
            let mut wal = f.wal.lock().unwrap();
            let wait = record.is_some() && wal.sync();
            let seq = wal.append(record)?;
            let tx = f.tx.lock().unwrap();
            tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?.send(Msg::Op { seq, bytes, op }).map_err(|_| refuse("the store's writer has stopped".into()))?;
            Ok((wait.then(|| wal.flusher.clone()), seq))
        })();
        match sent {
            // Durability::Disk: wait until the record is on disk, with no lock held. One flush serves every
            // caller that is waiting. The writer thread may already be indexing the record; that is fine.
            Ok((Some(flusher), seq)) => flusher.wait_synced(seq, &f.wal),
            Ok((None, _)) => Ok(()),
            Err(e) => {
                *f.shared.queued.lock().unwrap() -= bytes;
                f.shared.space.notify_all();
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

    /// Adds spans. When this returns, they are in the write log (see `Durability`). They become searchable at the
    /// next commit: on the commit timer, or when `commit` is called. A batch with one invalid span is refused whole.
    ///
    /// `write` does not look for an older version of a span: writing the same span twice stores it twice.
    /// This is the fast path for spans that are written once, when they are complete. Use `upsert` otherwise.
    pub fn write(&self, spans: impl IntoIterator<Item = Span>) -> Result<usize> {
        self.add(spans, false)
    }

    /// Adds spans, each replacing the stored span with the same `trace_id` and `span_id`, if there is one.
    /// Use it for a span that is written when it starts and again when it ends, and for writes that may be retried.
    pub fn upsert(&self, spans: impl IntoIterator<Item = Span>) -> Result<usize> {
        self.add(spans, true)
    }

    fn add(&self, spans: impl IntoIterator<Item = Span>, replace: bool) -> Result<usize> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let mut spans: Vec<Span> = spans.into_iter().collect();
        spans.iter_mut().for_each(Span::normalize);
        let n = spans.len();
        if n == 0 {
            return Ok(0);
        }
        // The log record is made from the spans before they are turned into documents (which uses them up).
        let record = self.record(&OpRef::Spans { replace, spans: &spans })?;
        let (bytes, op) = prepare_spans(&self.fields, spans, replace)?;
        self.submit(bytes, record, op)?;
        Ok(n)
    }

    /// Adds scores. A score replaces the stored score with the same trace, span, name and source.
    pub fn write_scores(&self, scores: impl IntoIterator<Item = Score>) -> Result<usize> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let scores: Vec<Score> = scores.into_iter().collect();
        let docs = scores.iter().cloned().map(|s| self.fields.score_to_doc(s)).collect::<Result<Vec<_>>>()?;
        let n = docs.len();
        if n > 0 {
            self.submit(0, self.record(&OpRef::Scores(&scores))?, Prepared::Scores(docs))?;
        }
        Ok(n)
    }

    /// Removes a trace: its spans, its scores and its summary. Takes effect at the next commit.
    pub fn delete_trace(&self, trace_id: &str) -> Result<()> {
        self.submit(0, self.record(&OpRef::DeleteTrace(trace_id))?, Prepared::DeleteTrace(trace_id.to_string()))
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
        self.stop();
        res
    }

    /// Ends the writer thread and waits for it, so the directory lock is free when this returns.
    fn stop(&self) {
        if let Some(f) = &self.front {
            f.tx.lock().unwrap().take(); // the thread sees the queue close, commits what is left, and ends
            if let Some(t) = f.thread.lock().unwrap().take() {
                let _ = t.join();
            }
        }
    }

    /// Read-only: moves to the newest commit that both indexes hold. A read-only store on a path also does this on
    /// its own, within about 0.5 s of a commit. While the traces index is a commit ahead (the writer is between its
    /// two commits), waits up to 10 s; then fails and keeps the commit it has. A writer store sees each commit when
    /// it made it: nothing to do.
    pub fn refresh(&self) -> Result<()> {
        match &self.follow {
            Some(f) => f.reload(),
            None => Ok(()),
        }
    }

    pub fn span_count(&self) -> u64 {
        self.searcher().num_docs() // the span index holds spans only
    }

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
        let Some(path) = &self.path else {
            return Ok(self.follow.as_ref().map_or(0, |f| f.bytes()));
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
        if let Some(f) = &self.front {
            n += f.wal.lock().unwrap().bytes();
        }
        Ok(n)
    }

    /// (span index, traces index) at the same commit.
    pub(crate) fn both(&self) -> (Searcher, Searcher) {
        self.snap.lock().unwrap().clone()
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
        self.stop();
    }
}

/// Spans -> (bytes held while queued, the write ready for the index). The spans must be normalized.
fn prepare_spans(fields: &Fields, spans: Vec<Span>, replace: bool) -> Result<(usize, Prepared)> {
    let mut bytes = 0;
    let items = spans
        .into_iter()
        .map(|s| {
            let text = (s.input.len() + s.output.len()) as u64;
            // What one queued span holds in memory: its text once (in the document), plus the document's own
            // structure and the summary fact. 4 KB for those was measured on 1 KB spans (stress `memory`).
            bytes += text as usize + s.error.as_ref().map_or(0, String::len) + 4096;
            Ok((s.trace_id.clone(), SpanFact::of(&s), text, fields.to_doc(s)?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((bytes, Prepared::Spans { replace, items }))
}
