//! The pack JOB (ANU-157; docs/pack-design.md 5.1 to 5.3, gate 5 of section 13; docs/agent-pack-job.md). Only a
//! build with the test feature `test-next-format` has this file.
//!
//! One job makes one pack. It runs on a thread of its own (`thread`: `Options::pack_after`), or on the thread of a
//! test (`testing::pack_now`). It never holds the writer: it sends the writer thread two messages (store/publish.rs).
//!
//! 1. It takes the snapshot that the store shows, and finds the CANDIDATE traces in its columns (5.1).
//! 2. The writer watches them (`Msg::PackWatch`): from now on a touch of one cancels the job.
//! 3. It reads each document of each candidate ONCE: the whole texts through `owners::Texts`, the facts from the
//!    stored document and the columns. The texts go to the pack writer and to a temporary file (for the check), the
//!    facts go into a new segment of the span index, in the order of the rows, with `pk_pack` and `pk_row`.
//! 4. It writes the pack file, and flushes the file and the folder.
//! 5. The check before a publish (5.3): steps 1 to 5 are `pack::check::check` against the texts of the temporary
//!    file. Step 6 is `check_segment`: each document of the new segment has the facts of its source, and names its
//!    own row, and no two documents name one row.
//! 6. The writer swaps (`Msg::PackPublish`, `Writer::pack_publish`).
//!
//! A job that does not publish removes its pack file, its temporary files and the files of its segment (`Leftovers`).
//! After a stop of the process an open removes them (`clean_packs`, `remove_unfinished`).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};

use tantivy::columnar::DynamicColumn;
use tantivy::index::SegmentId;
use tantivy::indexer::{AddOperation, SegmentWriter};
use tantivy::schema::OwnedValue;
use tantivy::{DocAddress, SegmentMeta};

use super::publish::{step, Ask, Outcome, PackStatus, Published, Ready, Watch, Watched, QUIET, WRONG};
use super::*;
use crate::owners::{Owners, Texts, REBUILD_CACHE};
use crate::pack::format::MAX_PACK_ROWS;
use crate::pack::util::Fault;
use crate::pack::write::{Over, Shape, SHAPE};
use crate::pack::{check, write};
use crate::packs::{self, Named};
use crate::query::NumSet;

/// A pack is closed at this much new text, and none is made below `MIN_NEW` (5.1, a proposal of the design).
pub const CLOSE_AT: u64 = 64 << 20;
pub const MIN_NEW: u64 = 16 << 20;
/// The job looks at this many candidates at most in one run, the oldest first.
const MAX_CANDIDATES: usize = 1 << 16;
/// And at this many of their documents (16 bytes each): some packs full of rows.
const MAX_DOCUMENTS: usize = 4 * MAX_PACK_ROWS;
/// The budget that the segment of the facts is made with: Tantivy takes the size of its first tables from it, and
/// nothing asks it later. The bound is `MAX_FACTS`.
const SEGMENT_HEAP: usize = 64 << 20;
/// The pack is closed when the segment of the facts takes this much memory (`SegmentWriter::mem_usage`).
const MAX_FACTS: usize = 256 << 20;

/// A job asks for the free disk again after this many bytes of its temporary file.
const ROOM_EVERY: u64 = 8 << 20;

/// What one job packs.
#[derive(Clone, Debug)]
pub struct Plan {
    /// A trace is a candidate when each of its spans started before this time (ms since 1970).
    pub cutoff: i64,
    /// Some: only these traces.
    pub traces: Option<Vec<String>>,
    /// The choices of the pack writer.
    pub shape: Shape,
    /// A trace with a write in this time is no candidate (5.1: one hour).
    pub quiet: Duration,
    /// No pack is made with less new text than this, and a pack is closed at `close_at`.
    pub min_new: u64,
    pub close_at: u64,
    /// The job looks at this many candidates at most, and at this many documents of them: the oldest traces.
    pub max_traces: usize,
    pub max_rows: usize,
    /// A pack is closed when the segment of its facts takes this much memory.
    pub heap: usize,
}

impl Plan {
    /// The plan of the product: the spans that started before `cutoff`.
    pub fn before(cutoff: i64) -> Plan {
        Plan { cutoff, traces: None, shape: SHAPE, quiet: QUIET, min_new: MIN_NEW, close_at: CLOSE_AT, max_traces: MAX_CANDIDATES, max_rows: MAX_DOCUMENTS, heap: MAX_FACTS }
    }
}

/// A look of a test at a job: called with the number of each step that the job comes to (`publish::STEPS`), on the
/// thread of the job.
pub type Look<'a> = &'a mut dyn FnMut(u64);

/// What a job needs of its store. The store and the thread of the jobs hold it.
pub(crate) struct Ctx {
    pub(super) index: Index,
    pub(super) fields: Fields,
    pub(super) snap: Snapshot,
    pub(super) tx: Queue,
    pub(super) counts: crate::owners::Counts,
    /// The folder of the span index: `packs/` is in it.
    pub(super) dir: PathBuf,
    pub(super) space: Arc<crate::space::Space>,
    pub(super) shared: Arc<Shared>,
    pub(super) status: Mutex<PackStatus>,
    /// The traces that a job found over a limit, or could not read: each with the count of its documents that were
    /// not packed then. Such a trace is no candidate again until that count changes.
    skip: Mutex<HashMap<u64, usize>>,
    /// Candidates that a job read and did not pack, for there was too little text: by number, the print of the
    /// documents (`Candidate::print`) and the new text. The next job reads only what is not here, and nothing at all
    /// while all of it is too little. Never more traces than the list of one job.
    known: Mutex<HashMap<u64, (u64, u64)>>,
    /// The bytes that the last job had on the disk when it stopped because the volume got full. The next one starts
    /// when there is room for as many.
    wanted: AtomicU64,
    /// A commit of packs (a publish, or packs made again) ended in an error: nobody knows which list of packs the
    /// `meta.json` on the disk has (F230), so no file of `packs/` is removed by the list of the snapshot any more
    /// (`purge_packs`, D-pack-int5-1). The writer has failed, or it is gone.
    pub(super) unsure: AtomicBool,
    /// The writer keeps the times of the last writes (`Packer::recent`).
    times: bool,
    /// One job at a time.
    one: Mutex<()>,
    /// The thread of the jobs ends.
    stop: (Mutex<bool>, Condvar),
    /// `Options::on_pack_error`.
    tell: Option<OnPackError>,
    /// The watch of the job that runs: a store that closes cancels it, so the close does not wait for the read of
    /// a whole pack.
    current: Mutex<Option<Arc<Watch>>>,
    /// Live rows of each pack in a segment, by (segment, its delete number): `status`.
    live_rows: Mutex<HashMap<(SegmentId, Option<u64>), Arc<HashMap<u64, u64>>>>,
}

impl Ctx {
    pub(super) fn new(index: Index, fields: Fields, snap: Snapshot, tx: Queue, counts: crate::owners::Counts, dir: PathBuf, space: Arc<crate::space::Space>, shared: Arc<Shared>, times: bool, tell: Option<OnPackError>) -> Ctx {
        Ctx { index, fields, snap, tx, counts, dir, space, shared, status: Mutex::default(), skip: Mutex::default(), known: Mutex::default(), wanted: AtomicU64::new(0), unsure: AtomicBool::new(false), times, tell, one: Mutex::default(), stop: (Mutex::new(false), Condvar::new()), current: Mutex::default(), live_rows: Mutex::default() }
    }

    /// The store closes: the thread of the jobs ends after the job that runs, and that job is cancelled. It ends at
    /// its next look at the watch: between two traces, or before it asks the writer. (Not inside the write of the
    /// pack file and not inside the check: a close can wait for those.)
    pub(super) fn end(&self) {
        *self.stop.0.lock().unwrap() = true;
        self.stop.1.notify_all();
        if let Some(watch) = self.current.lock().unwrap().take() {
            watch.cancel(|| "the store closes".to_string());
        }
    }

    /// Says why work on the packs failed (`Options::on_pack_error`). A store that closes or that failed under the work
    /// says nothing: that is no failure of the work.
    pub(super) fn tell(&self, why: &str) {
        if let Some(tell) = self.tell.as_ref().filter(|_| !self.closing() && self.shared.failed.lock().unwrap().is_none()) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (tell.0)(why)));
        }
    }

    fn ask<T>(&self, make: impl FnOnce(mpsc::SyncSender<Result<T>>) -> Msg) -> Result<T> {
        let (ack, answer) = mpsc::sync_channel(1);
        {
            let tx = self.tx.lock().unwrap();
            tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?.send(make(ack)).map_err(|_| refuse("the store's writer has stopped".into()))?;
        }
        answer.recv().map_err(|_| refuse("the store's writer has stopped".into()))?
    }

    /// The status of the packs (section 11): the counts of the jobs of this process, and what the snapshot holds.
    pub(super) fn status(&self) -> Result<PackStatus> {
        let mut out = self.status.lock().unwrap().clone();
        let (s, set) = {
            let snap = self.snap.lock().unwrap();
            (snap.0.clone(), snap.2.clone())
        };
        let named = set.named();
        (out.packs, out.bytes) = (named.len() as u64, named.iter().map(|n| n.len).sum());
        let mut live: HashMap<u64, u64> = HashMap::new();
        let mut kept = self.live_rows.lock().unwrap();
        let mut now = HashMap::new();
        for seg in s.segment_readers() {
            let key = (seg.segment_id(), seg.delete_opstamp());
            let counted = match kept.get(&key) {
                Some(c) => c.clone(),
                None => {
                    let mut c: HashMap<u64, u64> = HashMap::new();
                    if packs::row_column(&self.fields, seg)?.is_some() {
                        let of = crate::packs::column(seg, f::PK_PACK)?;
                        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                            if let Some(pack) = of.first(doc) {
                                *c.entry(pack).or_default() += 1;
                            }
                        }
                    }
                    Arc::new(c)
                }
            };
            for (pack, n) in counted.iter() {
                *live.entry(*pack).or_default() += n;
            }
            now.insert(key, counted);
        }
        *kept = now;
        for n in &named {
            // From the footer alone: a status must not load every pack, nor push the readers of the searches out.
            let rows = set.get(n.id)?.footer_facts()?.0;
            let alive = live.get(&n.id).copied().unwrap_or(0).min(rows);
            // A row that a made-again pack holds empty is not dead any more (section 9).
            let emptied = u64::from(n.emptied).min(rows - alive);
            out.rows += rows;
            out.rows_live += alive;
            out.rows_emptied += emptied;
            out.rows_dead += rows - alive - emptied;
        }
        Ok(out)
    }
}

/// The thread of the jobs of a store with `Options::pack_after`: one job, then a wait, until the store closes.
pub(crate) fn thread(ctx: Arc<Ctx>, after: Duration) {
    loop {
        let wait = Duration::from_millis(testing::PACK_PERIOD_MS.load(Relaxed));
        let stopped = ctx.stop.0.lock().unwrap();
        let (stopped, _) = ctx.stop.1.wait_timeout_while(stopped, wait, |stop| !*stop).unwrap();
        if *stopped {
            return;
        }
        drop(stopped);
        if ctx.shared.failed.lock().unwrap().is_some() {
            continue;
        }
        let cutoff = now_ms().saturating_sub(i64::try_from(after.as_millis()).unwrap_or(i64::MAX));
        let mut plan = Plan::before(cutoff);
        let [quiet, min_new, close_at, small] = testing::PACK_THREAD.each_ref().map(|n| n.load(Relaxed));
        if quiet != u64::MAX {
            plan.quiet = Duration::from_millis(quiet);
        }
        if min_new != u64::MAX {
            (plan.min_new, plan.close_at) = (min_new, close_at);
        }
        if small == 1 {
            plan.shape = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
        }
        // A panic of a job is its failure: the thread goes on, and nothing of the store is changed by a job itself.
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&ctx, &plan, None)));
        match ran {
            Ok(Outcome::Failed(why)) => ctx.tell(&why),
            Ok(_) => {}
            Err(_) => {
                let why = "a pack job panicked";
                {
                    let mut st = ctx.status.lock().unwrap_or_else(|e| e.into_inner());
                    st.jobs_failed += 1;
                    st.last_error = Some(why.into());
                }
                ctx.tell(why);
            }
        }
        // The packs with many dead rows, or of an older tokenizer, are made again (section 9, 3.12; gate 8).
        super::pack_again::tick(&ctx, plan.shape);
    }
}

/// One job: at most one pack.
pub(crate) fn run(ctx: &Ctx, plan: &Plan, mut look: Option<Look<'_>>) -> Outcome {
    let _one = ctx.one.lock().unwrap_or_else(|e| e.into_inner());
    let _inside = Inside::enter();
    let mut notes = Notes::default();
    let out = match job(ctx, plan, &mut look, &mut notes) {
        Ok(out) => out,
        Err(e) => Outcome::Failed(e.to_string()),
    };
    let mut st = ctx.status.lock().unwrap();
    st.traces_over_limit += notes.over;
    st.traces_unread += notes.unread;
    st.documents_read += notes.read;
    if let Some(e) = notes.error {
        st.last_error = Some(e);
    }
    match &out {
        Outcome::Done(p) => {
            st.jobs_done += 1;
            st.last_pack_ms = Some(now_ms());
            st.lists_over_room += u64::from(p.lists_over_room);
            st.common_left_out = [st.common_left_out[0] + p.common_left_out[0], st.common_left_out[1] + p.common_left_out[1]];
        }
        Outcome::Nothing(..) => st.jobs_nothing += 1,
        Outcome::Cancelled(_) => st.jobs_cancelled += 1,
        Outcome::Failed(e) => {
            st.jobs_failed += 1;
            st.last_error = Some(e.clone());
        }
    }
    out
}

/// What a job tells the status next to its outcome.
#[derive(Default)]
struct Notes {
    over: u64,
    unread: u64,
    /// Documents whose texts were read.
    read: u64,
    error: Option<String>,
}

/// A candidate trace: its number, its id, and its documents that are not packed, each with its start.
struct Candidate {
    num: u64,
    id: String,
    /// All of them. `docs` holds one more than the rows of a trace in a pack at most: the writer refuses it then.
    count: usize,
    docs: Vec<(i64, DocAddress)>,
    /// The documents by segment and place: another print, another text. A replaced span has a new place, and a merge
    /// gives every document of its segments a new one (then the trace is read once more).
    print: u64,
}

/// Goes over the live documents that are not packed and that started before the cutoff: (segment, document, trace
/// number, start).
fn old_documents(ctx: &Ctx, s: &Searcher, cutoff: i64, mut each: impl FnMut(u32, DocId, u64, i64)) -> Result<()> {
    for (ord, seg) in s.segment_readers().iter().enumerate() {
        let ff = seg.fast_fields();
        let (time, num) = (ff.i64(f::STARTED_AT)?, ff.u64(f::TRACE_NUM)?);
        if time.min_value() >= cutoff {
            continue;
        }
        let packed = packs::row_column(&ctx.fields, seg)?;
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            let (Some(n), t) = (num.first(doc), time.first(doc).unwrap_or(0)) else { continue };
            if t < cutoff && !packed.as_ref().is_some_and(|rows| rows.first(doc).is_some()) {
                each(ord as u32, doc, n, t);
            }
        }
    }
    Ok(())
}

/// The candidates of a snapshot (5.1), the oldest first: each span of the trace started before the cutoff, and the
/// trace has a document with no `pk_row`. The other two rules are the writer's (`Writer::pack_watch`) and the
/// pack writer's (the limits). True: the list is cut, the store has more of them.
///
/// Memory: one bit for each trace number of the store, two times `max_traces` numbers, two times `max_rows`
/// documents. Never something for each old document or for each old trace of the store. For that it goes over the
/// columns up to four times.
fn candidates(ctx: &Ctx, s: &Searcher, plan: &Plan) -> Result<(Vec<Candidate>, bool)> {
    // (Chosen traces, of a test: no bound.)
    let [max_traces, max_rows] = if plan.traces.is_some() { [usize::MAX; 2] } else { [plan.max_traces.max(1), plan.max_rows.max(1)] };
    // 1. A trace with a span at or after the cutoff, packed or not, is no candidate.
    let mut not = NumSet::default();
    for seg in s.segment_readers() {
        let ff = seg.fast_fields();
        let (time, num) = (ff.i64(f::STARTED_AT)?, ff.u64(f::TRACE_NUM)?);
        if time.max_value() < plan.cutoff {
            continue;
        }
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            if time.first(doc).unwrap_or(0) >= plan.cutoff {
                if let Some(n) = num.first(doc) {
                    not.insert(n);
                }
            }
        }
    }
    // 2. Nor one that a job found over a limit or could not read, while it has as many documents as then.
    {
        let mut skip = ctx.skip.lock().unwrap();
        if !skip.is_empty() {
            let mut now: HashMap<u64, usize> = skip.keys().map(|n| (*n, 0)).collect();
            old_documents(ctx, s, plan.cutoff, |_, _, n, _| {
                if let Some(count) = now.get_mut(&n) {
                    *count += 1;
                }
            })?;
            skip.retain(|n, count| now[n] == *count);
            for n in skip.keys() {
                not.insert(*n);
            }
        }
    }
    // 3. The `max_traces` oldest of the others, by their first document. The map holds up to two times as many. When
    // it is full the later half goes, and from then on a document after the last one kept opens no trace: such a
    // trace is one of the oldest only by an earlier document, and that one opens it.
    let mut first: HashMap<u64, i64> = HashMap::new();
    let (mut bar, mut cut) = (None, false);
    let shorten = |first: &mut HashMap<u64, i64>, bar: &mut Option<(i64, u64)>| {
        let mut by_time: Vec<(i64, u64)> = first.iter().map(|(n, t)| (*t, *n)).collect();
        let last = *by_time.select_nth_unstable(max_traces - 1).1;
        first.retain(|n, t| (*t, *n) <= last);
        *bar = Some(last);
    };
    old_documents(ctx, s, plan.cutoff, |_, _, n, t| {
        if let Some(at) = first.get_mut(&n) {
            *at = t.min(*at);
        } else if !not.contains(n) && bar.is_none_or(|bar| (t, n) < bar) {
            first.insert(n, t);
            if first.len() >= max_traces.saturating_mul(2) {
                shorten(&mut first, &mut bar);
                cut = true;
            }
        }
    })?;
    if first.len() > max_traces {
        shorten(&mut first, &mut bar);
        cut = true;
    }
    drop(not);
    let mut order: Vec<(i64, u64)> = first.iter().map(|(n, t)| (*t, *n)).collect();
    order.sort_unstable();
    drop(first);
    // 4. Their documents. Over two times `max_rows` of them the latest traces go, down to `max_rows` (one trace stays).
    let mut place: HashMap<u64, usize> = order.iter().enumerate().map(|(i, (_, n))| (*n, i)).collect();
    let mut list: Vec<(usize, Vec<(i64, DocAddress)>)> = vec![(0, Vec::new()); order.len()];
    let mut held = 0;
    let shorten = |list: &mut Vec<(usize, Vec<(i64, DocAddress)>)>, held: &mut usize| {
        while list.len() > 1 && *held > max_rows {
            *held -= list.pop().expect("it has traces").1.len();
        }
    };
    old_documents(ctx, s, plan.cutoff, |ord, doc, n, t| {
        let Some(i) = place.get(&n) else { return };
        let Some((count, docs)) = list.get_mut(*i) else { return };
        *count += 1;
        if docs.len() as u64 <= write::MAX_ROWS {
            docs.push((t, DocAddress::new(ord, doc)));
            held += 1;
            if held > max_rows.saturating_mul(2) {
                shorten(&mut list, &mut held);
            }
        }
    })?;
    shorten(&mut list, &mut held);
    cut |= list.len() < order.len();
    place.clear();
    // 5. The ids, for the writer and for people. The trace id is only for people: the joins are by number.
    let wanted: Option<HashSet<&str>> = plan.traces.as_ref().map(|ids| ids.iter().map(String::as_str).collect());
    let mut out = Vec::with_capacity(list.len());
    for ((_, num), (count, mut docs)) in order.into_iter().zip(list) {
        docs.sort_unstable(); // by start, then by place in the index (D-pack-3-14)
        let a = docs[0].1;
        let ids = s.segment_reader(a.segment_ord).fast_fields().str(f::TRACE_ID)?.expect("the schema has a trace id column");
        let id = column_text(&ids, a.doc_id)?.unwrap_or_default();
        if wanted.as_ref().is_none_or(|w| w.contains(id.as_str())) {
            let mut print = std::hash::DefaultHasher::new();
            for (_, a) in &docs {
                s.segment_reader(a.segment_ord).segment_id().hash(&mut print);
                print.write_u32(a.doc_id);
            }
            print.write_usize(count);
            out.push(Candidate { num, id, count, docs, print: print.finish() });
        }
    }
    Ok((out, cut))
}

/// What the store knows of its candidates before a job reads them (`Ctx::known`).
struct Guess {
    /// The new text of the candidates that are known, and how many are not.
    text: u64,
    unknown: usize,
    /// A pack of these candidates is made whatever their text is (`waits`).
    full: bool,
}

/// Is a pack made under the least size? Yes, when no later job could make it larger: the list of the candidates is
/// cut, and at least half of it is here. (The other reason, a pack that is full, is seen by the job that fills it.)
fn list_is_full(cands: &[Candidate], cut: bool, plan: &Plan) -> bool {
    cut && (cands.len() >= plan.max_traces.div_ceil(2) || cands.iter().map(|c| c.docs.len()).sum::<usize>() >= plan.max_rows.div_ceil(2))
}

impl Ctx {
    fn guess(&self, cands: &[Candidate], cut: bool, plan: &Plan) -> Guess {
        let known = self.known.lock().unwrap();
        let mut out = Guess { text: 0, unknown: 0, full: list_is_full(cands, cut, plan) || cands.iter().map(|c| c.docs.len()).sum::<usize>() > MAX_PACK_ROWS };
        for c in cands {
            match known.get(&c.num) {
                Some((print, text)) if *print == c.print => out.text += text,
                _ => out.unknown += 1,
            }
        }
        out
    }

    /// Keeps the new text of these traces, and forgets every trace that is not in the list of this job (`all`).
    fn keep_known(&self, all: &HashSet<u64>, read: Vec<(u64, u64, u64)>) {
        let mut known = self.known.lock().unwrap();
        known.retain(|n, _| all.contains(n));
        known.extend(read.into_iter().map(|(num, print, text)| (num, (print, text))));
    }

    /// The error of a job that has too little free disk: the reserve, what waits, and `own` bytes of the job.
    fn no_room(&self, own: u64) -> Option<Outcome> {
        let (free, min) = self.space.low(pending(&self.shared).saturating_add(own))?;
        Some(Outcome::Nothing(format!("the volume has {free} bytes free, under the reserve of {min}: no pack is made (it needs {own} more)"), Published::default()))
    }
}

/// Reads the texts of the candidates that no job knows yet, only to count their new text (a pack writer that is thrown
/// away): a store with a few new old traces each minute does not read all the others again. It stops when there is
/// enough for a pack. None: the job was cancelled.
fn weigh(ctx: &Ctx, plan: &Plan, s: &Searcher, texts: &mut Texts, folder: &Path, cands: &[Candidate], watch: &Watch, notes: &mut Notes, mut text: u64) -> Result<Option<Vec<(u64, u64, u64)>>> {
    let mut writer = write::Writer::new(folder, plan.shape).map_err(fault)?;
    let mut read = Vec::new();
    for c in cands {
        if text >= plan.min_new {
            break;
        }
        if ctx.known.lock().unwrap().get(&c.num).is_some_and(|(print, _)| *print == c.print) {
            continue;
        }
        if watch.stop.load(Relaxed) {
            return Ok(None);
        }
        let before = writer.new_text();
        let mut whole = true;
        for (started_at, a) in &c.docs {
            notes.read += 1;
            let d = texts.whole(s.segment_reader(a.segment_ord), a.doc_id, s.doc(*a)?);
            // A trace over a limit, or with a text that cannot be read, counts nothing. The job that packs says so.
            let Ok(d) = d else {
                writer.drop_trace().map_err(fault)?;
                whole = false;
                break;
            };
            if writer.row(&ctx.fields.text(&d, 0), &ctx.fields.text(&d, 1), *started_at).map_err(fault)?.is_some() {
                whole = false;
                break;
            }
        }
        if whole {
            writer.end_trace().map_err(fault)?;
        }
        let new = writer.new_text() - before;
        text += new;
        read.push((c.num, c.print, new));
    }
    Ok(Some(read))
}

/// Flushes a folder: the names in it are on the disk.
fn flush_folder(folder: &Path) -> Result<()> {
    crate::dir::to_disk(&fs::File::open(folder)?)?;
    testing::PACK_FLUSHED.with_borrow_mut(|log| log.iter_mut().for_each(|log| log.push(folder.to_path_buf())));
    Ok(())
}

thread_local! {
    /// This thread runs a job now (`run`): a call of the store from the look of a test must not wait for its turn.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Inside;

impl Inside {
    fn enter() -> Inside {
        INSIDE.set(true);
        Inside
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        INSIDE.set(false);
    }
}

/// What the packs that are made again and the purge need of the jobs (store/pack_again.rs, gate 8).
impl Ctx {
    /// The turn of the pack work of this store, with no job next to it: a job that runs is cancelled, and the call
    /// waits for its end. So the files of that job are gone when the call returns (`Leftovers`), and no job starts
    /// while the guard lives.
    ///
    /// None: the caller is inside a job of this thread (only the look of a test is: `testing::pack_now`). That job is
    /// cancelled and still there; it holds the turn, and it ends when the look returns.
    pub(super) fn alone(&self, why: &str) -> Option<std::sync::MutexGuard<'_, ()>> {
        loop {
            if let Some(watch) = self.current.lock().unwrap().as_ref() {
                watch.cancel(|| why.to_string());
            }
            if INSIDE.get() {
                return None;
            }
            match self.one.try_lock() {
                Ok(turn) => return Some(turn),
                Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// The same turn, after the job that runs: nothing is cancelled.
    pub(super) fn turn(&self) -> std::sync::MutexGuard<'_, ()> {
        self.one.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The live rows of each pack of a snapshot, counted from the columns. The count of a segment is kept by
    /// (segment, its delete number), as for the status: a round reads only the segments that changed.
    pub(super) fn live_counts(&self, s: &Searcher) -> Result<HashMap<u64, u64>> {
        let mut live: HashMap<u64, u64> = HashMap::new();
        let mut kept = self.live_rows.lock().unwrap();
        let mut now = HashMap::new();
        for seg in s.segment_readers() {
            let key = (seg.segment_id(), seg.delete_opstamp());
            let counted = match kept.get(&key) {
                Some(c) => c.clone(),
                None => {
                    let mut c: HashMap<u64, u64> = HashMap::new();
                    if packs::row_column(&self.fields, seg)?.is_some() {
                        let of = crate::packs::column(seg, f::PK_PACK)?;
                        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                            if let Some(pack) = of.first(doc) {
                                *c.entry(pack).or_default() += 1;
                            }
                        }
                    }
                    Arc::new(c)
                }
            };
            for (pack, n) in counted.iter() {
                *live.entry(*pack).or_default() += n;
            }
            now.insert(key, counted);
        }
        *kept = now;
        Ok(live)
    }

    /// The store closes: work in the background ends at its next look.
    pub(super) fn closing(&self) -> bool {
        *self.stop.0.lock().unwrap()
    }

    pub(super) fn ask_writer<T>(&self, make: impl FnOnce(mpsc::SyncSender<Result<T>>) -> Msg) -> Result<T> {
        self.ask(make)
    }
}

pub(super) fn fault(e: Fault) -> Error {
    match e {
        Fault::Io(e) => Error::Io(e),
        other => refuse(format!("the pack was not published: {other}")),
    }
}

/// The files of a job that go when it does not publish, and its watch, which ends with it.
struct Leftovers {
    files: Vec<PathBuf>,
    watch: Arc<Watch>,
    keep: bool,
    /// The folder of the span index and the id of the segment that the job made there. With no commit Tantivy would
    /// leave its files, and a store with no write has no commit.
    segment: Option<(PathBuf, String)>,
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        self.watch.done.store(true, Relaxed);
        for path in self.files.iter().skip(usize::from(self.keep)) {
            let _ = fs::remove_file(path);
        }
        // (Tantivy's list of its files still has the names. It passes over one that is gone, at the next commit.)
        let Some((dir, id)) = self.segment.take().filter(|_| !self.keep) else { return };
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().to_str().and_then(|n| n.strip_prefix(id.as_str())).is_some_and(|rest| rest.starts_with('.')) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// The texts of the rows of a job, in a temporary file: the source of the check (5.3). So the texts are read from
/// the store once.
struct Spill {
    file: fs::File,
    len: u64,
}

/// One row of a job: where its texts are in the spill, its start, and the facts of its source document.
#[derive(Clone, Copy)]
struct Row {
    at: u64,
    input: u32,
    output: u32,
    started_at: i64,
    facts: (u64, u64),
}

impl Spill {
    fn put(&mut self, input: &str, output: &str) -> Result<u64> {
        let at = self.len;
        self.file.write_all(input.as_bytes())?;
        self.file.write_all(output.as_bytes())?;
        self.len += (input.len() + output.len()) as u64;
        Ok(at)
    }

    fn back_to(&mut self, len: u64) -> Result<()> {
        self.file.set_len(len)?;
        self.file.seek(SeekFrom::Start(len))?;
        self.len = len;
        Ok(())
    }

    fn get(&mut self, row: &Row) -> std::io::Result<check::Text> {
        let mut bytes = vec![0u8; row.input as usize + row.output as usize];
        self.file.seek(SeekFrom::Start(row.at))?;
        self.file.read_exact(&mut bytes)?;
        let output = bytes.split_off(row.input as usize);
        let text = |b: Vec<u8>| String::from_utf8(b).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "a text of the temporary file of a pack job is not UTF-8"));
        Ok(check::Text { input: text(bytes)?, output: text(output)?, started_at: row.started_at })
    }
}

/// The FACTS of a span document as a reader of the index sees them, for step 6 of the check (5.3): every stored
/// value but the texts and the stored fields of pieces, and every column but those of pieces and of a pack. It
/// walks the schema by itself and does not use the copy of the publish (`facts_document`), so the two can differ
/// only by a fault.
struct Facts {
    /// The stored fields that are no fact: the two texts, their end bytes, the stored previews.
    text: [Field; 6],
    /// The columns of the facts: the name, and if the value is stored too (then the stored value is compared).
    columns: Vec<String>,
    open: HashMap<SegmentId, Vec<Vec<DynamicColumn>>>,
}

impl Facts {
    fn new(fs: &Fields, schema: &tantivy::schema::Schema) -> Facts {
        let not: Vec<&str> = f::PIECE_COLUMNS.iter().copied().chain([f::PK_PACK, f::PK_ROW]).collect();
        // A text column of a stored field is made from the stored value, which is compared.
        let columns = schema.fields().filter(|(_, e)| e.is_fast() && !not.contains(&e.name()) && !(e.is_stored() && matches!(e.field_type(), tantivy::schema::FieldType::Str(_)))).map(|(_, e)| e.name().to_string()).collect();
        Facts { text: [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]], columns, open: HashMap::new() }
    }

    /// `packed`: the document is of the new segment, and must have no text.
    fn of(&mut self, seg: &SegmentReader, doc: DocId, stored: &TantivyDocument, packed: bool) -> Result<(u64, u64)> {
        let mut h = (std::hash::DefaultHasher::new(), std::hash::DefaultHasher::new());
        h.1.write_u8(0xa5);
        let mut put = |bytes: &[u8]| {
            h.0.write(bytes);
            h.0.write_usize(bytes.len());
            h.1.write(bytes);
            h.1.write_usize(bytes.len());
        };
        for (field, value) in stored.field_values() {
            if self.text.contains(&field) {
                if packed {
                    return Err(refuse(format!("document {doc} of the new segment has a stored text (field {})", field.field_id())));
                }
                continue;
            }
            put(&field.field_id().to_le_bytes());
            put(format!("{:?}", OwnedValue::from(value)).as_bytes());
        }
        if !self.open.contains_key(&seg.segment_id()) {
            let ff = seg.fast_fields();
            let mut open = Vec::with_capacity(self.columns.len());
            for name in &self.columns {
                let mut columns = Vec::new();
                for handle in ff.dynamic_column_handles(name)? {
                    columns.push(handle.open()?);
                }
                open.push(columns);
            }
            self.open.insert(seg.segment_id(), open);
        }
        let mut text = String::new();
        for (name, columns) in self.columns.iter().zip(&self.open[&seg.segment_id()]) {
            text.clear();
            for column in columns {
                use std::fmt::Write as _;
                match column {
                    DynamicColumn::Bool(c) => c.values_for_doc(doc).for_each(|v| write!(text, "b{v};").unwrap()),
                    DynamicColumn::I64(c) => c.values_for_doc(doc).for_each(|v| write!(text, "i{v};").unwrap()),
                    DynamicColumn::U64(c) => c.values_for_doc(doc).for_each(|v| write!(text, "u{v};").unwrap()),
                    DynamicColumn::F64(c) => c.values_for_doc(doc).for_each(|v| write!(text, "f{};", v.to_bits()).unwrap()),
                    DynamicColumn::IpAddr(c) => c.values_for_doc(doc).for_each(|v| write!(text, "a{v};").unwrap()),
                    DynamicColumn::DateTime(c) => c.values_for_doc(doc).for_each(|v| write!(text, "d{};", v.into_timestamp_nanos()).unwrap()),
                    DynamicColumn::Bytes(c) => {
                        for ord in c.term_ords(doc) {
                            let mut bytes = Vec::new();
                            c.ord_to_bytes(ord, &mut bytes)?;
                            write!(text, "y{bytes:?};").unwrap();
                        }
                    }
                    DynamicColumn::Str(c) => {
                        for ord in c.term_ords(doc) {
                            let mut word = String::new();
                            c.ord_to_str(ord, &mut word)?;
                            write!(text, "s{word:?};").unwrap();
                        }
                    }
                }
            }
            if !text.is_empty() {
                put(name.as_bytes());
                put(text.as_bytes());
            }
        }
        Ok((h.0.finish(), h.1.finish()))
    }
}

/// Step 6 of the check before a publish (5.3): each document of the new segment has the facts of its source, and
/// `pk_row` names its own row. And every row of the pack has exactly one document: two documents that name one row
/// are a fault that no reader sees.
fn check_segment(ctx: &Ctx, segment: &SegmentMeta, id: u64, rows: &[Row], facts: &mut Facts) -> Result<()> {
    let differs = |what: String| refuse(format!("the pack was not published: the check of its documents (5.3, step 6): {what}"));
    let seg = SegmentReader::open(&ctx.index.segment(segment.clone()))?;
    if seg.max_doc() as usize != rows.len() || seg.num_deleted_docs() != 0 {
        return Err(differs(format!("the segment has {} documents ({} deleted), and the pack has {} rows", seg.max_doc(), seg.num_deleted_docs(), rows.len())));
    }
    let ff = seg.fast_fields();
    // No document of the segment has a word of a text, or a field of pieces (rule I4): a packed span has its texts in
    // its pack only.
    let fs = &ctx.fields;
    for field in [fs.input, fs.output, fs.w[0], fs.w[1], fs.x[0], fs.x[1], fs.r_piece] {
        let words = seg.inverted_index(field)?.terms().num_terms();
        if words != 0 {
            return Err(differs(format!("the segment has {words} words in the list of the field {:?}", seg.schema().get_field_name(field))));
        }
    }
    for name in f::PIECE_COLUMNS {
        let values = ff.u64(name)?.values.num_vals();
        if values != 0 {
            return Err(differs(format!("the segment has {values} values in the column {name}")));
        }
    }
    let (packs_of, rows_of) = (crate::packs::column(&seg, f::PK_PACK)?, crate::packs::column(&seg, f::PK_ROW)?);
    let stored = seg.get_store_reader(1)?;
    let mut named = vec![false; rows.len()];
    for doc in 0..seg.max_doc() {
        let at = (packs_of.values_for_doc(doc).collect::<Vec<u64>>(), rows_of.values_for_doc(doc).collect::<Vec<u64>>());
        let row = match (at.0.as_slice(), at.1.as_slice()) {
            ([pack], [row]) if *pack == id => *row,
            _ => return Err(differs(format!("document {doc} has the pack numbers {:?} and the row numbers {:?}, and the pack is {id}", at.0, at.1))),
        };
        let Some(source) = usize::try_from(row).ok().and_then(|r| rows.get(r)) else {
            return Err(differs(format!("document {doc} names the row {row}, and the pack has {} rows", rows.len())));
        };
        if std::mem::replace(&mut named[row as usize], true) {
            return Err(differs(format!("two documents name the row {row}")));
        }
        let d: TantivyDocument = stored.get(doc)?;
        if facts.of(&seg, doc, &d, true).map_err(|e| differs(e.to_string()))? != source.facts {
            return Err(differs(format!("document {doc} (row {row}) does not have the facts of its source document")));
        }
    }
    Ok(())
}

fn too_little(text: u64, plan: &Plan) -> String {
    format!("the candidates have {text} bytes of new text, and a pack has at least {}", plan.min_new)
}

fn job(ctx: &Ctx, plan: &Plan, look: &mut Option<Look<'_>>, notes: &mut Notes) -> Result<Outcome> {
    let fs = ctx.fields;
    let Some([pk_pack, pk_row]) = fs.pk else {
        return Err(refuse("the schema of this store has no columns for a packed span".into()));
    };
    let mut at = |n: u64| {
        if let Some(look) = look.as_mut() {
            look(n);
        }
        step(n);
    };
    if plan.quiet > Duration::ZERO && !ctx.times {
        return Err(refuse("the store keeps no times of writes (no `pack_after`), and the job asks for a quiet time".into()));
    }
    // A job needs free disk: its pack, its temporary files and its segment (section 11). It asks again as it writes.
    if let Some(out) = ctx.no_room(ctx.wanted.load(Relaxed)) {
        return Ok(out);
    }
    // 1. One snapshot, its candidates, and the writer's watch on them. The writer shows another snapshot between
    // the two only now and then: a few tries.
    let mut tries = 0;
    let (s, set, mut cands, cut, all, watch, id) = loop {
        let (s, set) = {
            let snap = ctx.snap.lock().unwrap();
            (snap.0.clone(), snap.2.clone())
        };
        let (cands, cut) = candidates(ctx, &s, plan)?;
        if cands.is_empty() {
            return Ok(Outcome::Nothing("no trace is a candidate".into(), Published::default()));
        }
        let guess = ctx.guess(&cands, cut, plan);
        if plan.traces.is_none() && guess.unknown == 0 && !guess.full && guess.text < plan.min_new {
            return Ok(Outcome::Nothing("the candidates are those of the last job, which had too little text for a pack".into(), Published::default()));
        }
        at(11);
        let ask = Ask { generation: s.generation().generation_id(), traces: cands.iter().map(|c| (c.num, c.id.clone())).collect(), quiet: plan.quiet, later_reader: testing::PACK_LATER_READER.take() };
        match ctx.ask(|ack| Msg::PackWatch { ask, ack })? {
            Watched::Yes { watch, refused, id } => {
                let refused: HashSet<u64> = refused.into_iter().collect();
                let all: HashSet<u64> = cands.iter().map(|c| c.num).collect();
                break (s, set, cands.into_iter().filter(|c| !refused.contains(&c.num)).collect::<Vec<_>>(), cut, all, watch, id);
            }
            Watched::Busy => return Ok(Outcome::Nothing("another pack job of this store runs".into(), Published::default())),
            Watched::Stale if tries < 8 => tries += 1,
            Watched::Stale => return Ok(Outcome::Nothing("the store showed a new snapshot at each try".into(), Published::default())),
        }
    };
    let folder = ctx.dir.join(packs::DIR);
    let first = !folder.exists();
    let name = packs::file_name(id, 0);
    let path = folder.join(&name);
    let spill_path = folder.join(format!("{name}.source.tmp"));
    let mut left = Leftovers { files: vec![path.clone(), spill_path.clone()], watch: watch.clone(), keep: false, segment: None };
    *ctx.current.lock().unwrap() = Some(watch.clone());
    if *ctx.stop.0.lock().unwrap() {
        return Ok(Outcome::Cancelled("the store closes".into()));
    }
    at(10);
    if cands.is_empty() {
        return Ok(Outcome::Nothing("every candidate has a write that waits or that came lately".into(), Published::default()));
    }
    fs::create_dir_all(&folder)?;
    let mut texts = Texts::new(fs, Owners::Commit(&s), REBUILD_CACHE, ctx.counts.clone(), set.clone());
    // What an earlier job read is known. The rest is weighed first: is it enough together?
    let guess = ctx.guess(&cands, cut, plan);
    if plan.traces.is_none() && !guess.full && guess.text < plan.min_new && guess.unknown < cands.len() {
        let Some(read) = weigh(ctx, plan, &s, &mut texts, &folder, &cands, &watch, notes, guess.text)? else {
            return Ok(Outcome::Cancelled(watch.cancelled().unwrap_or_else(|| "the job was cancelled".into())));
        };
        ctx.keep_known(&all, read);
        let text = ctx.guess(&cands, cut, plan).text;
        if text < plan.min_new {
            return Ok(Outcome::Nothing(too_little(text, plan), Published::default()));
        }
    }
    let list_full = list_is_full(&cands, cut, plan);
    let mut writer = write::Writer::new(&folder, plan.shape).map_err(fault)?;
    let mut spill = Spill { file: fs::OpenOptions::new().read(true).write(true).create_new(true).open(&spill_path)?, len: 0 };
    let segment = ctx.index.new_segment();
    left.segment = Some((ctx.dir.clone(), segment.id().uuid_string()));
    let mut docs_out = SegmentWriter::for_segment(SEGMENT_HEAP, segment.clone())?;
    let mut facts = Facts::new(&fs, &s.schema());
    let mut columns: HashMap<u32, CopyColumns> = HashMap::new();
    let (wrong, mut written) = (WRONG.load(Relaxed), 0u64);
    let mut out = Published::default();
    let mut rows: Vec<Row> = Vec::new();
    let mut nums = NumSet::default();
    let cancelled = |w: &Watch| Outcome::Cancelled(w.cancelled().unwrap_or_else(|| "the job was cancelled".into()));
    let mut full = false;
    // The new text of each trace that is read, for the next job when this one ends with too little.
    let mut read: Vec<(u64, u64, u64)> = Vec::new();
    // The volume gets full under a job: it stops, and its files go. A spill holds every WHOLE text, so it can be many
    // times the pack. Asked again after each `ROOM_EVERY` bytes, with room for the pack and the segment to come.
    let mut asked = 0;
    let no_room = |spill: u64, new_text: u64, facts: usize| {
        let out = ctx.no_room(new_text + facts as u64);
        if out.is_some() {
            ctx.wanted.store(spill + new_text + facts as u64, Relaxed);
        }
        out
    };
    if let Some(out) = no_room(0, 0, 0) {
        return Ok(out);
    }
    // 2. Each document of each candidate, once: its whole texts and its facts.
    for c in cands.drain(..) {
        if full {
            watch.let_go(c.num, &c.id); // the pack is closed: this trace stays live, and a touch of it cancels nothing
            continue;
        }
        if watch.stop.load(Relaxed) {
            return Ok(cancelled(&watch));
        }
        let spill_before = spill.len;
        let mut of_trace: Vec<(TantivyDocument, Row)> = Vec::with_capacity(c.docs.len());
        // Why the trace is not packed: over a limit (true), or a text of it could not be read (false).
        let mut not: Option<(bool, String)> = None;
        for (started_at, a) in &c.docs {
            let seg = s.segment_reader(a.segment_ord);
            if !columns.contains_key(&a.segment_ord) {
                columns.insert(a.segment_ord, CopyColumns::open(seg)?);
            }
            if spill.len >= asked + ROOM_EVERY {
                asked = spill.len;
                if let Some(out) = no_room(spill.len, writer.new_text(), docs_out.mem_usage()) {
                    return Ok(out);
                }
            }
            let d: TantivyDocument = s.doc(*a)?;
            let new = facts_document(&fs, &d, &columns[&a.segment_ord], a.doc_id);
            let source_facts = facts.of(seg, a.doc_id, &d, false)?;
            // The WHOLE texts (6.2, step 1). A piece with no live owner is an error of this trace: it stays live,
            // and the job goes on with the others (6.2, step 2). Never a shorter row.
            notes.read += 1;
            let whole = match texts.whole(seg, a.doc_id, d) {
                Ok(whole) => whole,
                Err(e) => {
                    not = Some((false, e.to_string()));
                    break;
                }
            };
            let (input, output) = (fs.text(&whole, 0), fs.text(&whole, 1));
            if let Some(over) = writer.row(&input, &output, *started_at).map_err(fault)? {
                not = Some((true, format!("{over:?}")));
                full = over == Over::Pack;
                break;
            }
            let at = spill.put(&input, &output)?;
            out.whole_text += (input.len() + output.len()) as u64;
            of_trace.push((new, Row { at, input: input.len() as u32, output: output.len() as u32, started_at: *started_at, facts: source_facts }));
        }
        // (The unpacked blocks of the owners are those of the searcher, with its one limit: main, D721.)
        if let Some((over, why)) = not {
            if !over {
                writer.drop_trace().map_err(fault)?;
            }
            out.whole_text -= spill.len - spill_before;
            spill.back_to(spill_before)?;
            asked = asked.min(spill.len);
            watch.let_go(c.num, &c.id);
            if over && full {
                continue; // under its limits: a candidate of the next pack
            }
            ctx.skip.lock().unwrap().insert(c.num, c.count);
            match over {
                true => {
                    notes.over += 1;
                    out.over.push((c.id, why));
                }
                false => {
                    notes.unread += 1;
                    notes.error = Some(format!("trace {:?} was not packed: {why}", c.id));
                    out.unread.push((c.id, why));
                }
            }
            continue;
        }
        let before = rows.len() as u32;
        let text_before = writer.new_text();
        let given = writer.end_trace().map_err(fault)?.to_vec();
        // The rows of a trace are the next rows of the pack, in some order: the facts go into the segment in the
        // order of the rows.
        let mut sorted = given.clone();
        sorted.sort_unstable();
        if given.len() != of_trace.len() || sorted.iter().enumerate().any(|(i, row)| *row != before + i as u32) {
            return Err(refuse(format!("the pack writer gave the rows {given:?} for the {} documents of trace {:?} after {before} rows", of_trace.len(), c.id)));
        }
        let mut by_row: Vec<(u32, TantivyDocument, Row)> = given.into_iter().zip(of_trace).map(|(row, (doc, r))| (row, doc, r)).collect();
        by_row.sort_unstable_by_key(|(row, ..)| *row);
        for (row, mut document, r) in by_row {
            // (A wrong document, for a test of rule I4 and of step 6: `WRONG`.)
            let names = match (wrong % 100, written) {
                (2, 1) => 0,
                (3, 0) => 4_000_000_000,
                _ => u64::from(row),
            };
            match (wrong % 100, written) {
                (1, 0) => document.add_text(fs.input, "a text that a packed document must not have"),
                (5, 0) => document.add_text(fs.w[0], "stray"),
                (6, 0) => document.add_u64(fs.p[0], 7),
                (7, 0) => document.add_text(fs.name, "a name that the source does not have"),
                (9, 0) => document.add_u64(fs.total_tokens, 123_456_789),
                _ => {}
            }
            match (wrong % 100, written) {
                (4, 0) => {}
                (8, 0) => document.add_u64(pk_pack, id + 7),
                _ => document.add_u64(pk_pack, id),
            }
            document.add_u64(pk_row, names);
            docs_out.add_document(AddOperation { opstamp: 0, document })?;
            rows.push(r);
            written += 1;
        }
        nums.insert(c.num);
        out.traces.push(c.id);
        read.push((c.num, c.print, writer.new_text() - text_before));
        full = writer.new_text() >= plan.close_at || docs_out.mem_usage() >= plan.heap;
    }
    drop(texts);
    if rows.is_empty() {
        return Ok(Outcome::Nothing("no candidate could be packed".into(), out));
    }
    // Under the least size: only a pack that cannot get larger. It is full (of rows, or of facts), or the list is.
    if writer.new_text() < plan.min_new && !full && !list_full {
        ctx.keep_known(&all, read);
        let why = too_little(writer.new_text(), plan);
        (out.traces, out.whole_text) = (Vec::new(), 0);
        return Ok(Outcome::Nothing(why, out));
    }
    if let Some(out) = no_room(spill.len, writer.new_text(), docs_out.mem_usage()) {
        return Ok(out);
    }
    // 3. The file, flushed; then the folder `packs/`, and the folder above it the first time (5.2).
    let made = writer.finish(&path, id, 0).map_err(fault)?;
    flush_folder(&folder)?;
    if first {
        flush_folder(&ctx.dir)?;
    }
    at(1);
    if let Some(out) = no_room(spill.len + made.bytes, 0, docs_out.mem_usage()) {
        return Ok(out);
    }
    if made.rows as usize != rows.len() {
        return Err(refuse(format!("the pack was not published: it has {} rows for {} documents", made.rows, rows.len())));
    }
    // 4. The segment of the facts.
    let n = docs_out.max_doc();
    docs_out.finalize()?;
    let segment = segment.with_max_doc(n).meta().clone();
    segment.untrack_temp_docstore();
    // 5. The check before a publish (5.3). Steps 1 to 5: the closed file is opened again, as any reader does, and
    // compared with the texts that the job read. Step 6: the documents.
    let mut source = |row: u32| -> crate::pack::util::Res<Option<check::Text>> {
        match rows.get(row as usize) {
            Some(r) => Ok(Some(spill.get(r)?)),
            None => Ok(None),
        }
    };
    check::check(&path, &folder, id, 0, made.rows, &mut source).map_err(fault)?;
    if !(1..=9).contains(&wrong) {
        check_segment(ctx, &segment, id, &rows, &mut facts)?;
    }
    let named = {
        let mut file = fs::File::open(&path)?;
        let len = file.metadata()?.len();
        let mut tail = [0u8; crate::pack::format::TAIL];
        file.seek(SeekFrom::Start(len - tail.len() as u64))?;
        file.read_exact(&mut tail)?;
        Named { id, generation: 0, file: name, len, crc: u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes")), emptied: 0 }
    };
    at(2);
    if watch.stop.load(Relaxed) {
        return Ok(cancelled(&watch));
    }
    // (A touch from here on is seen by the writer alone, at step 2 of the publish.)
    at(12);
    // 6. The swap, on the writer thread (5.4).
    let ready = Box::new(Ready { watch: watch.clone(), nums, segment, named, made, out });
    // With no answer of the writer, nobody knows if the commit names the file: it stays, and the next open of a
    // writer removes it when no commit names it (`clean_packs`).
    left.keep = true;
    let done = ctx.ask(|ack| Msg::PackPublish { ready, ack }).inspect_err(|_| ctx.unsure.store(true, Relaxed))?;
    left.keep = matches!(done, Outcome::Done(_));
    ctx.wanted.store(0, Relaxed);
    // (Its segment and its `Set` are the store's now, or they are gone with `ready`.)
    let _ = &set;
    Ok(done)
}

/// `testing::pack_text_left`: what the span index of a snapshot still holds of texts. [dead documents, bytes of the
/// stored texts of dead documents, live documents that are not packed, bytes of their stored texts, live packed
/// documents]. A stored text: the values of `input` and `output`, the end bytes and the stored previews. The text
/// of a dead document leaves the disk when a merge writes its segment again (docs/pack-design.md 5.6).
pub(crate) fn text_left(fs: &Fields, s: &Searcher) -> Result<[u64; 5]> {
    let text = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]];
    let mut out = [0u64; 5];
    for seg in s.segment_readers() {
        let stored = seg.get_store_reader(1)?;
        let packed = packs::row_column(fs, seg)?;
        for doc in 0..seg.max_doc() {
            let dead = seg.is_deleted(doc);
            if !dead && packed.as_ref().is_some_and(|rows| rows.first(doc).is_some()) {
                out[4] += 1;
                continue;
            }
            let d: TantivyDocument = stored.get(doc)?;
            let bytes: usize = d.field_values().filter(|(field, _)| text.contains(field)).map(|(_, v)| v.as_str().map_or(0, str::len)).sum();
            let at = if dead { 0 } else { 2 };
            out[at] += 1;
            out[at + 1] += bytes as u64;
        }
    }
    Ok(out)
}
