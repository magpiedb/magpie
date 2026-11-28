//! Opening a store, writing spans and scores, committing.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tantivy::collector::Count;
use tantivy::query::{BooleanQuery, Query, TermQuery};
use tantivy::schema::IndexRecordOption;
use tantivy::store::{Compressor, ZstdCompressor};
use tantivy::merge_policy::LogMergePolicy;
use tantivy::{Executor, Index, IndexReader, IndexSettings, IndexSortByField, IndexWriter, Order, ReloadPolicy, Searcher, TantivyDocument, Term};

use crate::span::{schema, Fields, DOC_SPAN, DOC_TRACE, SCHEMA_VERSION};
use crate::trace::{committed_facts, summarize, trace_doc, SpanFact};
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
    /// `write` waits when this many bytes of spans are accepted but not yet indexed. Also, a commit is made
    /// when this many bytes are indexed but not yet committed. Together they bound the memory of the write
    /// path to about 2 to 3 times this value plus `writer_heap_bytes`.
    pub max_queued_bytes: usize,
    /// Memory the writer may use before it flushes a segment. Not a hard cap on process memory (F9).
    pub writer_heap_bytes: usize,
    /// Threads that build the index. More threads write faster on many-core machines.
    pub indexing_threads: usize,
    pub compression: Compression,
    /// Keep every segment sorted by trace, so the spans of a trace sit together on disk even when many traces
    /// are written at the same time. Costs write and merge speed. Chosen when the store is created.
    pub cluster_by_trace: bool,
    /// A segment with more span text than this is not merged again. Segments end up 1 to 8 times this size.
    /// Bigger segments make queries a little faster and merges much more costly.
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
}

/// The facts of the spans in the index, for recently written traces. Always equal to what the last commit holds.
#[derive(Default)]
struct FactCache {
    traces: HashMap<String, (Vec<SpanFact>, u64)>, // facts, last use
    spans: usize,
    clock: u64,
}

impl FactCache {
    fn put(&mut self, trace_id: String, facts: Vec<SpanFact>) {
        self.clock += 1;
        self.spans += facts.len();
        if let Some((old, _)) = self.traces.insert(trace_id, (facts, self.clock)) {
            self.spans -= old.len();
        }
    }
    fn take(&mut self, trace_id: &str) -> Option<Vec<SpanFact>> {
        let (facts, _) = self.traces.remove(trace_id)?;
        self.spans -= facts.len();
        Some(facts)
    }
    /// Forget the traces not used for the longest time, down to 3/4 of the limit.
    // ponytail: sorts all entries on each sweep; a sweep frees 1/4 of the cache, so it is rare. LRU list if it shows.
    fn shrink(&mut self, limit: usize) {
        if self.spans <= limit {
            return;
        }
        let mut by_age: Vec<(u64, String)> = self.traces.iter().map(|(id, (_, used))| (*used, id.clone())).collect();
        by_age.sort_unstable();
        for (_, id) in by_age {
            if self.spans <= limit / 4 * 3 {
                break;
            }
            self.take(&id);
        }
    }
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

/// The writer thread's state. It owns the index writer: no lock is held while it indexes or commits.
struct Writer {
    index: IndexWriter,
    fields: Fields,
    reader: IndexReader,
    wal: Arc<Mutex<Wal>>,
    pending: HashMap<String, PendingTrace>,
    cache: FactCache,
    /// Span text bytes and spans written since open: the average span size sets the merge limit.
    text_bytes: u64,
    spans: u64,
    merge_limit_docs: usize,
    /// Number of the last write-log record applied, and of the last one committed.
    applied_seq: u64,
    committed_seq: u64,
    last_opstamp: u64,
    dirty: bool,
    /// Bytes of spans handed to the index since the last commit.
    uncommitted_bytes: usize,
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
            let mut policy = LogMergePolicy::default();
            policy.set_max_docs_before_merge(docs);
            // Replaced spans and summaries leave deleted documents behind. Merge a segment again when a third of it is dead.
            policy.set_del_docs_ratio_before_merge(0.3);
            self.index.set_merge_policy(Box::new(policy));
            self.merge_limit_docs = docs;
        }
    }

    fn apply(&mut self, op: Prepared) -> Result<()> {
        self.dirty = true;
        match op {
            Prepared::Spans { replace, items } => {
                for (trace_id, fact, text, doc) in items {
                    self.text_bytes += text;
                    self.spans += 1;
                    let p = self.pending.entry(trace_id.clone()).or_default();
                    if replace {
                        let before = p.facts.len();
                        p.facts.retain(|x| x.span_id != fact.span_id);
                        // No delete when the span is surely new: not written since the last commit, and its trace
                        // is either remembered without it or was deleted in this commit. A delete costs a lookup
                        // in every segment at commit time, and most upserts are the first write of a span.
                        // ponytail: linear scan of the trace's spans per upsert; a set per trace if traces get huge.
                        let in_index = !p.reset
                            && self.cache.traces.get(&trace_id).is_none_or(|(facts, _)| facts.iter().any(|x| x.span_id == fact.span_id));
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
                    self.index.delete_term(key);
                    self.index.add_document(doc)?;
                }
            }
            Prepared::DeleteTrace(trace_id) => {
                self.index.delete_term(Term::from_field_text(self.fields.trace_id, &trace_id));
                self.pending.insert(trace_id, PendingTrace { reset: true, ..Default::default() });
            }
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<u64> {
        let res = self.commit_inner();
        if res.is_err() {
            self.cache = FactCache::default(); // it may no longer match the index: read from the index again
        }
        res
    }

    fn commit_inner(&mut self) -> Result<u64> {
        self.update_merge_policy();
        // Rebuild the summary of every trace touched since the last commit: the spans in the index, minus the
        // replaced ones, plus the new ones. The summary goes into the same commit as the spans.
        let pending = std::mem::take(&mut self.pending);
        // Facts of the spans in the index come from the cache, or else from the index itself.
        let mut ids: Vec<&str> =
            pending.iter().filter(|(id, p)| !p.reset && !self.cache.traces.contains_key(*id)).map(|(id, _)| id.as_str()).collect();
        ids.sort_unstable();
        let mut stored = committed_facts(&self.reader.searcher(), &self.fields, &ids)?;
        let mut now: Vec<(String, Vec<SpanFact>)> = Vec::with_capacity(pending.len());
        for (trace_id, p) in pending {
            let cached = self.cache.take(&trace_id);
            let old = if p.reset { vec![] } else { cached.or_else(|| stored.remove(&trace_id)).unwrap_or_default() };
            if !old.is_empty() {
                self.index.delete_term(Term::from_field_text(self.fields.tr_id, &trace_id)); // the summary of the last commit
            }
            let mut all: Vec<SpanFact> = old.into_iter().filter(|x| !p.replaced.contains(&x.span_id)).collect();
            all.extend(p.facts);
            if !all.is_empty() {
                self.index.add_document(trace_doc(&self.fields, &trace_id, &summarize(&all)))?;
                now.push((trace_id, all));
            }
        }
        let seq = self.applied_seq;
        let info = CommitInfo { format: "magpie".into(), schema_version: SCHEMA_VERSION, wal_seq: seq };
        let mut prepared = self.index.prepare_commit()?;
        prepared.set_payload(&serde_json::to_string(&info).unwrap());
        self.last_opstamp = prepared.commit()?;
        self.reader.reload()?;
        self.committed_seq = seq;
        self.dirty = false;
        self.uncommitted_bytes = 0;
        self.wal.lock().unwrap().committed(seq)?; // the log up to here is no longer needed
        for (trace_id, facts) in now {
            self.cache.put(trace_id, facts);
        }
        self.cache.shrink(self.opts.trace_cache_spans);
        Ok(self.last_opstamp)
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
                    self.uncommitted_bytes += bytes;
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
                    let _ = ack.send(res);
                    return;
                }
            }
        }
        // The store was dropped without `close`: commit what is there. Merges are not waited for.
        if self.dirty && shared.failed.lock().unwrap().is_none() {
            let _ = self.commit();
        }
    }
}

fn new_index_writer(index: &Index, opts: &Options) -> Result<IndexWriter> {
    // With one thread (D4), spans stay in arrival order, so the spans of a trace written together sit together.
    let w: IndexWriter = index.writer_with_num_threads(opts.indexing_threads.max(1), opts.writer_heap_bytes)?;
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

/// A trace store in one directory. One writer per directory (enforced by a lock file); any number of readers.
pub struct Store {
    pub(crate) index: Index,
    pub(crate) fields: Fields,
    /// None for a read-only store.
    front: Option<Front>,
    pub(crate) reader: IndexReader,
    /// Threads for queries that visit many documents in many segments.
    pub(crate) executor: Executor,
    path: PathBuf,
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

impl Store {
    pub fn open(path: impl AsRef<Path>, opts: Options) -> Result<Store> {
        let path = path.as_ref().to_path_buf();
        // `fresh`: no commit of ours yet (a new store, or a crash between creating it and the first commit).
        let mut committed_seq = 0;
        let (index, fresh) = if path.join("meta.json").exists() {
            let index = Index::open_in_dir(&path)?;
            let meta = index.load_metas()?;
            match &meta.payload {
                Some(p) => {
                    let info: CommitInfo =
                        serde_json::from_str(p).map_err(|_| refuse(format!("{}: not a magpie store", path.display())))?;
                    committed_seq = info.wal_seq;
                    if info.format != "magpie" || info.schema_version != SCHEMA_VERSION {
                        return Err(refuse(format!(
                            "{}: format {} schema {}, this build reads magpie schema {SCHEMA_VERSION}",
                            path.display(),
                            info.format,
                            info.schema_version
                        )));
                    }
                }
                None if meta.segments.is_empty() => {}
                None => return Err(refuse(format!("{}: a Tantivy index, but not a magpie store", path.display()))),
            }
            if serde_json::to_value(index.schema()).ok() != serde_json::to_value(schema()).ok() {
                return Err(refuse(format!("{}: the schema on disk is not the schema of this build", path.display())));
            }
            (index, meta.payload.is_none())
        } else {
            if opts.read_only {
                return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", path.display()))));
            }
            fs::create_dir_all(&path)?;
            let settings = IndexSettings {
                docstore_compression: match opts.compression {
                    Compression::Lz4 => Compressor::Lz4,
                    Compression::Zstd(level) => Compressor::Zstd(ZstdCompressor { compression_level: Some(level) }),
                },
                sort_by_field: opts
                    .cluster_by_trace
                    .then(|| IndexSortByField { field: crate::span::f::TRACE_ID.into(), order: Order::Asc }),
                ..IndexSettings::default()
            };
            (Index::builder().schema(schema()).settings(settings).create_in_dir(&path)?, true)
        };
        index.tokenizers().register(tokenizer::NAME, tokenizer::analyzer());
        let fields = Fields::new(&index.schema())?;
        let policy = if opts.read_only { ReloadPolicy::OnCommitWithDelay } else { ReloadPolicy::Manual };
        if opts.read_only && fresh {
            return Err(refuse(format!("{}: the store has no commit yet", path.display())));
        }
        let reader: IndexReader = index.reader_builder().reload_policy(policy).try_into()?;
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
        let executor = Executor::multi_thread(threads, "magpie-search-")?;
        let front = if opts.read_only {
            None
        } else {
            let (wal, replay) = Wal::open(&path, committed_seq, opts.durability == Durability::Disk)?;
            let wal = Arc::new(Mutex::new(wal));
            let mut w = Writer {
                index: new_index_writer(&index, &opts)?,
                fields,
                reader: reader.clone(),
                wal: wal.clone(),
                pending: HashMap::new(),
                cache: FactCache::default(),
                text_bytes: 0,
                spans: 0,
                merge_limit_docs: 0,
                applied_seq: committed_seq,
                committed_seq,
                last_opstamp: 0,
                dirty: false,
                uncommitted_bytes: 0,
                opts: opts.clone(),
            };
            w.update_merge_policy();
            // Before the thread starts: put the format version on disk (new store), and apply again what the
            // log holds beyond the last commit (after a crash).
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
        Ok(Store { index, fields, front, reader, executor, path })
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

    /// Picks up commits made by the writer process (read-only stores also do this on their own).
    pub fn refresh(&self) -> Result<()> {
        self.reader.reload()?;
        Ok(())
    }

    fn count_type(&self, doc_type: u64) -> u64 {
        let q = TermQuery::new(Term::from_field_u64(self.fields.doc_type, doc_type), IndexRecordOption::Basic);
        self.searcher().search(&q, &Count).unwrap_or(0) as u64
    }

    pub fn span_count(&self) -> u64 {
        self.count_type(DOC_SPAN)
    }

    pub fn trace_count(&self) -> u64 {
        self.count_type(DOC_TRACE)
    }

    pub fn segment_count(&self) -> usize {
        self.reader.searcher().segment_readers().len()
    }

    /// Bytes of all files in the store directory.
    pub fn disk_bytes(&self) -> Result<u64> {
        let mut n = 0;
        for e in fs::read_dir(&self.path)? {
            // A merge may delete a file between the listing and the size call: skip it.
            if let Ok(m) = e?.metadata() {
                if m.is_file() {
                    n += m.len();
                }
            }
        }
        if let Some(f) = &self.front {
            n += f.wal.lock().unwrap().bytes();
        }
        Ok(n)
    }

    pub(crate) fn searcher(&self) -> Searcher {
        self.reader.searcher()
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
