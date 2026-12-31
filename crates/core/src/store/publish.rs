//! The publish of a pack, on the writer thread (ANU-157; docs/pack-design.md 5.2 to 5.5, gate 5 of section 13;
//! docs/agent-pack-job.md). Only a build with the test feature `test-next-format` has this file.
//!
//! The JOB (store/pack_job.rs) runs on a thread of its own and never holds the writer. The writer thread does three
//! small things for it, and all of them are here:
//!
//! - `Writer::pack_watch`: it takes the candidate traces of a job, refuses those with a write that waits or that
//!   came lately, and WATCHES the rest. From then on a write, a replace, a delete, a drop, a rebuild or a purge that
//!   touches one of them cancels the whole job (`Writer::pack_touch` and its sisters: the touched rule of 5.2).
//! - `Writer::pack_publish`: the swap of 5.4. One delete, one ready segment, one commit of the span index alone.
//! - `clean_packs`: at the open of a writer, every file of `packs/` that the commit does not name goes (5.5).
//!
//! What a publish keeps of the test publish of gate 3: the texts were read WHOLE through `owners::Texts`; the file
//! and the segment were checked before the first change; the pack is open as a file BEFORE the commit that names
//! it; the commit has the write-log number of the commit before; `forget_nums`, then `show`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;

use tantivy::SegmentMeta;

use super::delete::ByNum;
use super::*;
use crate::pack::write::Made;
use crate::packs::{self, Named, Set};
use crate::query::NumSet;

/// What one job did (`testing::pack_now`, `testing::publish_packs`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Published {
    /// The id of the new pack. None: no document was packed, and nothing changed.
    pub pack: Option<u64>,
    /// Its file name in `packs/`.
    pub file: String,
    /// The traces that have a document in it.
    pub traces: Vec<String>,
    /// The traces that stay live, each with the limit of the writer that it is over (`pack::write::Over`).
    pub over: Vec<(String, String)>,
    /// The traces that stay live because a text of them could not be read, each with the error (6.2, step 2).
    pub unread: Vec<(String, String)>,
    /// Rows of the pack: one for each document.
    pub rows: u32,
    /// Bytes of the file, of its new text, and of the whole texts (inputs and outputs) that went into it.
    pub bytes: u64,
    pub new_text: u64,
    pub whole_text: u64,
    /// The pack has fewer lists, or fewer common keys, than the rule gives (`Made::lists_over_room`,
    /// `Made::common_left_out`). It costs time of a search only.
    pub lists_over_room: bool,
    pub common_left_out: [u64; 2],
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// One pack is published, in one commit.
    Done(Published),
    /// No pack: there was nothing to pack, or too little. The text says which. Nothing changed.
    Nothing(String, Published),
    /// The touched rule (5.2): something touched a candidate, or a drop or a purge came. Nothing changed, the files
    /// of the job are gone.
    Cancelled(String),
    /// The job failed: the check found a difference, the disk gave an error. Nothing changed, the files are gone,
    /// the traces stay live.
    Failed(String),
}

/// The status of the packs of a store (`Store::pack_status`; docs/pack-design.md section 11). The counts of jobs
/// are of this process.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PackStatus {
    /// Packs that the last commit names, and the bytes of their files.
    pub packs: u64,
    pub bytes: u64,
    /// Rows of those packs; of them, rows that a live document names, and rows that none names (section 9).
    pub rows: u64,
    pub rows_live: u64,
    pub rows_dead: u64,
    /// Rows that the packs hold empty: no live document named them when their pack was made again (gate 8).
    pub rows_emptied: u64,
    /// Traces that a job of this process found over a limit of a pack, and traces that it could not read.
    pub traces_over_limit: u64,
    pub traces_unread: u64,
    pub jobs_done: u64,
    pub jobs_cancelled: u64,
    pub jobs_failed: u64,
    /// Jobs that found nothing, or too little, to pack.
    pub jobs_nothing: u64,
    /// Documents whose texts the jobs read: more than the rows, when a job read what it did not pack.
    pub documents_read: u64,
    /// The last error: of a job that failed, or of a trace that could not be read.
    pub last_error: Option<String>,
    /// When the last pack was published (ms since 1970). None: none by this process.
    pub last_pack_ms: Option<i64>,
    /// Packs of this process with fewer lists, and common keys that were left out (pack-join-fixes.md).
    pub lists_over_room: u64,
    pub common_left_out: [u64; 2],
    /// Packs that this process made again (a new generation), and packs with no live row that it let go (gate 8).
    pub packs_again: u64,
    pub packs_let_go: u64,
    /// Of `packs_again`, those of a round of the rule of the background (the thread of the jobs, or a test that asks
    /// for the rule). The others are of purges.
    pub packs_again_rule: u64,
    /// Rounds of the background that failed to make a pack again: the pack stays as it was (`last_error`).
    pub again_failed: u64,
}

/// `testing::publish_wrong`: the next jobs of this process write documents against rule I4. No file of a pack is
/// wrong: only the documents. 0: a right job.
///
/// 1: the first document keeps a text of its own. 2: the second document names the row of the first. 3: the first
/// document names a row after the last one of the pack. 4: the first document has `pk_row` and no `pk_pack`. 5: the
/// first document has a word of a words field. 6: the first document has an own piece in a column. 7: the first
/// document has a fact that its source has not (a second name). 8: the first document names another pack.
/// 9: the first document has a fact in a column that its source has not (a second count of tokens).
///
/// 1 to 9: step 6 of the check (5.3) is left out, so the documents are published: for the tests of rule I4 and of
/// the readers. 101 to 109: the same documents with the check on: the job must fail.
pub(crate) static WRONG: AtomicU64 = AtomicU64::new(0);

/// `testing::PACK_ABORT_AT`: the process ends itself (`abort`) when a job or a publish comes to this step. 0: never.
/// The steps: `STEPS`.
pub static ABORT_AT: AtomicU64 = AtomicU64::new(0);

/// The steps of a job and of its publish where a test can stop the process or look (`testing::PACK_STEPS`).
pub const STEPS: [(u64, &str); 12] = [
    (11, "job: the candidates of the snapshot are found, the writer is not asked yet"),
    (10, "job: the writer watches the candidates"),
    (1, "job: the pack file is written and flushed"),
    (2, "job: the segment is made and the check passed"),
    (12, "job: its last look at the watch is done, the writer is not asked yet"),
    (3, "publish: what waited is committed (5.4, step 1)"),
    (4, "publish: no group waits, the pack is open (step 3)"),
    (5, "publish: the delete is with the index writer (step 4)"),
    (6, "publish: the segment is with the index writer (step 5)"),
    (7, "publish: the commit is prepared and not made (step 6)"),
    (8, "publish: the commit is made (step 6)"),
    (9, "publish: the cache forgot the traces, the snapshot is shown (step 7)"),
];

/// A step of a job or of a publish (`STEPS`): the process ends here when a test asked for it.
pub(crate) fn step(n: u64) {
    if ABORT_AT.load(Relaxed) == n {
        std::process::abort();
    }
}

/// The candidates of one job, as the writer watches them (the touched rule, 5.2). The job and the writer share it:
/// the writer cancels, the job lets go of the traces that it does not pack.
#[derive(Default)]
pub(crate) struct Watch {
    /// The numbers and the ids of the watched traces.
    set: Mutex<(HashSet<u64>, HashSet<String>)>,
    /// Why the job is cancelled.
    why: Mutex<Option<String>>,
    /// The job looks here between two documents.
    pub stop: AtomicBool,
    /// The job has ended: the writer forgets the watch at its next look.
    pub done: AtomicBool,
}

impl Watch {
    pub fn cancel(&self, why: impl FnOnce() -> String) {
        let mut said = self.why.lock().unwrap();
        if said.is_none() {
            *said = Some(why());
        }
        self.stop.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> Option<String> {
        self.why.lock().unwrap().clone()
    }

    /// The job does not pack this trace (over a limit, not read, the pack is full): a touch of it cancels nothing.
    pub fn let_go(&self, num: u64, id: &str) {
        let mut set = self.set.lock().unwrap();
        set.0.remove(&num);
        set.1.remove(id);
    }
}

/// The candidates of a job, for the writer: the snapshot they come from, and their numbers and ids.
pub(crate) struct Ask {
    /// `SearcherGeneration::generation_id` of the span searcher that the job read.
    pub generation: u64,
    pub traces: Vec<(u64, String)>,
    /// A trace with a write in this time is no candidate (5.1: one hour).
    pub quiet: Duration,
    /// `testing::PACK_LATER_READER`.
    pub later_reader: bool,
}

pub(crate) enum Watched {
    /// The writer has shown another snapshot since: take the new one and ask again.
    Stale,
    /// Another job runs.
    Busy,
    /// The writer watches. `refused`: the candidates with a write that waits for a commit or that came lately; they
    /// are not watched. `id`: the id that the pack of this job gets.
    Yes { watch: Arc<Watch>, refused: Vec<u64>, id: u64 },
}

/// What a job gives the writer for the swap.
pub(crate) struct Ready {
    pub watch: Arc<Watch>,
    pub nums: NumSet,
    /// The segment of the facts: one document for each row, in the order of the rows.
    pub segment: SegmentMeta,
    pub named: Named,
    pub made: Made,
    pub out: Published,
}

/// What the writer thread keeps for the pack jobs of its store.
#[derive(Default)]
pub(crate) struct Packer {
    watch: Option<Arc<Watch>>,
    /// The last write to each trace, by its number: a trace with a write in the last hour is no candidate (5.1).
    /// Emptied of old entries at each ask, and when it is twice as long as after the last time (`forget_at`): with no
    /// job that asks it holds the traces of the last hour, not every trace of the process.
    recent: HashMap<u64, Instant>,
    forget_at: usize,
    /// How long an entry is kept. None: no job of this store asks for a quiet time (no `Options::pack_after`), and
    /// nothing is kept.
    keep: Option<Duration>,
    /// When the writer looks next for old text of packed spans (`Writer::dead_text_look`). None: nothing waits.
    pub look_at: Option<Instant>,
    /// `testing::pack_swaps`: publishes, and commits that a publish made first because a write waited (5.4, step 1).
    /// Then `testing::pack_writer_counts`: `Bulk::settled` at the last publish, and the length of `recent`.
    pub swaps: Arc<[AtomicU64; 5]>,
}

/// The time of 5.1: this process saw no write to a candidate for this long.
pub(crate) const QUIET: Duration = Duration::from_secs(3600);

impl Packer {
    pub fn new(keep: Option<Duration>) -> Packer {
        Packer { keep, ..Packer::default() }
    }

    /// Lets go of the writes that are too old to matter.
    fn forget(&mut self, now: Instant) {
        let keep = self.keep.unwrap_or_default();
        self.recent.retain(|_, at| now.duration_since(*at) < keep);
        self.forget_at = (2 * self.recent.len()).max(1024);
        if self.recent.capacity() > 4 * self.forget_at {
            self.recent.shrink_to(self.forget_at);
        }
        self.swaps[3].store(self.recent.len() as u64, Relaxed);
    }
}

impl Writer {
    fn watch(&mut self) -> Option<&Arc<Watch>> {
        if self.packer.watch.as_ref().is_some_and(|w| w.done.load(Relaxed)) {
            self.packer.watch = None;
        }
        self.packer.watch.as_ref()
    }

    /// A write or a replace of a span of this trace (`apply`), or a rebuild of one of its hours.
    pub(super) fn pack_touch(&mut self, num: u64, id: &str, what: &str) {
        if self.packer.keep.is_some() {
            let now = Instant::now();
            self.packer.recent.insert(num, now);
            if self.packer.recent.len() >= self.packer.forget_at {
                self.packer.forget(now);
            }
        }
        self.packer.swaps[3].store(self.packer.recent.len() as u64, Relaxed);
        if let Some(w) = self.watch() {
            let hit = {
                let set = w.set.lock().unwrap();
                set.0.contains(&num) || set.1.contains(id)
            };
            if hit {
                w.cancel(|| format!("{what} trace {id:?}, a candidate of the job"));
            }
        }
    }

    /// A delete of this trace (`delete_trace`): its number is not known here.
    pub(super) fn pack_touch_id(&mut self, id: &str) {
        if let Some(w) = self.watch() {
            if w.set.lock().unwrap().1.contains(id) {
                w.cancel(|| format!("a delete of trace {id:?}, a candidate of the job"));
            }
        }
    }

    /// A delete of these traces (`delete_traces`).
    pub(super) fn pack_touch_nums(&mut self, nums: &NumSet) {
        if let Some(w) = self.watch() {
            if w.set.lock().unwrap().0.iter().any(|n| nums.contains(*n)) {
                w.cancel(|| "a delete of traces took a candidate of the job".to_string());
            }
        }
    }

    /// A change of the whole store: a drop by time, a purge.
    pub(super) fn pack_cancel(&mut self, why: &str) {
        if let Some(w) = self.watch() {
            w.cancel(|| why.to_string());
        }
    }

    /// The start of a job (5.2, step 1): the writer gets the numbers of the candidate traces.
    pub(super) fn pack_watch(&mut self, ask: Ask) -> Watched {
        if self.watch().is_some() {
            return Watched::Busy;
        }
        if ask.later_reader {
            let _ = self.reader.reload(); // a test: a later snapshot that is not shown
        }
        // The job read the snapshot that the store shows now, and the reader of the writer has no later one: so the
        // snapshot holds every committed document, and what is not committed is in `pending`.
        let shown = self.snap.lock().unwrap().0.generation().generation_id();
        if shown != ask.generation || self.reader.searcher().generation().generation_id() != ask.generation {
            return Watched::Stale;
        }
        let now = Instant::now();
        self.packer.forget(now);
        let (mut set, mut refused) = ((HashSet::new(), HashSet::new()), Vec::new());
        for (num, id) in ask.traces {
            let lately = self.packer.recent.get(&num).is_some_and(|at| now.duration_since(*at) < ask.quiet);
            if lately || self.pending.contains_key(&id) {
                refused.push(num);
            } else {
                set.0.insert(num);
                set.1.insert(id);
            }
        }
        let watch = Arc::new(Watch { set: Mutex::new(set), ..Watch::default() });
        self.packer.watch = Some(watch.clone());
        Watched::Yes { watch, refused, id: self.next_pack }
    }

    /// The publish of 5.4. The error says if the index was changed before it: (false, ..) is an answer, and nothing
    /// of the store changed; (true, ..) is a failure of the writer (D68): the next open applies the log again, and
    /// removes the file of the pack (`clean_packs`).
    pub(super) fn pack_publish(&mut self, ready: Ready) -> std::result::Result<Outcome, (bool, Error)> {
        let (before, after) = (|e: Error| (false, e), |e: Error| (true, e));
        let Ready { watch, nums, segment, named, made, mut out } = ready;
        if !self.watch().is_some_and(|w| Arc::ptr_eq(w, &watch)) {
            return Err(before(refuse("the pack was not published: the writer does not watch this job".into())));
        }
        if named.id != self.next_pack {
            return Err(before(refuse(format!("the pack was not published: it has the id {}, and the next pack of the store is {}", named.id, self.next_pack))));
        }
        // 1. What waits is committed first: the swap commit holds the swap and nothing else. (That commit can
        // rebuild an hour or take a write that touches a candidate: both cancel, and step 2 sees it.)
        if self.dirty {
            self.packer.swaps[1].fetch_add(1, Relaxed);
            self.commit().map_err(after)?;
        }
        step(3);
        // 2. Is a candidate touched since the snapshot of the job?
        if let Some(why) = watch.cancelled() {
            return Ok(Outcome::Cancelled(why));
        }
        // 3. No group of a load waits. And the pack is open as a file BEFORE the commit that names it: a snapshot is
        // never shown with a pack that is not open.
        self.bulk.settle(&self.index).map_err(after)?;
        let mut list = self.packs.clone();
        list.push(named.clone());
        let new_set = Set::open(&self.pack_dir.0, &list, &self.pack_set).map_err(before)?;
        let seq = match self.index.index().load_metas().map_err(|e| before(e.into()))?.payload {
            Some(p) => payload_seq(&p, "the span index").map_err(before)?,
            None => return Err(before(refuse("the span index has no commit to publish a pack at".into()))),
        };
        step(4);
        // (For step 8: the deleted documents of each segment before the delete of this swap.)
        let had: HashMap<SegmentId, u32> = self.index.index().searchable_segment_metas().map_err(|e| before(e.into()))?.iter().map(|m| (m.id(), m.num_deleted_docs())).collect();
        // 4. One delete: "the trace number is one of these AND the document has no `pk_row`".
        let nums = Arc::new(nums);
        self.bulk.delete_before_ready(&self.index, Box::new(packs::Unpacked(Box::new(ByNum::new(nums.clone(), true))))).map_err(after)?;
        step(5);
        // 5. The ready segment of the job. No delete that the index writer got before this call reaches it
        // (`Bulk::add_ready`).
        self.bulk.add_ready(&self.index, segment).map_err(after)?;
        step(6);
        // 6. One commit of the span index ALONE, at the write-log number of the last commit of both indexes, with the
        // pack in its payload. The traces index does not change: no summary changes.
        (|| -> Result<()> {
            self.packs = new_set.named();
            self.next_pack = named.id + 1;
            let committing = testing::Committing::new();
            let payload = self.span_payload(seq);
            let mut prepared = self.index.prepare_commit()?;
            prepared.set_payload(&payload);
            step(7);
            self.last_opstamp = prepared.commit()?;
            drop(committing);
            step(8);
            self.reader.reload()?;
            Ok(())
        })()
        .map_err(after)?;
        // 7. The cache of the writer still has tables with pieces whose owners have left: the next span of such a
        // trace would point to nothing (6.2, step 5). `next_piece`, `text_bytes` and `spans` do not change: this is
        // no write. Then the new snapshot: the searcher and its packs in one step.
        self.cache.forget_nums(&nums);
        self.pack_set = new_set;
        self.show();
        watch.done.store(true, Relaxed);
        self.packer.watch = None;
        self.packer.swaps[0].fetch_add(1, Relaxed);
        self.packer.swaps[2].store(self.bulk.settled, Relaxed);
        step(9);
        // 8. The old text leaves the disk (5.6, D-pack-fs-8): a segment that this swap took documents out of, and
        // that is now more than 30% dead, is written again alone, in the background. The merge rule would let it
        // wait for 8 neighbours, which never come in a store with no more writes. An error here loses nothing: the
        // pack is published, and the next look comes back to the segment (`dead_text_look`).
        if let Ok(now) = self.index.index().searchable_segment_metas() {
            let touched: HashSet<SegmentId> = now.iter().filter(|m| m.num_deleted_docs() > had.get(&m.id()).copied().unwrap_or(0)).map(|m| m.id()).collect();
            self.write_dead_again(&touched);
        }
        out.pack = Some(named.id);
        out.file = named.file;
        (out.rows, out.bytes, out.new_text) = (made.rows, made.bytes, made.new_text);
        (out.lists_over_room, out.common_left_out) = (made.lists_over_room, made.common_left_out);
        Ok(Outcome::Done(out))
    }

    /// Writes the segments of `touched` that are over the line again, each alone, in the background. With one over the
    /// line the writer looks again a minute later: a merge can hold it, the disk can have no room, a rewrite can fail.
    fn write_dead_again(&mut self, touched: &HashSet<SegmentId>) {
        let (now, wait) = self.span_rule.dead_alone(touched);
        self.packer.look_at = (!now.is_empty() || wait > 0).then(|| Instant::now() + self.minute());
        for id in now {
            drop(self.index.merge(&[id]));
            // The readers follow the end of the merge with no commit (`follow_merges`): then the old files go.
            self.joining = true;
            self.packer.swaps[4].fetch_add(1, Relaxed);
        }
    }

    /// The look for old text of packed spans that no rewrite took off the disk: once after the open of a store with
    /// packs (the process can have stopped between a swap and its rewrite), and a minute after a swap or a look that
    /// had a segment over the line. It ends when none is left.
    ///
    /// With no segment over the line it reads no file of a segment but the times that the merge rule reads too.
    pub(super) fn dead_text_look(&mut self) {
        self.packer.look_at = None;
        if self.packs.is_empty() {
            return;
        }
        let later = Instant::now() + self.minute();
        if self.holding || self.bulk.on() {
            self.packer.look_at = Some(later); // a load runs: its merges wait too
            return;
        }
        match self.with_packed_text() {
            Ok(segments) => self.write_dead_again(&segments),
            Err(_) => self.packer.look_at = Some(later), // a merge just took the files of a segment
        }
    }

    /// The segments over the line with a dead document that a pack job took out: one with no `pk_row`, of a trace that
    /// has a packed document. (A trace that got spans after it was packed can have a replaced one there: its segment
    /// is written again too.) The dead documents of plain replaces and deletes wait for the rule, as in a store with
    /// no pack.
    fn with_packed_text(&self) -> Result<HashSet<SegmentId>> {
        let over = self.span_rule.over_the_line();
        if over.is_empty() {
            return Ok(HashSet::new());
        }
        let index = self.index.index();
        let open = |m: &SegmentMeta| SegmentReader::open(&index.segment(m.clone()));
        // The traces of the dead documents of each.
        let mut waits: Vec<(SegmentId, HashSet<u64>)> = Vec::new();
        for m in &over {
            let seg = open(m)?;
            let (num, rows) = (seg.fast_fields().u64(f::TRACE_NUM)?, packs::column(&seg, f::PK_ROW)?);
            let dead = (0..seg.max_doc()).filter(|d| seg.is_deleted(*d) && rows.first(*d).is_none());
            waits.push((m.id(), dead.filter_map(|d| num.first(d)).collect()));
        }
        let mut out = HashSet::new();
        for m in index.searchable_segment_metas()? {
            let seg = open(&m)?;
            let Some(rows) = packs::row_column(&self.fields, &seg)? else { continue };
            let num = seg.fast_fields().u64(f::TRACE_NUM)?;
            for n in (0..seg.max_doc()).filter(|d| rows.first(*d).is_some()).filter_map(|d| num.first(d)) {
                waits.retain(|(id, nums)| {
                    let has = nums.contains(&n);
                    if has {
                        out.insert(*id);
                    }
                    !has
                });
                if waits.is_empty() {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }
}

/// The clean-up of `packs/` at the open of a writer (5.5): every file and every folder there that the last commit
/// does not name goes: the pack of a job that did not publish, its temporary files, a pack that a commit let go.
/// Only the writer does this, under its lock, before any job starts. A name that cannot be removed is an error of
/// the open: such a file holds text of users.
pub(super) fn clean_packs(dir: &Path, named: &[Named]) -> Result<u64> {
    let folder = dir.join(packs::DIR);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut gone = 0;
    for e in entries {
        let e = e?;
        let name = e.file_name();
        if named.iter().any(|n| name == n.file.as_str()) {
            continue;
        }
        // A name that went since the folder was read (a drop removes its files next to a purge) is gone.
        let removed = match e.file_type() {
            Ok(kind) if kind.is_dir() => fs::remove_dir_all(e.path()),
            Ok(_) => fs::remove_file(e.path()),
            Err(err) => Err(err),
        };
        match removed {
            Ok(()) => gone += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(Error::Io(std::io::Error::new(err.kind(), format!("{}: a file of no commit in the folder of the packs cannot be removed: {err}", e.path().display())))),
        }
    }
    if gone > 0 {
        crate::dir::to_disk(&fs::File::open(&folder)?)?;
    }
    Ok(gone)
}
