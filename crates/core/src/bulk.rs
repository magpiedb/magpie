//! Fast loads: whole segments side by side (ANU-131, F155, D598 to D605).
//!
//! One Tantivy worker builds the span index, and on a load it is the slow part: 2.6 to 4.9 times slower than the rest
//! (F154). More workers of Tantivy's own do not fit us: each takes every n-th document, so every segment covers the
//! whole time range (D53), and a list that stops early or a drop of old data (D35, D36) needs segments that follow
//! time. So a load is cut into GROUPS: documents that follow each other in the order of the writes. One group goes to
//! one worker of this module and becomes one segment. A segment then covers one stretch of the load, as today.
//!
//! **When.** Only while a store takes a load: `START_BYTES` of documents since the last commit turn the groups on
//! (`Writer::apply`). Below that every document goes to Tantivy's own worker at once, on the path of before: a store
//! with small commits has no thread, no memory and no work of this module. While they are on, the commit timer gives
//! way (`Limits::max_wait_ms`) and merges wait (`CappedMerges::hold`). The groups go off at the first pause of the writes, and at
//! a commit with less than `START_BYTES` (`Writer::run`).
//!
//! **The order of writes and deletes.** A delete must reach every document that was written before it and none that was
//! written after it. Two rules:
//! - `queue` holds, in the order of the writes, the groups that are not yet part of the index and the deletes that came
//!   after them, and only its front goes to the index writer: a group when its segments are ready, a delete when every
//!   group before it is there. So a delete finds all that came before it. (A delete for documents of the last commit
//!   only needs no place in the queue.) The documents that are still being collected are in no group yet: a delete
//!   takes its own out of them at once (`take_out`).
//! - A delete knows how many groups came before it, and passes over the segments of every later group (`Before`).
//!   Tantivy alone does not do that: a segment given to `IndexWriter::add_segment` also gets the deletes that were
//!   pushed BEFORE the call and that no other segment has read yet (`DeleteQueue::cursor`: "some or none of the past
//!   operations, the client is in charge of checking the opstamps"), and the documents of such a segment have no
//!   opstamps to check. Seen as two spans of 17 that were gone (`a_store_with_groups_gives_the_answers_of_a_store_without`).
//!   So every delete of the span index goes through this module, also with no load running (`delete_now`).
//!
//! **The memory.** A group ends at `Limits::held_bytes` of documents, and at most one more group than there are workers
//! is with them (`send`): the writer thread waits for the END of a group, never for the start of another one, so the
//! wait ends by itself. (The first try limited the groups by the segments that a worker had OPENED. A worker of Tantivy
//! closes a segment only when its heap is full: with a group that did not fill it, the worker waited for one more group
//! and the writer thread for the worker, for ever. Test: `groups_that_do_not_fill_the_heap_of_a_worker`.) A worker ends
//! its segment when its heap holds `Limits::heap_bytes`, in the middle of a group too, and goes on in a new one.
//!
//! One budget for all of it: `Limits::workers` + 1 SLOTS, each for `held_bytes` of documents. A huge text needs three
//! times its size at its worker (the document, the stored form, and that compressed, next to its words): a group of one
//! takes the slots for it, so huge texts run one after the other and not one per worker (`send`). A group that
//! stands still keeps its slot and no more: the groups behind it have ended, and what waits of them in the queue is the
//! name of a segment, until the load commits (`commit_text`). Test: `tests/load_memory.rs`.
//!
//! **Pieces (ANU-72, D644 to D647).** A store with pieces makes groups too. Everything that has an order stays with
//! the one writer thread: which span owns a piece, the numbers, the tables, the proof that a replaced text has no
//! pointer. The words of the pieces have no order: the writer thread makes them for many texts of a batch at once, with up to
//! three threads next to it (`plan::finish_all`, D736), while the workers build the groups before. A worker gets documents
//! that are finished, and nothing else. What the pieces add to the memory is counted
//! before it is made: the writer's account W is a part of the memory of the load (`limits`); the cut texts of a batch
//! are in the queue until the batch is done; and the document of a span with a cut text is a copy that the writer
//! thread makes, so its room is asked for BEFORE that (`Bulk::room`), with the piece fields, the words and the stitches
//! in it (`Fields::texts_room`). Less memory means fewer workers, and then no groups: never a refused write.
//! A group counts the text as it was sent (D738), as the commit of a load does: with the text that the pieces left, a set
//! that repeats itself had three large groups in a commit, built side by side on three of eight workers.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tantivy::indexer::{AddOperation, SegmentWriter};
use tantivy::index::SegmentId;
use tantivy::query::{EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{Field, Value};
use tantivy::{DocId, Index, IndexWriter, SegmentMeta, SegmentReader, TantivyDocument};

use crate::{Error, Result};

/// This much since the last commit, with the write that comes, turns the groups on (`held_bytes`: the attributes count
/// too). A live store with the default timer commits twice a second: it gets here at 64 MB of spans in a second, which is near what one worker can index.
const START_BYTES: usize = 32 << 20;
/// A group never holds more text than this, whatever the memory: F154 measured the sizes.
const GROUP_TEXT: usize = 128 << 20;
/// A group of less than this is not worth a segment of its own: with less memory there are fewer workers. (A third of
/// the memory of a segment is its table of words from the start: with parts of 17 MiB a load made 2,221 segments and
/// took 3.5 times as long as with 60 MiB, and with 34 MiB two segments per group, F156.)
const MIN_GROUP: usize = 48 << 20;
/// What a store of a load has in memory next to its cache, its queue, its facts and its groups: the traces index, the
/// commit, and what the allocator of the system loses (measured: F156).
const BASE: usize = 256 << 20;
/// A load commits by itself after this much text: it bounds what the open after a crash applies again, and what a store
/// with no write log loses (D601).
const COMMIT_TEXT: usize = 1 << 30;
/// With fewer CPUs there is nothing to share out: the writer thread, the callers and one worker use them.
const MIN_CORES: usize = 4;
/// At most this many workers, whatever the machine.
const MAX_WORKERS: usize = 16;
/// The most memory that a load takes with no `Options::load_memory_bytes`. 4 GiB loaded no faster (F156).
const MAX_DEFAULT_MEMORY: u64 = 2 << 30;
/// `Limits::max_wait_ms`.
const MAX_WAIT_MS: u64 = 10_000;
/// A load with everything committed and no write for this long has ended: its merges start.
pub(crate) const CALM: Duration = Duration::from_secs(1);
/// A load that starts in a store with this many span segments joins first what the loads before it left (`Writer::apply`):
/// a script that opens the store, loads and closes it within `CALM` each time gave the merges no moment to start.
pub(crate) const JOIN_FIRST: usize = 32;

/// What a load may use. Made once, at the open of a store (`limits`); a test gives its own (`testing::BULK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The workers: each builds one segment at a time.
    pub workers: usize,
    /// A group ends at this much text (inputs and outputs, as they were sent) ..
    pub text_bytes: usize,
    /// .. or when its documents hold this much memory.
    pub held_bytes: usize,
    /// A worker ends its segment when the index of it holds this much.
    pub heap_bytes: usize,
    /// What the documents since the last commit hold when the groups go on.
    pub start_bytes: usize,
    /// The load commits by itself at this much text ..
    pub commit_text: usize,
    /// .. or when the facts of the spans that no commit holds take this much ..
    pub commit_facts: usize,
    /// .. and, of these bytes, what the pieces do not hold now (D739): the most of the writer's account W, which
    /// `limits` took off the facts. 0 in a store with no pieces ..
    pub pieces_bytes: usize,
    /// .. or, in a store with a write log, when the two together take this much: what an open after a hard stop applies
    /// again. (It had every span of the log in memory at once, a small span three times its text; since ANU-77 it reads
    /// the records one after the other and commits by `full` as it goes, F178.)
    pub commit_log: usize,
    /// A write of a load is in a commit after this time at the latest (ms), and after `commit_interval` when no other
    /// write follows it. (A commit every half second would cut every group short.) The load commits at the end of a
    /// group before it, when the next one would end after four fifths of this time (`Writer::full`).
    pub max_wait_ms: u64,
    /// For tests: the worker of every third group sleeps this long first, so later groups are ready before it.
    pub slow_ms: u64,
    /// For tests: the work on this group of the store fails (1: the first), or panics (the number with a minus).
    pub fail_group: i64,
}

/// The limits of a load of a store with these options, on a machine with `cores` CPUs. None: no groups, every span goes
/// the way of before.
///
/// The memory is shared out from the top: what the store holds anyway (the traces index, its cache of facts), the facts
/// of the spans since the last commit (a quarter), what waits in the queue of the callers, and the rest for the groups.
/// An open that applies the write log again has no queue: it reads one record after the other (at most two in memory,
/// `wal::Replay`), its groups come out of these records, and it commits by the same limits as the load. With W workers,
/// W + 2 groups can be there at once: one at each worker, one that waits, one that is collected. A worker lets go of
/// each document when it is in the index of the segment, so a group and its index together take about as much as the
/// larger of the two (`tests/load_memory.rs` measures it).
///
/// `pieces`: what the writer's account of the pieces may hold (W: the tables, the word cache, the plans, a reload), in a
/// store that makes pieces or has some; else 0. It comes off the quarter of the facts, not off the groups: a load with
/// pieces then has the workers and the groups of a load without. It commits after fewer spans only when the pieces need
/// that memory: `Writer::full` counts the facts and what W holds together (`Limits::pieces_bytes`). (Off the groups, an
/// import with 1 GiB lost its workers, and a load left more and smaller segments.) The facts keep a sixteenth: with less
/// than 752 MiB that takes a little from the groups. No import comes there with groups (`import_with_pieces` below).
/// Off the facts too: a sixteenth more for each group (`more`). The documents of a load with pieces hold 4 to 5% more than
/// the same without (their pieces, words and previews), and a load must end with as many groups (F208).
pub(crate) fn limits(opts: &crate::Options, cores: usize, pieces: usize) -> Option<Limits> {
    // A caller who made the store small (a small queue, a small heap) gets a small load too: at most 8 times the two.
    let small = opts.max_queued_bytes.saturating_add(opts.writer_heap_bytes).saturating_mul(8);
    let memory = opts.load_memory_bytes.unwrap_or_else(|| small.min(default_memory() as usize));
    let cache = opts.trace_cache_spans.saturating_mul(450); // `tests::cache_memory`
    let facts = (memory / 4).saturating_sub(pieces).max(memory / 16);
    let free = memory.saturating_sub(BASE + cache + pieces).saturating_sub(facts);
    let rest = free.saturating_sub(opts.max_queued_bytes);
    let of = |workers: usize| rest / (workers + 2);
    // Three of four CPUs: the writer thread and the callers need the rest, and each worker has a thread next to it that
    // compresses the stored spans. But never so many that a group gets small.
    let most = if cores < MIN_CORES { 0 } else { (cores - cores / 4).min(MAX_WORKERS) };
    let workers = (2..=most).rev().find(|w| of(*w) >= MIN_GROUP)?;
    let held = of(workers).min(2 * GROUP_TEXT);
    let more = if pieces > 0 { (held / 16).min((facts - memory / 16) / (workers + 2)) } else { 0 };
    let (held, facts) = (held + more, facts - more * (workers + 2));
    Some(Limits {
        workers,
        text_bytes: GROUP_TEXT,
        held_bytes: held,
        heap_bytes: held,
        start_bytes: START_BYTES,
        commit_text: COMMIT_TEXT.min(free / 3 * 2),
        commit_facts: facts,
        pieces_bytes: 0, // (the open sets it)
        // A load commits where a group ends, so one more group can come: with few workers that is a large one.
        commit_log: memory / 8 * 3 - held,
        max_wait_ms: MAX_WAIT_MS,
        slow_ms: 0,
        fail_group: 0,
    })
}

/// A quarter of the memory of the machine (or of the limit of its container), at most `MAX_DEFAULT_MEMORY`.
pub(crate) fn default_memory() -> u64 {
    (machine_memory().unwrap_or(4 << 30) / 4).min(MAX_DEFAULT_MEMORY)
}

/// The memory of this machine, or the limit of the control group of this process when that is less (a container).
fn machine_memory() -> Option<u64> {
    #[cfg(unix)]
    let all = {
        // SAFETY: two reads of constants of the system.
        let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
        (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
    };
    #[cfg(not(unix))]
    let all = None;
    match (all, group_limit(std::path::Path::new("/sys/fs/cgroup"), &std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default())) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The smallest memory limit of the control groups that hold this process: version 2 (`0::/path`, `memory.max` of the
/// group and of every group above it), and version 1 (`memory.limit_in_bytes`). A container often sees its own group as
/// the root, so the root is looked at too. None: no limit, or not Linux.
fn group_limit(root: &std::path::Path, groups: &str) -> Option<u64> {
    let read = |file: std::path::PathBuf| std::fs::read_to_string(file).ok()?.trim().parse::<u64>().ok();
    let mut least = [read(root.join("memory.max")), read(root.join("memory/memory.limit_in_bytes"))].into_iter().flatten().min();
    for line in groups.lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(_), Some(kinds), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (base, file) = match kinds {
            "" => (root.to_path_buf(), "memory.max"),
            k if k.split(',').any(|k| k == "memory") => (root.join("memory"), "memory.limit_in_bytes"),
            _ => continue,
        };
        for at in std::path::Path::new(path.trim_start_matches('/')).ancestors() {
            least = [least, read(base.join(at).join(file))].into_iter().flatten().min();
        }
    }
    least
}

/// One document that waits in a group. None: a later delete took it out.
type Doc = Option<TantivyDocument>;
type Built = std::result::Result<Vec<SegmentMeta>, String>;

struct Job {
    docs: Vec<Doc>,
    /// The slots of the budget that the group takes.
    slots: usize,
    /// The number of the group in its store, from 1.
    group: u64,
    done: mpsc::Sender<Built>,
}

/// The slots of the groups that the workers have and have not ended.
type Running = Arc<(Mutex<usize>, Condvar)>;

struct Pool {
    jobs: Option<mpsc::Sender<Job>>,
    threads: Vec<JoinHandle<()>>,
    running: Running,
    stop: Arc<AtomicBool>,
}

impl Pool {
    /// Starts the workers. Fewer when the system has no thread left; None when it has none at all.
    fn start(index: &Index, limits: &Limits) -> Option<Pool> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let mut pool = Pool { jobs: Some(jobs), threads: Vec::new(), running: Running::default(), stop: Arc::default() };
        for i in 0..limits.workers {
            let (index, rx, running, stop, limits) = (index.clone(), rx.clone(), pool.running.clone(), pool.stop.clone(), *limits);
            let work = move || loop {
                let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok(Job { docs, slots, group, done }) = job else { return };
                if limits.slow_ms > 0 && group % 3 == 1 {
                    std::thread::sleep(Duration::from_millis(limits.slow_ms));
                }
                // A panic is the error of the group: the writer thread fails the store with it.
                let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match limits.fail_group {
                    n if n == group as i64 => Err("testing: this group fails".into()),
                    n if n == -(group as i64) => panic!("testing: this group panics"),
                    _ => build(&index, docs, limits.heap_bytes, &stop),
                }));
                let _ = done.send(built.unwrap_or_else(|_| Err("a worker of a load panicked".into())));
                give_back();
                *running.0.lock().unwrap() -= slots;
                running.1.notify_all();
            };
            match std::thread::Builder::new().name(format!("magpie-load-{i}")).spawn(work) {
                Ok(t) => pool.threads.push(t),
                Err(_) => break,
            }
        }
        (!pool.threads.is_empty()).then_some(pool)
    }
}

impl Drop for Pool {
    /// Ends the workers and waits for them: after it none of them touches the folder of the store. A group in work (only
    /// when the store failed) stops at its next document; its files are in no commit, and the next open deletes them.
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.jobs = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Gives the free memory of the allocator back to the system. A document is made by the thread of a caller and freed by a
/// worker, and the allocator of glibc keeps such memory for the threads of the caller: a load that held 1.1 GB had 2.0 GB
/// from the system, and 1.4 GB with this (F156). Other allocators: nothing.
pub(crate) fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: a call with no pointer. It takes the locks of the allocator one after the other.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Builds the segment of one group: more than one when its index grows over `heap` (a text of words that are all
/// different takes many times its size). Their order is the order of the documents.
///
/// For the last eighth of its documents a group has an eighth more heap: a segment that is full there would leave a very
/// small one behind it. That is less than a heap that is full in the middle of a group, next to the documents behind it.
fn build(index: &Index, docs: Vec<Doc>, heap: usize, stop: &AtomicBool) -> Built {
    let mut left = docs.iter().flatten().count();
    let tail = left / 8;
    let mut docs = docs.into_iter().flatten().peekable();
    let mut out = Vec::new();
    while docs.peek().is_some() {
        // As Tantivy's own worker does it (`index_writer.rs`, `index_documents`).
        let segment = index.new_segment();
        let mut w = SegmentWriter::for_segment(heap, segment.clone()).map_err(|e| e.to_string())?;
        for document in docs.by_ref() {
            if stop.load(Relaxed) {
                return Err("the load was stopped".into());
            }
            w.add_document(AddOperation { opstamp: 0, document }).map_err(|e| e.to_string())?;
            left -= 1;
            if w.mem_usage() >= if left <= tail { heap + heap / 8 } else { heap } {
                break;
            }
        }
        let n = w.max_doc();
        w.finalize().map_err(|e| e.to_string())?;
        let meta = segment.with_max_doc(n).meta().clone();
        meta.untrack_temp_docstore();
        out.push(meta);
    }
    Ok(out)
}

/// What waits for its turn at the index writer, in the order of the writes.
enum Step {
    /// The number of the group in its store, from 1, and its segments.
    Group(u64, mpsc::Receiver<Built>),
    Delete(Before),
}

/// The segments of the groups of a store: the number of the group of each. (An entry is never needed again once every
/// delete before the group was read, but nobody says when that is: a merge can read one late. 40 bytes per segment of a
/// load, for as long as the store is open.)
type Born = Arc<Mutex<HashMap<SegmentId, u64>>>;

/// A delete that came after this many groups (module doc, "The order of writes and deletes").
#[derive(Clone)]
struct Before {
    query: Arc<dyn Query>,
    groups: u64,
    born: Born,
}

impl std::fmt::Debug for Before {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Before(group {}, {:?})", self.groups, self.query)
    }
}

impl Query for Before {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(BeforeWeight { weight: self.query.weight(scoring)?, groups: self.groups, born: self.born.clone() }))
    }
}

struct BeforeWeight {
    weight: Box<dyn Weight>,
    groups: u64,
    born: Born,
}

impl BeforeWeight {
    /// Is the segment of a group that was written after the delete? (A segment of Tantivy's own worker: its documents
    /// have opstamps, and Tantivy checks them. A merged segment: its parts were looked at before.)
    fn later(&self, seg: &SegmentReader) -> bool {
        self.born.lock().unwrap().get(&seg.segment_id()).is_some_and(|group| *group > self.groups)
    }
}

impl Weight for BeforeWeight {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        match self.later(seg) {
            true => Ok(Box::new(EmptyScorer)),
            false => self.weight.scorer(seg, boost),
        }
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.weight.explain(seg, doc)
    }

    /// What Tantivy calls for a delete.
    fn for_each_no_score(&self, seg: &SegmentReader, docs: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        match self.later(seg) {
            true => Ok(()),
            false => self.weight.for_each_no_score(seg, docs),
        }
    }
}

/// The groups of one store (module doc). The writer thread owns it.
pub(crate) struct Bulk {
    /// None: this store makes no groups.
    pub limits: Option<Limits>,
    index: Index,
    /// The fields of the trace id and of the span id of a document.
    ids: [Field; 2],
    pool: Option<Pool>,
    /// The group that is collected: its documents, their text, what they hold, and what the largest one holds.
    docs: Vec<Doc>,
    text: usize,
    held: usize,
    largest: usize,
    /// The places in `docs` of each span, by the hash of its trace id and its span id: made at the first delete that
    /// asks for a span of the group, and kept up from then on.
    places: Option<HashMap<u64, Vec<u32>>>,
    queue: VecDeque<Step>,
    /// The groups so far.
    groups: u64,
    born: Born,
    counts: Counts,
    /// Every delete is a `Before`, also in a store that never made a group: the store can get a ready segment of a
    /// pack job (`add_ready`). Only a format with packs sets it.
    always: bool,
    /// Calls of `settle` (`testing::pack_writer_counts`).
    #[cfg(feature = "test-next-format")]
    pub settled: u64,
}

/// What a store did with its groups (`testing::bulk_counts`): groups, their segments, documents taken out of a group by a
/// delete, deletes that waited for a group, loads, the most slots of the budget in use at once.
pub(crate) type Counts = Arc<[std::sync::atomic::AtomicU64; 6]>;

impl Bulk {
    pub fn new(limits: Option<Limits>, index: &Index, ids: [Field; 2], counts: Counts) -> Bulk {
        Bulk { limits, index: index.clone(), ids, pool: None, docs: Vec::new(), text: 0, held: 0, largest: 0, places: None, queue: VecDeque::new(), groups: 0, born: Born::default(), counts, always: false, #[cfg(feature = "test-next-format")] settled: 0 }
    }

    pub fn wrap_always(mut self, on: bool) -> Bulk {
        self.always = on;
        self
    }

    /// The delete of the swap of a pack (store/publish.rs; docs/pack-design.md 5.4, step 4), right before `add_ready`:
    /// always a `Before`, so it passes over the ready segment whatever its query says.
    #[cfg(feature = "test-next-format")]
    pub fn delete_before_ready(&self, w: &IndexWriter, query: Box<dyn Query>) -> Result<()> {
        w.delete_query(Box::new(Before { query: query.into(), groups: self.groups, born: self.born.clone() }))?;
        Ok(())
    }

    /// The ready segment of a pack job (5.4, step 5). It counts as a group of its own, so no delete that the index
    /// writer got before this call reaches its documents (module doc, "The order of writes and deletes"; the trap of
    /// 5.4: Tantivy can give such a segment the deletes that were pushed before it). Call it with no group waiting
    /// (`settle`).
    #[cfg(feature = "test-next-format")]
    pub fn add_ready(&mut self, w: &IndexWriter, segment: SegmentMeta) -> Result<()> {
        self.groups += 1;
        self.born.lock().unwrap().insert(segment.id(), self.groups);
        w.add_segment(segment)?;
        Ok(())
    }

    /// Do the documents go into groups now?
    pub fn on(&self) -> bool {
        self.pool.is_some()
    }

    /// Turns the groups on when the store has this much that no commit holds, and says if it did. No worker
    /// can start: this store makes no groups any more.
    pub fn start_at(&mut self, held: usize) -> bool {
        let Some(limits) = self.limits.filter(|l| self.pool.is_none() && held >= l.start_bytes) else { return false };
        self.pool = Pool::start(&self.index, &limits);
        match self.pool {
            Some(_) => self.count(4, 1),
            None => self.limits = None,
        }
        self.pool.is_some()
    }

    /// Ends the workers, and waits for them: no thread of a load touches the folder after it. Only when nothing waits
    /// (after a commit), or when the store has failed or goes away.
    pub fn end(&mut self) {
        self.pool = None;
        self.queue.clear();
        (self.docs, self.text, self.held, self.largest, self.places) = (Vec::new(), 0, 0, 0, None);
    }

    /// Is no group collected now? Then a commit cuts none short.
    pub fn between_groups(&self) -> bool {
        self.docs.is_empty()
    }

    /// The groups so far.
    pub fn groups(&self) -> u64 {
        self.groups
    }

    fn count(&self, i: usize, n: usize) {
        self.counts[i].fetch_add(n as u64, Relaxed);
        crate::store::testing::BULK_DONE[i].fetch_add(n as u64, Relaxed);
    }

    fn key(&self, trace_id: &str, span_id: &str) -> u64 {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        BuildHasherDefault::<DefaultHasher>::default().hash_one((trace_id, span_id))
    }

    /// The ids of a document of the group.
    fn ids_of(&self, doc: &TantivyDocument) -> [String; 2] {
        self.ids.map(|f| doc.get_first(f).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
    }

    /// Makes room for one document of `held` bytes BEFORE it is made (a store with pieces: the writer thread copies the
    /// texts of a batch that is still in the queue into it). The collected group goes to a worker when the document does
    /// not fit in it any more. A document that is larger than a group has the slots that it will take first: it waits for
    /// the END of groups, as `send`. `need`: what `Fields::texts_room` says of it (its bytes and its values). It comes
    /// back when the room is there, for `Fields::put_texts`.
    pub fn room(&mut self, w: &IndexWriter, need: (usize, usize)) -> Result<(usize, usize)> {
        let Some(limits) = self.limits.filter(|_| self.on()) else { return Ok(need) };
        let held = need.0.saturating_add(need.1.saturating_mul(8));
        if self.held + held > limits.held_bytes {
            self.send(w)?;
        }
        if held > limits.held_bytes {
            let pool = self.pool.as_ref().expect("the groups are on");
            let all = pool.threads.len() + 1;
            let slots = self.slots(3 * held);
            let mut running = pool.running.0.lock().unwrap();
            // Only this thread gives work to the pool: what is free now is free when the group goes out.
            while *running + slots > all {
                running = pool.running.1.wait(running).unwrap();
            }
        }
        Ok(need)
    }

    /// The slots of the budget that a group takes which needs this much: to the nearest (a group ends with the document
    /// that fills it). One that is larger than the budget runs alone.
    fn slots(&self, held: usize) -> usize {
        let one = self.limits.map_or(usize::MAX, |l| l.held_bytes);
        let all = self.pool.as_ref().map_or(1, |p| p.threads.len() + 1);
        (held / one + usize::from(held % one >= one / 2)).clamp(1, all)
    }

    /// Takes one document of the load, with its trace number. The group goes to a worker when it is full.
    pub fn add(&mut self, w: &IndexWriter, doc: TantivyDocument, text: usize, held: usize) -> Result<()> {
        let limits = self.limits.expect("the groups are on");
        if self.places.is_some() {
            let [trace, span] = self.ids_of(&doc);
            let key = self.key(&trace, &span);
            self.places.as_mut().expect("looked at above").entry(key).or_default().push(self.docs.len() as u32);
        }
        self.docs.push(Some(doc));
        (self.text, self.held, self.largest) = (self.text + text, self.held + held, self.largest.max(held));
        if self.text >= limits.text_bytes || self.held >= limits.held_bytes {
            self.send(w)?;
        }
        Ok(())
    }

    /// The end of a batch of this much text and memory. A group ends here when a batch like this one would not fit any
    /// more: so a group ends with a batch, and a commit after it cuts no group short.
    pub fn batch_done(&mut self, w: &IndexWriter, text: usize, held: usize) -> Result<()> {
        let Some(limits) = self.limits.filter(|_| self.on()) else { return Ok(()) };
        if self.text + text > limits.text_bytes || self.held + held > limits.held_bytes {
            self.send(w)?;
        }
        self.pump(w, false)
    }

    /// Gives the collected group to a worker, when there is room for it (module doc, "The memory").
    pub fn send(&mut self, w: &IndexWriter) -> Result<()> {
        let held = std::mem::take(&mut self.held) + 2 * std::mem::take(&mut self.largest);
        (self.text, self.places) = (0, None);
        let docs = std::mem::take(&mut self.docs);
        if docs.iter().all(Option::is_none) {
            return Ok(());
        }
        let pool = self.pool.as_ref().expect("the groups are on");
        let all = pool.threads.len() + 1;
        let slots = self.slots(held);
        let mut running = pool.running.0.lock().unwrap();
        while *running + slots > all {
            running = pool.running.1.wait(running).unwrap();
        }
        *running += slots;
        let now = *running as u64;
        drop(running);
        self.counts[5].fetch_max(now, Relaxed);
        let (done, built) = mpsc::channel();
        self.groups += 1;
        self.count(0, 1);
        // The receiver lives as long as the pool holds one worker, and the pool has one.
        let _ = pool.jobs.as_ref().expect("the pool runs").send(Job { docs, slots, group: self.groups, done });
        self.queue.push_back(Step::Group(self.groups, built));
        self.pump(w, false)
    }

    /// Gives the front of the queue to the index writer, as far as it is ready. `all`: waits for every group.
    pub fn pump(&mut self, w: &IndexWriter, all: bool) -> Result<()> {
        loop {
            let built = match self.queue.front() {
                None => return Ok(()),
                Some(Step::Delete(_)) => {
                    if let Some(Step::Delete(q)) = self.queue.pop_front() {
                        w.delete_query(Box::new(q))?;
                    }
                    continue;
                }
                Some(Step::Group(n, built)) if all => built.recv().map_err(|_| mpsc::TryRecvError::Disconnected).map(|b| (*n, b)),
                Some(Step::Group(n, built)) => built.try_recv().map(|b| (*n, b)),
            };
            let (group, segments) = match built {
                Ok((n, built)) => (n, built.map_err(failed)?),
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => return Err(failed("a worker of a load ended".into())),
            };
            self.queue.pop_front();
            self.count(1, segments.len());
            for s in segments {
                self.born.lock().unwrap().insert(s.id(), group);
                w.add_segment(s)?;
            }
        }
    }

    /// The end of the groups for a commit: the collected one goes to a worker too. `settle` waits for them.
    pub fn flush(&mut self, w: &IndexWriter) -> Result<()> {
        match self.on() {
            true => self.send(w),
            false => Ok(()),
        }
    }

    /// Waits until the index writer has every document and every delete that came before this call.
    pub fn settle(&mut self, w: &IndexWriter) -> Result<()> {
        #[cfg(feature = "test-next-format")]
        {
            self.settled += 1;
        }
        self.flush(w)?;
        self.pump(w, true)
    }

    /// The delete of an `upsert` (one span id), or of a whole trace (all its span ids). `ids`: of the versions that were
    /// written since the last commit, `waiting` of them; `stored`: the last commit can hold one too.
    pub fn remove<'a>(&mut self, w: &IndexWriter, trace_id: &str, ids: impl Iterator<Item = &'a str>, waiting: usize, stored: bool, query: impl FnOnce() -> Box<dyn Query>) -> Result<()> {
        if !self.on() {
            return self.delete_now(w, query());
        }
        let gone: usize = ids.map(|id| self.take_out(trace_id, id)).sum();
        if waiting > gone {
            return self.delete(w, query());
        }
        match stored {
            // No version waits any more: only segments of the last commit can match, and the index writer has them all.
            true => self.delete_now(w, query()),
            false => Ok(()),
        }
    }

    /// A delete at its place in the order of the writes: at once when no group waits.
    fn delete(&mut self, w: &IndexWriter, query: Box<dyn Query>) -> Result<()> {
        self.pump(w, false)?;
        if self.queue.is_empty() {
            return self.delete_now(w, query);
        }
        self.count(3, 1);
        self.queue.push_back(Step::Delete(Before { query: query.into(), groups: self.groups, born: self.born.clone() }));
        Ok(())
    }

    /// A delete that the index writer gets at once: of documents that it has already. Every delete of the span index
    /// goes through here or through the queue (module doc).
    pub fn delete_now(&self, w: &IndexWriter, query: Box<dyn Query>) -> Result<()> {
        if self.limits.is_none() && self.groups == 0 && !self.always {
            w.delete_query(query)?; // a store that never makes a group (a server)
            return Ok(());
        }
        w.delete_query(Box::new(Before { query: query.into(), groups: self.groups, born: self.born.clone() }))?;
        Ok(())
    }

    /// Takes every document of this span out of the group that is collected. Says how many.
    fn take_out(&mut self, trace_id: &str, span_id: &str) -> usize {
        if self.docs.is_empty() {
            return 0;
        }
        if self.places.is_none() {
            let mut places: HashMap<u64, Vec<u32>> = HashMap::with_capacity(self.docs.len());
            for (i, doc) in self.docs.iter().enumerate() {
                let Some(doc) = doc else { continue };
                let [trace, span] = self.ids_of(doc);
                places.entry(self.key(&trace, &span)).or_default().push(i as u32);
            }
            self.places = Some(places);
        }
        let key = self.key(trace_id, span_id);
        let Some(mut at) = self.places.as_mut().and_then(|p| p.remove(&key)) else { return 0 };
        let before = at.len();
        // Two spans can have one hash: the ids decide.
        at.retain(|&i| {
            let doc = &self.docs[i as usize];
            let same = doc.as_ref().is_some_and(|d| self.ids_of(d) == [trace_id, span_id]);
            if same {
                self.docs[i as usize] = None;
            }
            !same
        });
        let gone = before - at.len();
        if !at.is_empty() {
            self.places.as_mut().expect("made above").insert(key, at);
        }
        self.count(2, gone);
        gone
    }
}

fn failed(why: String) -> Error {
    Error::Io(std::io::Error::other(format!("a segment of a load could not be written: {why}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(memory: usize, cores: usize) -> Option<Limits> {
        let opts = crate::Options { load_memory_bytes: Some(memory), ..Default::default() };
        limits(&opts, cores, 0)
    }

    /// The memory is shared out: what the groups can hold at once, with the rest of the store, is within the limit.
    #[test]
    fn the_parts_of_a_load_fit_its_memory() {
        for memory in [0, 256 << 20, 512 << 20, 1 << 30, 2 << 30, 3 << 30, 4 << 30, 16 << 30] {
            for cores in [1, 2, 3, 4, 8, 10, 16, 64, 192] {
                let Some(l) = of(memory, cores) else { continue };
                assert!(l.workers >= 2 && l.workers <= (cores - cores / 4).min(MAX_WORKERS), "{memory} {cores} {l:?}");
                assert!(l.held_bytes >= MIN_GROUP, "{memory} {cores} {l:?}");
                let groups = (l.workers + 2) * l.held_bytes.max(l.heap_bytes);
                assert!(groups + l.commit_facts + (256 << 20) + BASE <= memory, "{memory} {cores} {l:?}");
                // The open after a hard stop: every record of the log in memory.
                // .. up to the end of the group that the commit waits for.
                assert!((l.commit_text + l.held_bytes.min(l.text_bytes)) / 2 * 3 + l.commit_facts + BASE <= memory, "{memory} {cores} {l:?}");
                assert!(l.commit_log + l.held_bytes <= memory / 8 * 3 && l.commit_log > l.held_bytes, "{memory} {cores} {l:?}");
            }
        }
        assert_eq!(of(0, 64), None, "0 turns the groups off");
        assert_eq!(of(4 << 30, 3), None);
        assert_eq!(of(4 << 30, 16).unwrap().workers, 12);
        assert_eq!(of(2 << 30, 8).unwrap().workers, 6, "a laptop with 8 GB and 8 CPUs");
        assert!(of(1230 << 20, 8).is_some() && of(1200 << 20, 8).is_none(), "the number in the docs of `Options::load_memory_bytes`");
        // A store that its owner made small takes no big load by itself.
        let small = crate::Options { max_queued_bytes: 32 << 20, writer_heap_bytes: 32 << 20, ..Default::default() };
        assert_eq!(limits(&small, 16, 0), None);
    }

    /// With pieces: the workers and the groups of a load without, and up to a sixteenth more in a group.
    fn as_without_pieces(on: Option<Limits>, off: Option<Limits>, memory: usize) -> Option<Limits> {
        let Some(l) = on else {
            assert_eq!(off, None, "{memory}");
            return None;
        };
        let held = off.expect("groups with pieces and none without").held_bytes;
        assert!((held..=held / 16 * 17 + 16).contains(&l.held_bytes) && l.held_bytes == l.heap_bytes, "{memory} {l:?}");
        assert!(l.held_bytes >= held / 100 * 106 || l.commit_facts < memory / 16 + 32, "{memory} {l:?}: the facts have room for more");
        assert!(l.commit_facts >= memory / 16, "{memory} {l:?}");
        assert_eq!(l.commit_log + l.held_bytes, memory / 8 * 3, "{memory} {l:?}");
        let same = Limits { held_bytes: held, heap_bytes: held, commit_log: memory / 8 * 3 - held, commit_facts: 0, ..l };
        assert_eq!(Some(same), off.map(|l| Limits { commit_facts: 0, ..l }), "{memory}");
        on
    }

    /// A store with pieces: the writer's account W comes off the part of the facts. The workers and the groups are those
    /// of a store without, and the sum stays within the limit.
    #[test]
    fn the_account_of_the_pieces_is_a_part_of_the_memory_of_a_load() {
        let w = crate::plan::budget::WRITER_BYTES + crate::seen::SEEN_BYTES;
        let mut some = 0;
        for mb in (1000..4200).step_by(50) {
            for cores in [4, 8, 16, 64] {
                let opts = crate::Options { load_memory_bytes: Some(mb << 20), ..Default::default() };
                let (off, on) = (limits(&opts, cores, 0), limits(&opts, cores, w));
                let Some(l) = as_without_pieces(on, off, mb << 20) else { continue };
                some += 1;
                let groups = (l.workers + 2) * l.held_bytes.max(l.heap_bytes);
                assert!(groups + l.commit_facts + (256 << 20) + BASE + w <= mb << 20, "{mb} {cores} {l:?}");
                assert!((l.commit_text + l.held_bytes.min(l.text_bytes)) / 2 * 3 + l.commit_facts + BASE + w <= mb << 20, "{mb} {cores} {l:?}");
            }
        }
        assert!(some > 100, "{some}");
        let least = |pieces: usize| (1000..4200).find(|mb| limits(&crate::Options { load_memory_bytes: Some(mb << 20), ..Default::default() }, 8, pieces).is_some());
        assert_eq!((least(0), least(w)), (Some(1225), Some(1225)), "the number in the docs of `Options::load_memory_bytes`");
    }

    /// `magpie-server import` with every memory limit (`store_options` in its `import.rs`; the numbers are copied): with
    /// pieces it has the workers and the groups of one without.
    #[test]
    fn import_with_pieces() {
        let w = crate::plan::budget::WRITER_BYTES + crate::seen::SEEN_BYTES;
        let mut least = None;
        for mb in 64..4200 {
            let memory = mb << 20;
            let opts = crate::Options {
                load_memory_bytes: Some((memory / 4 * 3).max((memory / 8 * 7).min(896 << 20))),
                max_queued_bytes: (memory / 4).min(128 << 20),
                writer_heap_bytes: (memory / 4).max(16 << 20),
                trace_cache_spans: (memory / 16 / 450).min(500_000),
                ..Default::default()
            };
            for cores in [4, 8, 10, 16, 64] {
                let (off, on) = (limits(&opts, cores, 0), limits(&opts, cores, w));
                least = least.or(as_without_pieces(on, off, opts.load_memory_bytes.unwrap()).map(|_| mb));
            }
        }
        assert_eq!(least, Some(971), "the least `--memory-mb` with workers, with pieces and without");
    }

    /// A document that is larger than a group gets its room before the writer thread makes it (D645): the group that is
    /// collected goes to a worker, and the room is there only when the groups in work have ended.
    #[test]
    fn the_room_of_a_large_document_comes_first() {
        let index = Index::create_in_ram(crate::span::schema());
        crate::tokenizer::register(&index);
        let w: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
        let ids = ["trace_id", "span_id"].map(|f| index.schema().get_field(f).unwrap());
        let l = Limits { slow_ms: 0, ..of(2 << 30, 4).unwrap() };
        let mut b = Bulk::new(Some(l), &index, ids, Counts::default());
        assert!(b.start_at(usize::MAX));
        let pool = b.pool.as_ref().unwrap();
        let running = pool.running.clone();
        *running.0.lock().unwrap() = pool.threads.len() + 1; // the groups in work have the whole budget
        b.add(&w, TantivyDocument::default(), 10, 10).unwrap();
        b.room(&w, (l.held_bytes - 10, 0)).unwrap();
        assert_eq!(b.docs.len(), 1, "it fits in the group: nothing to wait for");
        let ended = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                ended.store(true, Relaxed);
                *running.0.lock().unwrap() = 0;
                running.1.notify_all();
            });
            b.docs.clear();
            b.held = 0;
            b.room(&w, (l.held_bytes + 1, 0)).unwrap();
            assert!(ended.load(Relaxed), "the room was given while the groups in work had it");
        });
        // A group that is collected goes out first, and a store that makes no groups has nothing to wait for.
        b.add(&w, TantivyDocument::default(), 10, 10).unwrap();
        b.room(&w, (l.held_bytes - 800, 100)).unwrap();
        assert!(b.docs.is_empty() && b.groups == 1, "{} {}", b.docs.len(), b.groups);
        b.end();
        assert_eq!(b.room(&w, (usize::MAX, 3)).unwrap(), (usize::MAX, 3));
    }

    #[test]
    fn the_limit_of_a_container_is_read() {
        let dir = tempfile_dir("cgroup");
        let put = |at: &str, text: &str| {
            let file = dir.join(at);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        assert_eq!(group_limit(&dir, "0::/\n"), None);
        put("memory.max", "max\n");
        assert_eq!(group_limit(&dir, "0::/\n"), None, "`max` is no limit");
        put("a/memory.max", "1000\n");
        put("a/b/memory.max", "max\n");
        assert_eq!(group_limit(&dir, "0::/a/b\n"), Some(1000), "the group above has the limit");
        put("memory.max", "700\n");
        assert_eq!(group_limit(&dir, "0::/a/b\n"), Some(700));
        put("memory/docker/x/memory.limit_in_bytes", "500\n");
        assert_eq!(group_limit(&dir, "5:cpu,memory:/docker/x\n4:pids:/docker/y\n"), Some(500), "version 1");
        assert_eq!(group_limit(&dir, ""), Some(700), "no groups named: the root");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(machine_memory().is_none_or(|m| m > 1 << 20));
    }

    /// A heap that gets full in the last eighth of a group leaves no small segment behind it; one that is full before does
    /// end its segment.
    #[test]
    fn the_end_of_a_group_is_no_segment_of_its_own() {
        let index = Index::create_in_ram(crate::span::schema());
        crate::tokenizer::register(&index);
        let input = index.schema().get_field("input").unwrap();
        let docs: Vec<TantivyDocument> = (0..2000).map(|i| {
            let mut d = TantivyDocument::default();
            d.add_text(input, (0..100).map(|w| format!("w{} ", (i * 100 + w) * 7919)).collect::<String>());
            d
        }).collect();
        let mut w = SegmentWriter::for_segment(64 << 20, index.new_segment()).unwrap();
        docs.iter().for_each(|d| drop(w.add_document(AddOperation { opstamp: 0, document: d.clone() }).unwrap()));
        let all = w.mem_usage();
        // The documents of each segment, for heaps from less than two thirds of what the index needs to all of it.
        let built: Vec<Vec<u32>> = (all / 3 * 2..all).step_by(1 << 20).map(|heap| {
            let segments = build(&index, docs.iter().cloned().map(Some).collect(), heap, &AtomicBool::new(false)).unwrap();
            segments.iter().map(|s| s.max_doc()).collect()
        }).collect();
        assert!(built.iter().all(|s| s.iter().sum::<u32>() == 2000 && s.last().is_some_and(|last| *last > 250)), "{all} {built:?}");
        assert!(built[0].len() > 1 && built.last().unwrap().len() == 1, "{all} {built:?}");
    }

    /// The trap of the swap of a pack (docs/pack-design.md 5.4): Tantivy can give a segment from `add_segment` the
    /// deletes that were pushed BEFORE the call. A replaced span pushed "remove span X"; the ready segment of a pack
    /// job holds the new copy of X. `add_ready` makes the segment a group of its own, and a delete that is a `Before`
    /// passes over it. The same calls with a plain delete lose the copy: so the test proves the guard, and it fails
    /// when Tantivy stops giving old deletes to such a segment (then the guard has nothing to do).
    #[cfg(feature = "test-next-format")]
    #[test]
    fn a_ready_segment_is_not_reached_by_a_delete_that_came_before_it() {
        use tantivy::collector::Count;
        use tantivy::query::TermQuery;
        use tantivy::schema::IndexRecordOption;
        use tantivy::Term;
        let left = |always: bool| -> usize {
            let index = Index::create_in_ram(crate::span::schema());
            crate::tokenizer::register(&index);
            let schema = index.schema();
            let (trace, span, name) = (schema.get_field("trace_id").unwrap(), schema.get_field("span_id").unwrap(), schema.get_field("name").unwrap());
            let doc = |n: &str| {
                let mut d = TantivyDocument::default();
                d.add_text(trace, "t");
                d.add_text(span, "x");
                d.add_text(name, n);
                d
            };
            let mut w: IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
            w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
            w.add_document(doc("old")).unwrap();
            w.commit().unwrap();
            let mut bulk = Bulk::new(None, &index, [trace, span], Counts::default()).wrap_always(always);
            // The delete of a replaced span, with the index writer and in no commit yet.
            let gone = || -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(trace, "t"), IndexRecordOption::Basic)) };
            bulk.delete_now(&w, gone()).unwrap();
            // The ready segment, with the new copy.
            let segment = index.new_segment();
            let mut ready = SegmentWriter::for_segment(16 << 20, segment.clone()).unwrap();
            ready.add_document(AddOperation { opstamp: 0, document: doc("new") }).unwrap();
            let n = ready.max_doc();
            ready.finalize().unwrap();
            let meta = segment.with_max_doc(n).meta().clone();
            meta.untrack_temp_docstore();
            bulk.add_ready(&w, meta).unwrap();
            w.commit().unwrap();
            let searcher = index.reader().unwrap().searcher();
            assert_eq!(searcher.search(&TermQuery::new(Term::from_field_text(name, "old"), IndexRecordOption::Basic), &Count).unwrap(), 0, "the old copy is deleted");
            searcher.search(&TermQuery::new(Term::from_field_text(name, "new"), IndexRecordOption::Basic), &Count).unwrap()
        };
        assert_eq!(left(true), 1, "the copy of the ready segment was deleted by a delete that came before it");
        assert_eq!(left(false), 0, "a plain delete did not reach the ready segment: this test no longer proves the guard");
    }

    fn tempfile_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("magpie-bulk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
