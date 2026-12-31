//! The search of a store with packs (ANU-157, gates 6b and 7 of docs/pack-design.md section 13; the facts for a
//! builder: docs/agent-pack-store-search.md and docs/agent-pack-lists.md).
//!
//! `pack/search.rs` (gate 6a) answers a filter for the ROWS of pack files. This file is the glue between it and a
//! snapshot of a store:
//!
//! - `At`: the span index of one snapshot with the packs of the same commit. `Store::build` takes it, with no
//!   default, so a caller cannot build a query for one commit and forget the packs of it.
//! - `PackRows`: a query of the index. Its documents are the PACKED documents whose row meets the filter. The
//!   store joins it with today's query for the documents that are not packed (`Joined`). No document is in both.
//! - What the search asks of the documents (`search::Rows`): the dead rows of each pack, the start of a row, the
//!   rows that meet a condition on facts. All three come from the columns of the snapshot.
//!
//! TWO WAYS TO ASK (gate 7):
//!
//! - `Want::All`, for a count, a list of traces and every caller that needs each row: TWO ROUNDS. First the lists of
//!   every pack that has a live row. Then the plain bytes of the frames that must open are known, and the work
//!   limit (8.4) refuses the call before one frame is read. Then the frames.
//! - `Want::Top`, for a list of spans by time: the packs from the best time on, in GROUPS. A group is asked at
//!   once. The next group is asked only while a pack that is left can have a row as good as the worst row that is
//!   kept. Inside a pack the frames go the same way. The work limit is added up as frames open.
//!
//! THE SAME FRAMES IN EVERY RUN (8.7). The groups come from the times of the live rows of the packs, never from the
//! threads. Each pack of a group works with the rows that were kept when its group began. The rows of the live
//! part are never given to the pack part. And the room for the sets of a question is a fixed number for a pack,
//! reserved before the lists are asked. So memory and threads change how many packs are in work at once, never
//! which frames open, and the work limit refuses the same calls.
//!
//! THE LIVE PART AT THE SAME TIME (8.7, change b). `Joined::weight` starts the packs on a thread of their own and
//! goes on with the live part. A segment waits for the answer of the packs only when it needs it.
//!
//! MEMORY (8.6): `account.rs`. Every pack in work reserves first: its reader, its live rows, the sets of the
//! question, each frame. With no room a pack is asked alone in the lane.
//!
//! A lost or a damaged pack is an ERROR of the call, also under `not` (section 0, rule 5).

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use tantivy::index::SegmentId;
use tantivy::query::{BitSetDocSet, BooleanQuery, ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{BitSet, DocId, DocSet, Score, Searcher, SegmentOrdinal, SegmentReader, TantivyError, Term, TERMINATED};

use super::account::{self, account, set_bytes, Lease};
use super::{row_column, wrong, Loaded, Set, Unpacked};
use crate::pack::search::{self, Asked, Limits, Question, Rows, Work, MAX_THREADS};
use crate::pack::util::{Bits, Fault, Res};
use crate::piece_memory::{enter, Phase};
use crate::query::Filter;
use crate::span::{f, Fields};
use crate::{Error, Result};

/// What the searches of packs did in this process, for tests (`testing::pack_search_counts`): counts, never times.
pub const SEARCH_NAMES: [&str; 16] = [
    "searches that asked packs",
    "packs asked",
    "packs with no live row, not asked",
    "packs with no row inside: no byte read",
    "frames opened",
    "plain bytes of those frames",
    "rows that the lists and the facts answered",
    "rows whose text was looked at",
    "packs not asked: a list had its rows before them",
    "frames not opened: a list had its rows before them",
    "searches refused by the work limit",
    "packs asked alone in the lane (no room)",
    "lists of a pack asked a second time (no room to keep them)",
    "groups of packs",
    "searches that started next to the live part",
    "lists of spans that asked in groups",
];
pub(crate) static SEARCHED: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// What the conditions on facts read in this process (`testing::pack_fact_counts`): segments that one was asked of,
/// and documents that it gave there.
pub(crate) static FACTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// What the repairs of the reviews count (`testing::pack_later_counts`, `LATER_NAMES`).
pub const LATER_NAMES: [&str; 3] = ["answers turned into document sets in the lane", "searches stopped: nobody waits for the answer", "searches of packs that waited for an earlier condition of their call"];
pub(crate) static LATER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// A test plants a fault here (`testing::pack_ask_plant`). 0: none. 1: the search of the packs panics.
pub(crate) static PLANT: AtomicUsize = AtomicUsize::new(0);
/// A test sets the number of threads of a search of packs (0: `Limits::default`).
pub(crate) static THREADS: AtomicUsize = AtomicUsize::new(0);
/// A test sets the order in which the packs of a group are asked (0: their order; else the seed of a shuffle).
pub(crate) static ORDER: AtomicU64 = AtomicU64::new(0);

/// The threads that all searches of packs of the process have at once, next to the one thread of each call.
pub const MAX_HELPERS: usize = 8;
static HELPERS: AtomicUsize = AtomicUsize::new(0);

/// The first group of a list (`Want::Top`), and the largest. Each group is twice the one before.
pub const FIRST_GROUP: usize = 4;
pub const LARGEST_GROUP: usize = 32;
/// A list that wants more rows than this asks every pack (`Want::All`): the rows that are kept are memory.
pub const TOP_MOST: usize = 8192;
/// The sets of rows that one question keeps for one pack at most (`Limits::sets` is this many sets of the pack). A
/// fixed number, so the frames that a call opens do not depend on the memory that is free.
pub const SETS: usize = 128;
/// Bytes of the states that the look at one frame keeps (`Limits::states`).
pub const STATES: usize = 1 << 20;
/// Bytes of small things of one pack in work that are reserved as one number: maps, lists of frames, the words of
/// the tokenizer, the best times of a list.
const SMALL: usize = 512 << 10;
/// The `Asked` of the first round that a call keeps for its second round, at most, as a part of the limit of the
/// account. Over it the lists of a pack are asked again.
const KEEP_PART: usize = 8;

/// The words that carry a refusal of the work limit through an error of the index (`limit_error`).
const REFUSED: &str = "pack-scan-limit: ";

/// A refusal of the work limit that came through the index: an invalid query (8.4). None: any other error.
pub(crate) fn limit_error(e: &TantivyError) -> Option<Error> {
    match e {
        TantivyError::InvalidArgument(m) => m.strip_prefix(REFUSED).map(|m| Error::InvalidQuery(m.to_string())),
        _ => None,
    }
}

/// Bytes as a user reads them: whole MiB, and bytes under one.
fn size(bytes: u64, up: bool) -> String {
    match bytes < (1 << 20) {
        true => format!("{bytes} bytes"),
        false if up => format!("{} MiB", bytes.div_ceil(1 << 20)),
        false => format!("{} MiB", bytes >> 20),
    }
}

/// The span index of one snapshot and the packs of the same commit (7.1): what a filter is built for.
#[derive(Clone)]
pub(crate) struct At(Arc<AtIn>);

struct AtIn {
    spans: Searcher,
    packs: Arc<Set>,
    /// Where the live documents of each pack are, read once for all conditions of one call.
    places: Mutex<Option<Arc<Places>>>,
    /// The conditions of this call that began to ask the packs, in the order in which they began (`Turn`).
    turns: Mutex<Vec<Arc<Told>>>,
}

/// What one condition of a call tells the later ones: the plain bytes of the frames that it must open (8.4).
#[derive(Default)]
struct Told {
    need: Mutex<Option<u64>>,
    told: Condvar,
}

/// The place of one condition among those of its call. THE WORK LIMIT IS OF ONE CALL (8.4; the review of gate 7,
/// finding 4): a trace filter has a `PackRows` for each of its conditions, and each alone had the whole limit. A
/// condition now waits, before it takes anything, until every condition that began before it has said what it
/// needs, and has what they left. The order is the order in which the conditions began, on the thread of the call:
/// so the same call is refused in every run, with the same words.
struct Turn {
    earlier: Vec<Arc<Told>>,
    mine: Arc<Told>,
}

impl Turn {
    /// The bytes that the conditions before this one need. It waits for each of them; none of them waits for this one.
    fn before(&self) -> u64 {
        let mut sum = 0u64;
        for t in &self.earlier {
            let mut need = t.need.lock().unwrap_or_else(|e| e.into_inner());
            while need.is_none() {
                need = t.told.wait(need).unwrap_or_else(|e| e.into_inner());
            }
            sum = sum.saturating_add(need.unwrap_or(0));
        }
        sum
    }

    /// Says what this condition needs. The first word counts.
    fn tell(&self, bytes: u64) {
        self.mine.need.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(bytes);
        self.mine.told.notify_all();
    }
}

impl Drop for Turn {
    /// A condition that ended with no word (an error, a panic) needs nothing: nobody waits for ever.
    fn drop(&mut self) {
        self.tell(0)
    }
}

/// One pack in one segment: the first and the last live document that names it, and the times of those documents.
#[derive(Clone, Copy)]
struct SegPack {
    id: u64,
    first: DocId,
    last: DocId,
    min: i64,
    max: i64,
    /// The highest row that one of them names.
    top: u64,
}

/// The packs of the live documents of one segment at one delete number: it never changes, so it is kept for the
/// next call (section 9). The bytes are of the account.
struct SegPacks {
    packs: Vec<SegPack>,
    /// For each of them the rows that a live document of the segment names. None: something is wrong with them, or the
    /// account had no room: `Side::read_dead` goes over the documents (and says what is wrong).
    live: Vec<Option<Bits>>,
    _lease: Lease,
}
/// The segments that one store keeps at most. With more, all go.
const KEPT_SEGMENTS: usize = 4096;

/// What the calls of ONE store keep of its segments: for each segment the packs of its live documents, at the
/// highest delete number that a call saw. It belongs to the packs of the store (`Set::kept`) and goes with them
/// when the store closes: a copy of the store folder has the same segment ids and counts its own deletes, so a
/// table of the process gave one store the rows of the other (the review of gate 7, finding 1).
#[derive(Default)]
pub(crate) struct Kept {
    segments: Mutex<HashMap<SegmentId, (Option<u64>, Arc<SegPacks>)>>,
}

/// Every table that lives, for the test door that counts memory from nothing (`forget_segments`).
static TABLES: Mutex<Vec<std::sync::Weak<Kept>>> = Mutex::new(Vec::new());

impl Kept {
    pub(crate) fn new() -> Arc<Kept> {
        let kept = Arc::new(Kept::default());
        let mut all = TABLES.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|k| k.strong_count() > 0);
        all.push(Arc::downgrade(&kept));
        kept
    }

    fn get(&self, seg: SegmentId, deletes: Option<u64>) -> Option<Arc<SegPacks>> {
        self.segments.lock().unwrap_or_else(|e| e.into_inner()).get(&seg).filter(|k| k.0 == deletes).map(|k| k.1.clone())
    }

    /// One entry for a segment: a later delete number takes the place of the one before (finding 3). An older
    /// snapshot that asks next to a newer one keeps nothing.
    fn put(&self, seg: SegmentId, deletes: Option<u64>, made: &Arc<SegPacks>) {
        let mut map = self.segments.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= KEPT_SEGMENTS && !map.contains_key(&seg) {
            map.clear();
        }
        if map.get(&seg).is_none_or(|k| k.0 < deletes) {
            map.insert(seg, (deletes, made.clone()));
        }
    }

    /// The segments that a merge took away go, once they are more than the segments of the snapshot that asks.
    fn only(&self, live: &[SegmentId]) {
        let mut map = self.segments.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 2 * live.len() + 8 {
            map.retain(|seg, _| live.contains(seg));
        }
    }

    /// For tests: the segments that are kept now.
    pub(crate) fn len(&self) -> usize {
        self.segments.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// The live packed documents of one segment, in their order, become one `SegPack` for each pack. The documents of
/// a pack need not lie together (a segment that is sorted by trace mixes two packs): every run of them counts.
#[derive(Default)]
struct Fold {
    by_id: HashMap<u64, SegPack>,
    cur: Option<SegPack>,
}

impl Fold {
    fn put(&mut self, p: SegPack) {
        self.by_id.entry(p.id).and_modify(|q| (q.first, q.last, q.min, q.max, q.top) = (q.first.min(p.first), q.last.max(p.last), q.min.min(p.min), q.max.max(p.max), q.top.max(p.top))).or_insert(p);
    }

    fn add(&mut self, doc: DocId, id: u64, t: i64, row: u64) {
        match &mut self.cur {
            Some(p) if p.id == id => (p.last, p.min, p.max, p.top) = (doc, p.min.min(t), p.max.max(t), p.top.max(row)),
            _ => {
                if let Some(p) = self.cur.replace(SegPack { id, first: doc, last: doc, min: t, max: t, top: row }) {
                    self.put(p);
                }
            }
        }
    }

    /// The packs, by id.
    fn done(mut self) -> Vec<SegPack> {
        if let Some(p) = self.cur.take() {
            self.put(p);
        }
        let mut packs: Vec<SegPack> = self.by_id.into_values().collect();
        packs.sort_unstable_by_key(|p| p.id);
        packs
    }
}

/// One pack of a snapshot, as its live documents say.
struct Place {
    /// (segment, first document, last document).
    ranges: Vec<(SegmentOrdinal, DocId, DocId)>,
    /// The earliest and the latest start of its live rows.
    min: i64,
    max: i64,
    /// One more than the highest live row: a set of so many rows holds every answer of the pack.
    rows: usize,
    /// For each of `ranges`: what is kept of the segment, and the place of the pack in it.
    kept: Vec<(Arc<SegPacks>, usize)>,
}

impl Place {
    /// The documents of the pack in one more segment.
    fn add(slot: &mut Option<Place>, ord: SegmentOrdinal, of: &Arc<SegPacks>, k: usize) {
        let p = &of.packs[k];
        let place = slot.get_or_insert(Place { ranges: vec![], min: p.min, max: p.max, rows: 0, kept: vec![] });
        place.kept.push((of.clone(), k));
        place.ranges.push((ord, p.first, p.last));
        (place.min, place.max) = (place.min.min(p.min), place.max.max(p.max));
        place.rows = place.rows.max(usize::try_from(p.top).unwrap_or(usize::MAX).saturating_add(1).min(crate::pack::format::MAX_PACK_ROWS));
    }

    /// A set of rows of the pack, as the answer of a call keeps it: with no row after the last live one.
    fn cut(&self, rows: &Bits) -> Bits {
        Bits(rows.0[..self.rows.div_ceil(64).min(rows.0.len())].to_vec())
    }
}

/// For each pack of the commit: None when no live document names a row of it.
struct Places {
    packs: Vec<Option<Place>>,
}

fn index_error(e: TantivyError) -> Fault {
    Fault::Io(std::io::Error::other(format!("the span index: {e}")))
}

/// An error of the store as an error of a query of the index. `Error::Io` keeps its kind and its words.
fn through(e: Error) -> TantivyError {
    match e {
        Error::Io(e) => TantivyError::IoError(Arc::new(e)),
        Error::InvalidQuery(m) => TantivyError::InvalidArgument(format!("{REFUSED}{m}")),
        other => crate::scan_stream::error(other),
    }
}

impl At {
    /// `spans` and `packs` must come from ONE snapshot (`Store::spans`, `Store::all`).
    pub(crate) fn new(spans: &Searcher, packs: &Arc<Set>) -> At {
        At(Arc::new(AtIn { spans: spans.clone(), packs: packs.clone(), places: Mutex::new(None), turns: Mutex::default() }))
    }

    /// A searcher with no packs: only for a store that has none.
    #[cfg_attr(not(test), allow(dead_code))] // the reference lists of the tests
    pub(crate) fn alone(spans: &Searcher) -> At {
        At::new(spans, &Set::none())
    }

    pub(crate) fn has_packs(&self) -> bool {
        !self.0.packs.is_empty()
    }

    /// The next place among the conditions of this call that ask the packs.
    fn turn(&self) -> Turn {
        let mut turns = self.0.turns.lock().unwrap_or_else(|e| e.into_inner());
        let mine = Arc::new(Told::default());
        let earlier = turns.clone();
        turns.push(mine.clone());
        Turn { earlier, mine }
    }

    /// The packs of the live documents of one segment: one pass over two columns, or the answer of a call before.
    fn segment(&self, fs: &Fields, seg: &SegmentReader) -> Result<Option<Arc<SegPacks>>> {
        // What the index makes when a column is opened is memory of the index, as for every query.
        let _index = enter(Phase::None);
        let Some(rows) = row_column(fs, seg)? else { return Ok(None) };
        // The table of this store alone. (A store with no pack has the one empty set of the process: nothing is kept.)
        let table = (!self.0.packs.is_empty()).then(|| &self.0.packs.kept);
        if let Some(kept) = table.and_then(|t| t.get(seg.segment_id(), seg.delete_opstamp())) {
            return Ok(Some(kept));
        }
        let (ids, starts) = (crate::packs::column(seg, f::PK_PACK)?, seg.fast_fields().i64(f::STARTED_AT)?);
        let mut fold = Fold::default();
        for doc in 0..seg.max_doc() {
            let Some(row) = rows.first(doc) else { continue };
            if seg.is_deleted(doc) {
                continue;
            }
            let Some(id) = ids.first(doc) else { return Err(wrong("I4: a document has a row of a pack and names no pack".to_string())) };
            let Some(t) = starts.first(doc) else { return Err(wrong(format!("a packed document of pack {id} has no start"))) };
            fold.add(doc, id, t, row);
        }
        let packs = fold.done();
        // Kept for the next call when the account has room for it. Never from the floor: it outlives the lane.
        let small = packs.len() * (size_of::<SegPack>() + size_of::<Option<Bits>>()) + 128;
        // A bit for each row up to the highest one. Not kept: a set of more than 8 bytes for each document.
        let rows_of = |p: &SegPack| usize::try_from(p.top).ok().filter(|t| *t < crate::pack::format::MAX_PACK_ROWS && *t < 64 * (p.last - p.first + 1) as usize).map(|t| t + 1);
        let (mut lease, mut sets) = (None, false);
        if !account::narrow() && table.is_some() {
            lease = account().take(small + packs.iter().filter_map(rows_of).map(set_bytes).sum::<usize>());
            sets = lease.is_some();
            lease = lease.or_else(|| account().take(small));
        }
        let keep = lease.is_some();
        let mut live: Vec<Option<Bits>> = packs.iter().map(|p| rows_of(p).filter(|_| sets).map(Bits::new)).collect();
        if sets {
            let mut at = 0;
            for doc in 0..seg.max_doc() {
                let (Some(row), Some(id)) = (rows.first(doc), ids.first(doc)) else { continue };
                if seg.is_deleted(doc) {
                    continue;
                }
                // Documents of one pack stand together most of the time.
                if packs[at].id != id {
                    at = packs.binary_search_by_key(&id, |p| p.id).expect("the pass before found it");
                }
                // Two live documents name one row: a fault (rule I4).
                if live[at].as_ref().is_some_and(|b| b.has(row as usize)) {
                    live[at] = None
                }
                if let Some(b) = &mut live[at] {
                    b.set(row as usize)
                }
            }
        }
        let made = Arc::new(SegPacks { packs, live, _lease: lease.unwrap_or_default() });
        if let Some(table) = table.filter(|_| keep) {
            table.put(seg.segment_id(), seg.delete_opstamp(), &made);
        }
        Ok(Some(made))
    }

    /// Where the live documents of each pack are, and their times.
    fn places(&self, fs: &Fields) -> Result<Arc<Places>> {
        let mut kept = self.0.places.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(places) = &*kept {
            return Ok(places.clone());
        }
        let set = &self.0.packs;
        let mut packs: Vec<Option<Place>> = set.packs.iter().map(|_| None).collect();
        for (ord, seg) in self.0.spans.segment_readers().iter().enumerate() {
            let Some(of) = self.segment(fs, seg)? else { continue };
            for (k, p) in of.packs.iter().enumerate() {
                let i = set.place(Some(p.id))?;
                Place::add(&mut packs[i], ord as SegmentOrdinal, &of, k);
            }
        }
        if !set.is_empty() {
            set.kept.only(&self.0.spans.segment_readers().iter().map(|seg| seg.segment_id()).collect::<Vec<_>>());
        }
        let places = Arc::new(Places { packs });
        *kept = Some(places.clone());
        Ok(places)
    }
}

/// Forgets what the calls before kept of the segments of every store (a test that counts memory from nothing).
pub(crate) fn forget_segments() {
    let all: Vec<Arc<Kept>> = TABLES.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|k| k.upgrade()).collect();
    for kept in all {
        kept.segments.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

impl Set {
    /// The place of the pack that a document names in the list of this commit.
    fn place(&self, id: Option<u64>) -> Result<usize> {
        let Some(id) = id else { return Err(wrong("I4: a document has a row of a pack and names no pack".to_string())) };
        match self.packs.binary_search_by_key(&id, |p| p.named.id) {
            Ok(i) => Ok(i),
            Err(_) => Err(self.get(id).err().unwrap_or_else(|| wrong(format!("pack {id} is not in the list of the commit")))),
        }
    }
}

/// The name of a condition on facts in the table of a call. Two filters that are equal have one name.
pub(crate) fn fact_key(facts: &Filter) -> Result<String> {
    serde_json::to_string(facts).map_err(|e| Error::InvalidQuery(format!("a filter could not be written as JSON: {e}")))
}

/// What a caller wants of the packs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Want {
    /// Every row that meets the filter.
    All,
    /// The rows that can be among the best `limit` by time. `newest`: the latest start is the best. `after`: the
    /// time of the cursor; a row before it in the order is not wanted.
    Top { newest: bool, limit: usize, after: Option<i64> },
}

/// Why the work on one pack stopped.
enum Stop {
    /// The account had no room: the pack is asked again, alone in the lane.
    NoRoom,
    Failed(Error),
}
impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Failed(e)
    }
}
type Step<T> = std::result::Result<T, Stop>;

fn room(bytes: usize) -> Step<Lease> {
    account().take(bytes).ok_or(Stop::NoRoom)
}

/// One call: what does not change while its packs are asked.
struct Call {
    at: At,
    fs: Fields,
    question: Question,
    /// The query of each condition on facts of the filter, by its JSON (`fact_key`).
    facts: HashMap<String, Box<dyn Query>>,
    /// Each of them ready for the segments, made when the first pack asks.
    weights: Mutex<HashMap<String, Arc<dyn Weight>>>,
    /// The first error of the index in a condition on facts, as it came: a refusal must stay a refusal
    /// (`contains::limit_error`).
    failed: Mutex<Option<TantivyError>>,
    want: Want,
    /// The work limit (8.4): plain bytes of frames. `u64::MAX`: none (a replay).
    scan: u64,
    /// Bytes of the `Asked` that the first round keeps for the second.
    kept: AtomicUsize,
    /// Nobody can read the answer any more (`Hold`): the work stops before its next pack and its next frame.
    stop: Arc<AtomicBool>,
}

/// The words of a search that stopped because its call had ended. No caller reads them.
fn stopped() -> Error {
    Error::Io(std::io::Error::other("the search of the packs stopped: its call has ended"))
}

impl Call {
    fn go_on(&self) -> Result<()> {
        match self.stop.load(Relaxed) {
            true => Err(stopped()),
            false => Ok(()),
        }
    }
}

/// In the hands of everybody who can read the answer of a `PackRows`: the query, its weights. The thread that asks
/// has none. When the last one goes, the call has ended (the live part refused it, say): the thread is told to
/// stop, and the drop WAITS until it has (the review of gate 7, finding 5: 67 MB were read after the return of a
/// refused call). Then the answer goes too, on this thread.
struct Hold {
    stop: Arc<AtomicBool>,
    slot: Arc<(Mutex<Slot>, Condvar)>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let mut slot = self.slot.0.lock().unwrap_or_else(|e| e.into_inner());
        while matches!(*slot, Slot::Running) {
            slot = self.slot.1.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
        let answer = std::mem::replace(&mut *slot, Slot::Done(Err(through(stopped()))));
        drop(slot);
        drop(answer);
    }
}

/// One pack in work: its reader, its live rows, and what it reserved.
struct Side<'a> {
    call: &'a Call,
    i: usize,
    id: u64,
    place: &'a Place,
    /// The rows that no live document names (section 9).
    dead: Bits,
    /// The start of each live row. Made when a border of a time range cuts a frame, or for the times of a list.
    starts: OnceLock<(Box<[i64]>, Lease)>,
    /// The account had no room for something that the search asked through `Rows`.
    no_room: AtomicBool,
    _lease: Lease,
    /// The start text, from the first frame on.
    start: OnceLock<Arc<super::Start>>,
    /// The reader. The LAST field: it can hold the lane, and every byte of the floor that this pack took must be
    /// given back before the lane is free again.
    pack: Loaded,
}

impl<'a> Side<'a> {
    /// Opens the pack and reads its dead rows. Reserves: the reader, the dead rows, the sets and the largest page
    /// of the question (`W` of docs/agent-pack-lists.md).
    fn new(call: &'a Call, places: &'a Places, i: usize) -> Step<Side<'a>> {
        let set = &call.at.0.packs;
        let open = &set.packs[i];
        let place = places.packs[i].as_ref().ok_or_else(|| open.damaged("the search asked it, and no live document names a row of it"))?;
        let pack = open.pack(&set.counts)?;
        let one = set_bytes(pack.rows());
        let mut page = 0;
        for list in 1..=pack.lists() {
            for p in 0..pack.pages(list) {
                page = page.max(pack.page_memory(list, p).unwrap_or(0));
            }
        }
        let lease = room(one * (1 + call.question.working_sets() + SETS) + page + SMALL)?;
        let mut side = Side { call, i, id: open.named.id, place, dead: Bits::new(0), starts: OnceLock::new(), no_room: AtomicBool::new(false), _lease: lease, start: OnceLock::new(), pack };
        side.dead = side.read_dead()?;
        Ok(side)
    }

    fn limits(&self) -> Limits {
        Limits { threads: 1, sets: (SETS * self.pack.rows().div_ceil(64) * 8).min(crate::pack::format::MAX_SETS), states: STATES }
    }

    fn open(&self) -> &Arc<super::Open> {
        &self.call.at.0.packs.packs[self.i]
    }

    /// Goes over the live documents of the pack: (document, row).
    fn each_doc(&self, seg: &SegmentReader, first: DocId, last: DocId, mut f: impl FnMut(DocId, usize) -> Result<()>) -> Result<()> {
        let index = enter(Phase::None); // the columns are memory of the index
        let Some(rows) = row_column(&self.call.fs, seg)? else { return Ok(()) };
        let ids = crate::packs::column(seg, f::PK_PACK)?;
        drop(index);
        let n = self.pack.rows();
        for doc in first..=last {
            if ids.first(doc) != Some(self.id) || seg.is_deleted(doc) {
                continue;
            }
            let Some(row) = rows.first(doc) else { continue };
            let row = usize::try_from(row).ok().filter(|r| *r < n).ok_or_else(|| self.open().damaged(format!("a document names its row {row}, and it has {n} rows")))?;
            f(doc, row)?;
        }
        Ok(())
    }

    /// The live rows of the pack as the segments kept them. None: one kept none, or something is wrong with them.
    fn kept_live(&self) -> Option<Bits> {
        let mut live = Bits::new(self.pack.rows());
        if self.place.rows > self.pack.rows() {
            return None;
        }
        for (of, k) in &self.place.kept {
            let rows = of.live[*k].as_ref()?;
            if live.0.iter().zip(&rows.0).any(|(a, b)| a & b != 0) {
                return None;
            }
            live.or(rows);
        }
        Some(live)
    }

    fn read_dead(&self) -> Result<Bits> {
        if let Some(live) = self.kept_live() {
            let mut dead = Bits::full(self.pack.rows());
            dead.minus(&live);
            return Ok(dead);
        }
        let mut live = Bits::new(self.pack.rows());
        for &(ord, first, last) in &self.place.ranges {
            self.each_doc(self.call.at.0.spans.segment_reader(ord), first, last, |_, row| {
                if live.has(row) {
                    return Err(self.open().damaged(format!("two live documents name its row {row} (rule I4)")));
                }
                live.set(row);
                Ok(())
            })?;
        }
        let mut dead = Bits::full(self.pack.rows());
        dead.minus(&live);
        Ok(dead)
    }

    /// The starts of the live rows, from the column of each segment.
    fn starts(&self) -> Step<&[i64]> {
        if let Some(s) = self.starts.get() {
            return Ok(&s.0);
        }
        let lease = room(self.pack.rows() * 8 + 32)?;
        let mut out = vec![0i64; self.pack.rows()].into_boxed_slice();
        for &(ord, first, last) in &self.place.ranges {
            let seg = self.call.at.0.spans.segment_reader(ord);
            let starts = {
                let _index = enter(Phase::None);
                seg.fast_fields().i64(f::STARTED_AT).map_err(Error::from)?
            };
            self.each_doc(seg, first, last, |doc, row| {
                // `At::segment` refused a packed document with no start.
                out[row] = starts.first(doc).unwrap_or(0);
                Ok(())
            })?;
        }
        Ok(&self.starts.get_or_init(|| (out, lease)).0)
    }

    fn index<T>(&self, r: tantivy::Result<T>) -> Res<T> {
        r.map_err(|e| {
            let fault = index_error(e.clone());
            self.call.failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
            fault
        })
    }

    /// The first and the last live document of one place of the pack whose row is in `inside`. None: there is none.
    /// It reads from the two ends, so a pack that lies together costs a few documents.
    fn within(&self, seg: &SegmentReader, first: DocId, last: DocId, inside: &Bits) -> Result<Option<(DocId, DocId)>> {
        let _index = enter(Phase::None);
        let Some(rows) = row_column(&self.call.fs, seg)? else { return Ok(None) };
        let ids = crate::packs::column(seg, f::PK_PACK)?;
        let n = self.pack.rows();
        let is = |doc: &DocId| ids.first(*doc) == Some(self.id) && !seg.is_deleted(*doc) && rows.first(*doc).and_then(|r| usize::try_from(r).ok()).is_some_and(|r| r < n && inside.has(r));
        let Some(first) = (first..=last).find(is) else { return Ok(None) };
        Ok((first..=last).rev().find(is).map(|last| (first, last)))
    }

    /// The rows of `inside` whose live document meets one condition on facts. A segment with no document of `inside`
    /// is not asked: the condition can be refused there (the word limit of `errorText`), and the engine does not ask
    /// such a segment either (D-pack-int3-2). Of the others only the documents from the first to the last one that
    /// is inside are read.
    fn facts_of(&self, key: &str, inside: &Bits) -> Res<Bits> {
        let mut out = Bits::new(self.pack.rows());
        // The query of the facts runs in the index: its lists and its columns are memory of the index.
        let _index = enter(Phase::None);
        let weight = {
            let mut made = self.call.weights.lock().unwrap_or_else(|e| e.into_inner());
            match made.get(key) {
                Some(w) => w.clone(),
                None => {
                    let Some(q) = self.call.facts.get(key) else { return Err(Fault::Wrong(format!("the search asked a condition on facts that the store did not build: {key}"))) };
                    let w: Arc<dyn Weight> = Arc::from(self.index(q.weight(EnableScoring::disabled_from_searcher(&self.call.at.0.spans)))?);
                    made.insert(key.to_string(), w.clone());
                    w
                }
            }
        };
        for &(ord, first, last) in &self.place.ranges {
            let seg = self.call.at.0.spans.segment_reader(ord);
            let store = |e: Error| Fault::Io(std::io::Error::other(e.to_string()));
            let Some((first, last)) = self.within(seg, first, last, inside).map_err(store)? else { continue };
            let Some(rows) = row_column(&self.call.fs, seg).map_err(store)? else { continue };
            let ids = self.index(crate::packs::column(seg, f::PK_PACK))?;
            let mut scorer = self.index(weight.scorer(seg, 1.0))?;
            let mut doc = scorer.doc();
            if doc < first {
                doc = scorer.seek(first);
            }
            FACTS[0].fetch_add(1, Relaxed);
            let mut read = 0;
            while doc != TERMINATED && doc <= last {
                read += 1;
                if ids.first(doc) == Some(self.id) && !seg.is_deleted(doc) {
                    // A row that the dead rows did not take is not in a set: `read_dead` refused every wrong one.
                    if let Some(row) = rows.first(doc).and_then(|r| usize::try_from(r).ok()).filter(|r| *r < self.pack.rows()) {
                        out.set(row);
                    }
                }
                doc = scorer.advance();
            }
            FACTS[1].fetch_add(read, Relaxed);
        }
        Ok(out)
    }

    /// An error of the search as an error of the store, or "no room".
    fn stop(&self, e: search::Error) -> Stop {
        if self.no_room.load(Relaxed) {
            return Stop::NoRoom;
        }
        match e {
            search::Error::Query(why) => Stop::Failed(Error::InvalidQuery(why)),
            search::Error::Pack(fault) => Stop::Failed(self.open().fault(fault)),
        }
    }

    /// Step 2 of the search: the lists. None: no row of the pack can meet the question.
    fn lists(&self, work: &mut Work) -> Step<Option<Asked>> {
        self.call.question.lists(&self.pack, self.i, self, &self.limits(), work).map_err(|e| self.stop(e))
    }

    fn start_text(&self) -> Step<&[u8]> {
        if self.start.get().is_none() {
            let Some(start) = self.open().start(&self.pack)? else { return Err(Stop::NoRoom) };
            let _ = self.start.set(start);
        }
        Ok(&self.start.get().expect("it was set").text)
    }

    /// Step 4 of the search for one frame. Reserves the start text and the frame first: its packed and its plain bytes, the input of a
    /// row that is read again, its rows and the kept states.
    fn look(&self, asked: &Asked, frame: usize, work: &mut Work) -> Step<Vec<u32>> {
        let start = self.start_text()?;
        let plain = self.pack.frames()[frame].plain as usize;
        let _lease = room(self.pack.frame_memory(frame) + plain + 128 * self.pack.frame_rows(frame).len() + STATES + (64 << 10))?;
        self.call.question.look_with(&self.pack, &|| self.pack.frame_with(start, frame), asked, frame, work).map_err(|e| self.stop(e))
    }
}

impl Rows for Side<'_> {
    fn dead(&self, _: usize) -> Option<&Bits> {
        Some(&self.dead)
    }

    fn start(&self, _: usize, row: usize) -> Res<i64> {
        match self.starts() {
            Ok(starts) if !self.dead.has(row) => Ok(starts[row]),
            Ok(_) => Err(Fault::Wrong(format!("the search asked the start of row {row}, and no live document names it"))),
            Err(Stop::NoRoom) => {
                self.no_room.store(true, Relaxed);
                Err(Fault::Wrong("no room in the memory of the packs".into()))
            }
            Err(Stop::Failed(e)) => Err(Fault::Io(std::io::Error::other(e.to_string()))),
        }
    }

    fn fact(&self, _: usize, facts: &Filter, inside: &Bits) -> Res<Bits> {
        let key = fact_key(facts).map_err(|e| Fault::Wrong(e.to_string()))?;
        self.facts_of(&key, inside)
    }
}

/// The rows of each pack that meet the filter. None: no row of the pack.
struct Found {
    rows: Vec<Option<Bits>>,
    /// For each segment the packs that have a row in the answer and a document in it: (pack, first, last document).
    by_seg: HashMap<SegmentId, Vec<(usize, DocId, DocId)>>,
    /// The answer of a call that took the lane (D-pack-fix78-1): the documents of each segment, as every query of
    /// the index has them. Then `rows` and `by_seg` are empty and the lease holds nothing: an answer lives as long
    /// as its query (an export that a client still reads), and bytes of the floor must be back when the lane is
    /// free.
    docs: Option<HashMap<SegmentId, BitSet>>,
    _lease: Lease,
}

impl Found {
    /// The documents of one segment whose row is in the answer. None: no pack of the answer has a document there.
    fn docs_of(&self, call: &Call, seg: &SegmentReader) -> tantivy::Result<Option<BitSet>> {
        if let Some(docs) = &self.docs {
            return Ok(docs.get(&seg.segment_id()).cloned());
        }
        let Some(packs) = self.by_seg.get(&seg.segment_id()) else { return Ok(None) };
        let Some(rows) = row_column(&call.fs, seg).map_err(through)? else { return Ok(None) };
        let set = &call.at.0.packs;
        let ids = crate::packs::column(seg, f::PK_PACK)?;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        for &(i, first, last) in packs {
            let (id, Some(bits)) = (set.packs[i].named.id, &self.rows[i]) else { continue };
            for doc in first..=last {
                if ids.first(doc) != Some(id) || seg.is_deleted(doc) {
                    continue;
                }
                let Some(row) = rows.first(doc) else { continue };
                if (row as usize) < bits.0.len() * 64 && bits.has(row as usize) {
                    docs.insert(doc);
                }
            }
        }
        Ok(Some(docs))
    }

    /// Turns the rows of each pack into the documents of each segment and gives every byte of the account back.
    /// The caller still holds the lane.
    fn into_docs(self, call: &Call) -> Result<Found> {
        // Sets of the index: its memory, as the set that each run of the query makes of them.
        let _index = enter(Phase::None);
        let mut docs = HashMap::new();
        for seg in call.at.0.spans.segment_readers() {
            if let Some(of) = self.docs_of(call, seg).map_err(Error::from)? {
                docs.insert(seg.segment_id(), of);
            }
        }
        Ok(Found { rows: Vec::new(), by_seg: HashMap::new(), docs: Some(docs), _lease: Lease::default() })
    }
}

/// Where the answer of a call is: nobody asked yet, a thread works on it, or it is there.
enum Slot {
    Idle,
    Running,
    Done(tantivy::Result<Arc<Found>>),
}

/// The packed documents of one snapshot whose row meets a filter: a query of the span index.
#[derive(Clone)]
pub(crate) struct PackRows {
    call: Arc<Call>,
    /// The answer, kept for the next run of this query on its snapshot.
    slot: Arc<(Mutex<Slot>, Condvar)>,
    /// None only in the copy that the thread that asks has.
    hold: Option<Arc<Hold>>,
}

impl std::fmt::Debug for PackRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PackRows({} packs)", self.call.at.0.packs.packs.len())
    }
}

/// What the first round says of one pack.
struct Listed {
    /// The rows that are sure. None: no row of the pack can meet the question.
    sure: Option<Bits>,
    /// The plain bytes of the frames that must open, and their number.
    need: u64,
    frames: usize,
    /// The lists of the pack, when frames must open and the call had room to keep them.
    asked: Option<(Asked, Lease)>,
    work: Work,
}

/// The frames of one pack that the second round opens: how many, the next one to take, and what they gave: the rows of
/// the answer (first the sure ones) and the work.
struct ToLook {
    frames: usize,
    next: AtomicUsize,
    rows: Mutex<(Bits, Work)>,
}

/// What a list got from one pack.
struct Topped {
    rows: Option<Bits>,
    /// The ranks of its rows after the cursor, the best first, at most the limit of the list.
    ranks: Vec<i64>,
    work: Work,
    /// The work limit was met before all its frames were open.
    over: bool,
    /// Not asked: its best row is worse than the worst row that was kept when its group began.
    left_out: bool,
    frames_left: u64,
}

/// Threads of the process for one call, given back when it drops.
struct Helpers(usize);
impl Helpers {
    fn take(want: usize) -> Helpers {
        let mut cur = HELPERS.load(Relaxed);
        loop {
            let n = want.min(MAX_HELPERS.saturating_sub(cur));
            match HELPERS.compare_exchange_weak(cur, cur + n, Relaxed, Relaxed) {
                Ok(_) => return Helpers(n),
                Err(now) => cur = now,
            }
        }
    }
}
impl Drop for Helpers {
    fn drop(&mut self) {
        HELPERS.fetch_sub(self.0, Relaxed);
    }
}

/// The order of a test: a shuffle by a seed. 0 leaves the order as it is.
fn shuffle(order: &mut [usize], mut seed: u64) {
    if seed == 0 {
        return;
    }
    for i in (1..order.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

/// `f` for each of `items`, several at once: this thread and at most `helpers` more. The answers in the order of
/// `items`. Each thread takes the next item; which thread takes which changes no answer.
fn each<T: Send>(items: &[usize], helpers: usize, f: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    let mut turn: Vec<usize> = (0..items.len()).collect();
    shuffle(&mut turn, ORDER.load(Relaxed));
    let mut out: Vec<Option<T>> = items.iter().map(|_| None).collect();
    let (next, got) = (AtomicUsize::new(0), Mutex::new(&mut out));
    let job = || {
        let _phase = enter(Phase::Packs);
        loop {
            let Some(&k) = turn.get(next.fetch_add(1, Relaxed)) else { break };
            let r = f(items[k]);
            got.lock().unwrap_or_else(|e| e.into_inner())[k] = Some(r);
        }
    };
    std::thread::scope(|s| {
        for _ in 0..helpers.min(items.len().saturating_sub(1)) {
            // No thread to have (the limit of the system, F25): the threads that are there do the work.
            if std::thread::Builder::new().name("magpie-pack-search".into()).spawn_scoped(s, job).is_err() {
                break;
            }
        }
        job()
    });
    out.into_iter().map(|r| r.expect("every item was taken")).collect()
}

impl PackRows {
    /// `facts`: the query of each condition on facts of `filter`, by `fact_key`. `scan`: the work limit of the
    /// store (8.4).
    pub(crate) fn new(at: &At, fs: Fields, filter: &Filter, facts: HashMap<String, Box<dyn Query>>, scan: u64) -> Result<PackRows> {
        let question = Question::new(filter).map_err(|e| match e {
            search::Error::Query(why) => Error::InvalidQuery(why),
            search::Error::Pack(fault) => wrong(fault.to_string()),
        })?;
        let call = Call { at: at.clone(), fs, question, facts, weights: Mutex::default(), failed: Mutex::new(None), want: Want::All, scan, kept: AtomicUsize::new(0), stop: Arc::default() };
        Ok(PackRows::held(call))
    }

    fn held(call: Call) -> PackRows {
        let slot = Arc::new((Mutex::new(Slot::Idle), Condvar::new()));
        let hold = Hold { stop: call.stop.clone(), slot: slot.clone() };
        PackRows { call: Arc::new(call), slot, hold: Some(Arc::new(hold)) }
    }

    /// The same question for a list by time (`Want::Top`). Only before the first run.
    pub(crate) fn top(self, newest: bool, limit: usize, after: Option<i64>) -> PackRows {
        let PackRows { call, hold, .. } = self;
        // The hold of the query that was not run: nothing waits, and its word "stop" must not reach the new one.
        drop(hold);
        let call = Arc::try_unwrap(call).unwrap_or_else(|_| unreachable!("a query that was not run has one holder"));
        let want = if limit > TOP_MOST { Want::All } else { Want::Top { newest, limit, after } };
        PackRows::held(Call { want, stop: Arc::default(), ..call })
    }

    /// Starts to ask the packs on a thread of its own, when nobody asked yet (8.7, change b). With no thread to
    /// have, the first one that needs the answer asks.
    pub(crate) fn start(&self) {
        let mut slot = self.slot.0.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(*slot, Slot::Idle) {
            return;
        }
        *slot = Slot::Running;
        // The thread has no hold: it must not keep its own work alive.
        let me = PackRows { call: self.call.clone(), slot: self.slot.clone(), hold: None };
        // Its place among the conditions of the call is taken here, on the thread of the call.
        let turn = Mutex::new(Some(self.call.at.turn()));
        let spawned = std::thread::Builder::new().name("magpie-pack-ask".into()).spawn(move || {
            let turn = turn.lock().unwrap_or_else(|e| e.into_inner()).take().expect("taken once");
            me.work(turn)
        });
        match spawned {
            // (The closure that was not run drops its turn: no later condition waits for it.)
            Err(_) => *slot = Slot::Idle,
            Ok(_) => drop(SEARCHED[14].fetch_add(1, Relaxed)),
        }
    }

    /// Asks, and puts the answer where every waiter finds it. A panic is an answer too: nobody waits for ever.
    fn work(&self, turn: Turn) {
        struct Tell<'a>(&'a PackRows, Option<tantivy::Result<Arc<Found>>>);
        impl Drop for Tell<'_> {
            fn drop(&mut self) {
                let r = self.1.take().unwrap_or_else(|| Err(TantivyError::InternalError("the search of the packs stopped (a panic)".into())));
                *self.0.slot.0.lock().unwrap_or_else(|e| e.into_inner()) = Slot::Done(r);
                self.0.slot.1.notify_all();
            }
        }
        let mut tell = Tell(self, None);
        tell.1 = Some(self.ask(&turn).map(Arc::new).map_err(through));
        // Counted before the answer is told: whoever waited for the stop reads the count after it.
        if self.call.stop.load(Relaxed) {
            LATER[1].fetch_add(1, Relaxed);
        }
        // After the answer is there: a later condition that waits for this one finds it done.
        drop(turn);
    }

    /// The answer. Waits for the thread that asks, or asks on this thread.
    fn answer(&self) -> tantivy::Result<Arc<Found>> {
        let mut slot = self.slot.0.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &*slot {
                Slot::Done(r) => return r.clone(),
                Slot::Running => slot = self.slot.1.wait(slot).unwrap_or_else(|e| e.into_inner()),
                Slot::Idle => {
                    *slot = Slot::Running;
                    drop(slot);
                    self.work(self.call.at.turn());
                    slot = self.slot.0.lock().unwrap_or_else(|e| e.into_inner());
                }
            }
        }
    }

    /// The answer, on this thread or from the thread that asks: for a caller that runs the query later.
    pub(crate) fn ready(&self) -> Result<()> {
        self.answer().map(drop).map_err(Error::from)
    }

    fn refuse(&self, words: String) -> Error {
        SEARCHED[10].fetch_add(1, Relaxed);
        Error::InvalidQuery(words)
    }

    /// One pack, with the room that the account has. With none: alone in the lane, where there is always room.
    fn alone<T>(&self, f: &dyn Fn() -> Step<T>) -> Result<T> {
        self.call.go_on()?;
        match f() {
            Ok(t) => Ok(t),
            Err(Stop::Failed(e)) => Err(e),
            Err(Stop::NoRoom) => {
                SEARCHED[11].fetch_add(1, Relaxed);
                let _lane = account().lane();
                match f() {
                    Ok(t) => Ok(t),
                    Err(Stop::Failed(e)) => Err(e),
                    Err(Stop::NoRoom) => Err(wrong("the lane of the memory of the packs had no room".to_string())),
                }
            }
        }
    }

    /// The first round for one pack: its lists.
    fn listed(&self, places: &Places, i: usize) -> Step<Listed> {
        let side = Side::new(&self.call, places, i)?;
        let mut work = Work::default();
        let Some(asked) = side.lists(&mut work)? else { return Ok(Listed { sure: None, need: 0, frames: 0, asked: None, work }) };
        let (need, asked_frames) = (asked.work(&side.pack), asked.frames(&side.pack).len());
        let sure = side.place.cut(&asked.sure);
        // Kept for the second round when frames must open, in the part of the account that a call may hold so.
        let mut kept = None;
        if need > 0 && !account::narrow() {
            let bytes = asked.bytes();
            let most = account().state().limit / KEEP_PART;
            if self.call.kept.fetch_add(bytes, Relaxed) + bytes <= most {
                kept = account().take(bytes).map(|lease| (asked, lease));
            }
            if kept.is_none() {
                self.call.kept.fetch_sub(bytes, Relaxed);
            }
        }
        Ok(Listed { sure: Some(sure), need, frames: asked_frames, asked: kept, work })
    }

    /// The second round for one pack: its frames. `asked`: its lists of the first round, when they were kept.
    /// Several threads can be in one pack: each takes the next frame of `to`. `mine`: the frame that this thread took and
    /// that is not done, by its place among the frames to open.
    fn looked(&self, places: &Places, i: usize, asked: Option<&Asked>, to: &ToLook, mine: &Cell<Option<usize>>) -> Step<()> {
        // Others took every frame: nothing to open the pack for.
        if mine.get().is_none() && to.next.load(Relaxed) >= to.frames {
            return Ok(());
        }
        let side = Side::new(&self.call, places, i)?;
        let again;
        let asked = match asked {
            Some(a) => a,
            None => {
                SEARCHED[12].fetch_add(1, Relaxed);
                // The same lists as in the first round: its work was counted there.
                again = side.lists(&mut Work::default())?;
                let Some(a) = &again else { return Ok(()) };
                a
            }
        };
        let frames = asked.frames(&side.pack);
        loop {
            // The frame that found no room is the first one of the second try, in the lane.
            let k = mine.get().unwrap_or_else(|| to.next.fetch_add(1, Relaxed));
            let Some(&frame) = frames.get(k) else { return Ok(()) };
            mine.set(Some(k));
            self.call.go_on()?;
            let mut work = Work::default();
            let rows = side.look(asked, frame, &mut work)?;
            let mut into = to.rows.lock().unwrap_or_else(|e| e.into_inner());
            rows.into_iter().for_each(|r| into.0.set(r as usize));
            into.1.add_all(&work);
            mine.set(None);
        }
    }

    /// A list for one pack: its lists, then its frames from the best time on, while one can have a row as good as
    /// the worst row that is kept. `kept`: the ranks that were kept when the group began, the best first. `left`:
    /// the plain bytes that the work limit leaves.
    fn topped(&self, places: &Places, i: usize, kept: &[i64], left: u64) -> Step<Topped> {
        let Want::Top { newest, limit, after } = self.call.want else { unreachable!("a list by time") };
        let rank = |t: i64| if newest { t } else { !t };
        let cursor = after.map(rank);
        let mut out = Topped { rows: None, ranks: vec![], work: Work::default(), over: false, left_out: false, frames_left: 0 };
        let place = places.packs[i].as_ref().expect("a pack with a live row");
        let best = if newest { place.max } else { !place.min };
        if kept.len() >= limit && best < kept[limit - 1] {
            out.left_out = true;
            return Ok(out);
        }
        let side = Side::new(&self.call, places, i)?;
        let Some(asked) = side.lists(&mut out.work)? else { return Ok(out) };
        // The best `limit` ranks of the rows after the cursor: those of the group's start, and the rows of this pack.
        let mut heap: BinaryHeap<Reverse<i64>> = kept.iter().map(|r| Reverse(*r)).collect();
        let add = |r: i64, heap: &mut BinaryHeap<Reverse<i64>>, ranks: &mut Vec<i64>| {
            // A row at the time of the cursor can stand before it: it is in the answer, and it is not counted.
            if cursor.is_some_and(|c| r >= c) {
                return;
            }
            if heap.len() < limit {
                heap.push(Reverse(r));
            } else if heap.peek().is_some_and(|worst| r > worst.0) {
                heap.pop();
                heap.push(Reverse(r));
            } else {
                return;
            }
            ranks.push(r);
        };
        let mut rows = asked.sure.clone();
        if !asked.sure.empty() {
            let starts = side.starts()?;
            for r in asked.sure.iter(0, side.pack.rows()) {
                add(rank(starts[r]), &mut heap, &mut out.ranks);
            }
        }
        // (best rank, worst rank, frame), the best first.
        let mut frames: Vec<(i64, i64, usize)> = asked
            .frames(&side.pack)
            .into_iter()
            .map(|f| {
                let x = &side.pack.frames()[f];
                if newest { (x.latest, x.earliest, f) } else { (!x.earliest, !x.latest, f) }
            })
            .collect();
        frames.sort_unstable_by_key(|x| (Reverse(x.0), x.2));
        for (k, &(best, worst, frame)) in frames.iter().enumerate() {
            // Every row of it is before the cursor.
            if cursor.is_some_and(|c| worst > c) {
                out.frames_left += 1;
                continue;
            }
            // Strictly worse than the worst kept row: rows at one time are ordered by their ids.
            if heap.len() >= limit && heap.peek().is_some_and(|w| best < w.0) {
                out.frames_left += (frames.len() - k) as u64;
                break;
            }
            if out.work.plain + side.pack.frames()[frame].plain as u64 > left {
                out.over = true;
                break;
            }
            self.call.go_on()?;
            let found = side.look(&asked, frame, &mut out.work)?;
            if !found.is_empty() {
                let starts = side.starts()?;
                for r in found {
                    rows.set(r as usize);
                    add(rank(starts[r as usize]), &mut heap, &mut out.ranks);
                }
            }
        }
        out.ranks.sort_unstable_by(|a, b| b.cmp(a));
        out.ranks.truncate(limit);
        out.rows = (!rows.empty()).then(|| side.place.cut(&rows));
        Ok(out)
    }

    /// Asks the packs.
    fn ask(&self, turn: &Turn) -> Result<Found> {
        let _phase = enter(Phase::Packs);
        let call = &*self.call;
        if PLANT.load(Relaxed) == 1 {
            panic!("a test planted a panic in the search of the packs");
        }
        // What the conditions of this call that began before this one need of the work limit. It waits for them
        // here, where it holds nothing: not the lane, no byte of the account. A replay has no limit.
        let before = match (call.scan, turn.earlier.is_empty()) {
            (u64::MAX, _) | (_, true) => 0,
            _ => {
                LATER[2].fetch_add(1, Relaxed);
                turn.before()
            }
        };
        call.go_on()?;
        let places = call.at.places(&call.fs)?;
        let set = &call.at.0.packs;
        let live: Vec<usize> = (0..set.packs.len()).filter(|i| places.packs[*i].is_some()).collect();
        SEARCHED[0].fetch_add(1, Relaxed);
        SEARCHED[2].fetch_add((set.packs.len() - live.len()) as u64, Relaxed);
        let threads = match THREADS.load(Relaxed) {
            0 => Limits::default().threads,
            n => n,
        }
        .clamp(1, MAX_THREADS);
        // The whole call in the lane, from the moment that the account has no room for its answer. It stands before
        // the answer: when the call fails, the bytes of the answer go back before the lane is free.
        let mut lane: Option<account::Lane> = None;
        let mut found = Found { rows: set.packs.iter().map(|_| None).collect(), by_seg: HashMap::new(), docs: None, _lease: Lease::default() };
        let mut sum = Work::default();
        let r = match call.want {
            Want::All => self.all(&places, &live, threads, &mut found, &mut lane, &mut sum, (turn, before)),
            Want::Top { newest, limit, after } => self.groups(&places, live, threads, (newest, limit, after), &mut found, &mut lane, &mut sum, (turn, before)),
        };
        for (slot, n) in SEARCHED[3..8].iter().zip([sum.left_out, sum.frames, sum.plain, sum.sure, sum.looked]) {
            slot.fetch_add(n, Relaxed);
        }
        // An error of the index in a condition on facts, as the index gave it.
        if let Some(e) = call.failed.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(Error::from(e));
        }
        r?;
        for (i, rows) in found.rows.iter().enumerate() {
            let (Some(_), Some(place)) = (rows, &places.packs[i]) else { continue };
            for &(ord, first, last) in &place.ranges {
                found.by_seg.entry(call.at.0.spans.segment_reader(ord).segment_id()).or_default().push((i, first, last));
            }
        }
        // An answer outlives the lane. One that has bytes of the floor is turned into the documents of the index
        // here, and its bytes go back, while this thread still holds the lane (D-pack-fix78-1).
        if found._lease.of_floor() {
            found = found.into_docs(call)?;
            LATER[0].fetch_add(1, Relaxed);
        }
        Ok(found)
    }

    /// Room for the answer of some packs: a set of rows for each. With no room in the wide part the call takes the
    /// lane and keeps it to its end: one pack at a time from then on.
    fn answer_room(&self, places: &Places, packs: &[usize], more: usize, found: &mut Found, lane: &mut Option<account::Lane>) {
        let bytes = more + packs.iter().map(|i| set_bytes(places.packs[*i].as_ref().map_or(0, |p| p.rows))).sum::<usize>();
        let lease = match account().take(bytes) {
            Some(lease) => lease,
            None => {
                SEARCHED[11].fetch_add(1, Relaxed);
                *lane = Some(account().lane());
                account().take(bytes).expect("the holder of the lane gets its bytes")
            }
        };
        found._lease.join(lease);
    }

    /// The words of a call that needs more than the work limit. `need`: of this condition and of those before it.
    fn over(&self, need: u64) -> String {
        format!(
            "text: this search must read {} of packed text, over the limit of {}. Use a shorter time range or one more condition, search for whole words, or raise the limit (`pack_scan_bytes`; `--pack-scan-mb` of a magpie-server that takes writes)",
            size(need, true),
            size(self.call.scan, false)
        )
    }

    /// The first error in the order of the packs: the same in every run.
    fn first_error<T>(packs: &[usize], got: Vec<Result<T>>) -> Result<Vec<T>> {
        let mut failed: Option<(usize, Error)> = None;
        let mut out = Vec::with_capacity(got.len());
        for (i, r) in packs.iter().zip(got) {
            match r {
                Ok(t) => out.push(t),
                Err(e) if failed.as_ref().is_none_or(|(at, _)| i < at) => failed = Some((*i, e)),
                Err(_) => {}
            }
        }
        match failed {
            Some((_, e)) => Err(e),
            None => Ok(out),
        }
    }

    /// `Want::All`: two rounds (the head of this file).
    #[allow(clippy::too_many_arguments)]
    fn all(&self, places: &Places, live: &[usize], threads: usize, found: &mut Found, lane: &mut Option<account::Lane>, sum: &mut Work, (turn, before): (&Turn, u64)) -> Result<()> {
        // The conditions before this one took the whole limit: no pack is asked.
        if before > self.call.scan {
            return Err(self.refuse(self.over(before)));
        }
        SEARCHED[1].fetch_add(live.len() as u64, Relaxed);
        SEARCHED[13].fetch_add(1, Relaxed);
        // And what each round keeps of a pack until all packs of the round are done.
        self.answer_room(places, live, live.len() * (3 * size_of::<Result<Listed>>() + 64), found, lane);
        let helpers = Helpers::take(if lane.is_some() { 0 } else { threads - 1 });
        // Every pack is asked, also after one failed: the error of the call is the one of the first pack of the
        // commit that failed, the same in every order and in every run.
        let listed = each(live, helpers.0, &|i| self.alone(&|| self.listed(places, i)));
        let listed = Self::first_error(live, listed)?;
        let need: u64 = listed.iter().map(|l| l.need).sum();
        for l in &listed {
            sum.add_all(&l.work);
        }
        // The later conditions of the call hear it now, also when this one is refused: they are refused too.
        turn.tell(need);
        let need = before.saturating_add(need);
        if need > self.call.scan {
            return Err(self.refuse(self.over(need)));
        }
        let mut second: Vec<usize> = vec![];
        let mut asked: HashMap<usize, (Asked, Lease)> = HashMap::new();
        // The answer of a pack with frames to open: its second round adds rows to it.
        let mut cells: HashMap<usize, ToLook> = HashMap::new();
        for (&i, l) in live.iter().zip(listed) {
            match (l.need > 0, l.sure) {
                (true, Some(sure)) => {
                    second.push(i);
                    cells.insert(i, ToLook { frames: l.frames, next: AtomicUsize::new(0), rows: Mutex::new((sure, Work::default())) });
                }
                (_, sure) => found.rows[i] = sure,
            }
            if let Some(a) = l.asked {
                asked.insert(i, a);
            }
        }
        // Each pack once: that turn ends when every frame of the pack is taken. Then a thread that has no pack helps in
        // the packs that still have frames to take, or the last large pack holds the call on one thread.
        let turns: Vec<usize> = (0..second.len() * (1 + helpers.0)).collect();
        let looked = each(&turns, helpers.0, &|t| {
            let (i, helps) = (second[t % second.len()], t >= second.len());
            let (kept, mine) = (asked.get(&i).map(|a| &a.0), Cell::new(None));
            if helps && kept.is_none() {
                return Ok(());
            }
            self.alone(&|| match self.looked(places, i, kept, &cells[&i], &mine) {
                // A helper with no room and no frame in its hands is not needed.
                Err(Stop::NoRoom) if helps && mine.get().is_none() => Ok(()),
                r => r,
            })
            .map_err(|e| (i, mine.get(), e))
        });
        // The error of the first frame of the first pack that failed: the same in every order and in every run. (The
        // frames of a pack are taken in their order, so every frame before it was looked at.)
        if let Some((.., e)) = looked.into_iter().filter_map(Result::err).min_by_key(|(i, frame, _)| (*i, *frame)) {
            return Err(e);
        }
        for (i, cell) in cells {
            let (rows, work) = cell.rows.into_inner().unwrap_or_else(|e| e.into_inner());
            sum.add_all(&work);
            found.rows[i] = Some(rows);
        }
        found.rows.iter_mut().filter(|r| r.as_ref().is_some_and(Bits::empty)).for_each(|r| *r = None);
        Ok(())
    }

    /// `Want::Top`: groups by time (the head of this file).
    #[allow(clippy::too_many_arguments)]
    fn groups(&self, places: &Places, live: Vec<usize>, threads: usize, (newest, limit, after): (bool, usize, Option<i64>), found: &mut Found, lane: &mut Option<account::Lane>, sum: &mut Work, (turn, earlier): (&Turn, u64)) -> Result<()> {
        SEARCHED[15].fetch_add(1, Relaxed);
        if limit == 0 {
            return Ok(());
        }
        let rank = |t: i64| if newest { t } else { !t };
        let cursor = after.map(rank);
        // (best rank, worst rank, pack), the best first. The times are of the live rows.
        let mut order: Vec<(i64, i64, usize)> = live
            .iter()
            .map(|&i| {
                let p = places.packs[i].as_ref().expect("a pack with a live row");
                if newest { (p.max, p.min, i) } else { (!p.min, !p.max, i) }
            })
            .collect();
        order.sort_unstable_by_key(|x| (Reverse(x.0), x.2));
        // A pack whose every row is before the cursor is not asked.
        let before = order.len();
        order.retain(|x| cursor.is_none_or(|c| x.1 <= c));
        SEARCHED[8].fetch_add((before - order.len()) as u64, Relaxed);
        // What the conditions before this one need counts as read. (A list of spans has one condition: 0.)
        let (mut kept, mut used): (Vec<i64>, u64) = (vec![], earlier);
        let (mut at, mut size_of_group) = (0, FIRST_GROUP);
        while at < order.len() {
            // Strictly worse than the worst kept row: no pack that is left can have a row of the list.
            if kept.len() >= limit && order[at].0 < kept[limit - 1] {
                break;
            }
            let group: Vec<usize> = order[at..(at + size_of_group).min(order.len())].iter().map(|x| x.2).collect();
            SEARCHED[13].fetch_add(1, Relaxed);
            // And the ranks that each pack of the group gives back, and those that are kept.
            self.answer_room(places, &group, (group.len() + 2) * limit * 8 + group.len() * (3 * size_of::<Result<Topped>>() + 64), found, lane);
            let helpers = Helpers::take(if lane.is_some() { 0 } else { threads - 1 });
            let left = self.call.scan.saturating_sub(used);
            let got = each(&group, helpers.0, &|i| self.alone(&|| self.topped(places, i, &kept, left)));
            drop(helpers);
            // The first error in the order of the packs of the commit, as for a count.
            let mut sorted: Vec<(usize, Result<Topped>)> = group.iter().copied().zip(got).collect();
            sorted.sort_by_key(|x| x.0);
            let (ids, got): (Vec<usize>, Vec<Result<Topped>>) = sorted.into_iter().unzip();
            let got = Self::first_error(&ids, got)?;
            let mut over = false;
            for (i, t) in ids.into_iter().zip(got) {
                sum.add_all(&t.work);
                used += t.work.plain;
                over |= t.over;
                SEARCHED[if t.left_out { 8 } else { 1 }].fetch_add(1, Relaxed);
                SEARCHED[9].fetch_add(t.frames_left, Relaxed);
                kept.extend(t.ranks);
                found.rows[i] = t.rows;
            }
            if over || used > self.call.scan {
                return Err(self.refuse(format!(
                    "text: this search read {} of packed text for the first rows of its list and must read more, over the limit of {}. Use a shorter time range or one more condition, search for whole words, or raise the limit (`pack_scan_bytes`; `--pack-scan-mb` of a magpie-server that takes writes)",
                    size(used, false),
                    size(self.call.scan, false)
                )));
            }
            kept.sort_unstable_by(|a, b| b.cmp(a));
            kept.truncate(limit);
            (at, size_of_group) = (at + group.len(), (size_of_group * 2).min(LARGEST_GROUP));
        }
        SEARCHED[8].fetch_add((order.len() - at) as u64, Relaxed);
        turn.tell(used - earlier);
        Ok(())
    }
}

impl Query for PackRows {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(PackWeight { rows: self.clone() }))
    }

    fn query_terms<'a>(&'a self, _: &mut dyn FnMut(&'a Term, bool)) {}
}

struct PackWeight {
    rows: PackRows,
}

impl PackWeight {
    /// The documents of one segment whose row is in the answer. It waits for the answer of the packs.
    fn docs(&self, seg: &SegmentReader) -> tantivy::Result<Option<BitSet>> {
        let call = &*self.rows.call;
        if row_column(&call.fs, seg).map_err(through)?.is_none() {
            return Ok(None);
        }
        // The answer is of one snapshot: its dead rows came from the documents of that snapshot alone.
        if !call.at.0.spans.segment_readers().iter().any(|s| s.segment_id() == seg.segment_id() && s.delete_opstamp() == seg.delete_opstamp()) {
            return Err(TantivyError::InternalError(format!(
                "a filter with a text was built for one snapshot of the store and is run on another: segment {} is not in its snapshot",
                seg.segment_id().short_uuid_string()
            )));
        }
        self.rows.answer()?.docs_of(call, seg)
    }
}

impl Weight for PackWeight {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        Ok(match self.docs(seg)? {
            Some(docs) => Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)),
            None => Box::new(EmptyScorer),
        })
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.docs(seg)?.is_some_and(|docs| docs.contains(doc)) {
            true => Ok(Explanation::new("the row of the document in its pack meets the filter", 1.0)),
            false => Err(TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}

/// The documents of a filter in a store with packs (8.1): `live`, today's query, answers for the documents that
/// are not packed, and `rows` for the packed ones. Never both for one document.
///
/// The two are asked at the same time (8.7, change b): when the query is made ready for the segments, the packs
/// start on a thread of their own, and this thread goes on with the live part.
#[derive(Clone, Debug)]
pub(crate) struct Joined {
    pub(crate) live: Unpacked,
    pub(crate) rows: PackRows,
}

impl Query for Joined {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        self.rows.start();
        BooleanQuery::union(vec![Box::new(self.live.clone()), Box::new(self.rows.clone())]).weight(scoring)
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.live.query_terms(visitor)
    }
}

pub(crate) fn joined(live: Box<dyn Query>, rows: PackRows) -> Joined {
    Joined { live: Unpacked(live), rows }
}

#[cfg(test)]
mod tests {
    use tantivy::collector::Count;

    use super::{Arc, At, Fold, Lease, Place, SegPacks};
    use crate::{Durability, Filter, Options, Span, Store, Text};

    /// Planted bug 8 of the review of gate 7: the documents of a pack in several runs of one segment, with another
    /// pack between them. The first and the last document, the times and the highest row are of ALL its runs.
    #[test]
    fn the_runs_of_a_pack_in_one_segment_are_one_place() {
        let mut fold = Fold::default();
        // (document, pack, start, row): pack 7 has three runs, and its best values are in three different ones.
        for (doc, id, t, row) in [(2, 7, 900, 3), (3, 7, 950, 4), (4, 9, 100, 0), (5, 9, 120, 1), (6, 7, 50, 9), (8, 9, 80, 2), (9, 7, 400, 1), (11, 7, 300, 0)] {
            fold.add(doc, id, t, row);
        }
        let got: Vec<_> = fold.done().iter().map(|p| (p.id, p.first, p.last, p.min, p.max, p.top)).collect();
        assert_eq!(got, [(7, 2, 11, 50, 950, 9), (9, 4, 8, 80, 120, 2)]);
    }

    /// Planted bug 9 of the review of gate 7: a pack whose documents stand in two segments. No job makes one today
    /// (a job writes one segment, and a merge only joins), so the rule is held here: each segment is a range of its
    /// own, and the times and the rows are of both.
    #[test]
    fn a_pack_in_two_segments_has_a_range_in_each() {
        let mut fold = [Fold::default(), Fold::default()];
        fold[0].add(4, 3, 700, 5);
        fold[0].add(5, 3, 800, 6);
        fold[1].add(0, 3, 100, 40);
        fold[1].add(1, 3, 200, 2);
        let mut place: Option<Place> = None;
        for (ord, f) in fold.into_iter().enumerate() {
            let of = Arc::new(SegPacks { packs: f.done(), live: vec![None], _lease: Lease::default() });
            Place::add(&mut place, ord as u32, &of, 0);
        }
        let place = place.unwrap();
        assert_eq!((place.ranges.as_slice(), place.min, place.max, place.rows), ([(0, 4, 5), (1, 0, 1)].as_slice(), 100, 800, 41));
    }

    /// The live part never stops on a packed document: not at its start, not after a step, not after a seek.
    #[test]
    fn a_seek_of_the_live_part_goes_past_packed_documents() {
        use tantivy::query::{AllQuery, EnableScoring, Query};
        use tantivy::{DocSet, TERMINATED};
        let dir = std::env::temp_dir().join(format!("magpie-pack-ask-seek-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        // Runs in commits of their own, three of four packed, until the merges of the store put packed and live
        // documents into one segment. (The close waits for the merges, and the open shows them.)
        for i in 0..40 {
            let trace = format!("t{i:02}");
            let mut s = Span::new(&trace, "s", "agent_run", i);
            s.input = "some words".into();
            store.write(vec![s]).unwrap();
            store.commit().unwrap();
            if i % 4 != 2 {
                crate::store::testing::publish_packs(&store, &[trace], None).unwrap();
            }
        }
        store.close().unwrap();
        let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        let (s, _) = store.spans();
        let weight = super::Unpacked(Box::new(AllQuery)).weight(EnableScoring::disabled_from_searcher(&s)).unwrap();
        let mut stops = 0;
        for seg in s.segment_readers() {
            let packed = super::row_column(&store.fields, seg).unwrap();
            let live = |d: &u32| !seg.is_deleted(*d) && packed.as_ref().is_none_or(|c| c.first(*d).is_none());
            // A scorer gives deleted documents too: the collector leaves them out.
            let next = |from: u32| (from..seg.max_doc()).find(|d| packed.as_ref().is_none_or(|c| c.first(*d).is_none())).unwrap_or(TERMINATED);
            for target in 0..seg.max_doc() {
                let mut it = weight.scorer(seg, 1.0).unwrap();
                assert_eq!(it.doc(), next(0));
                if it.doc() < target {
                    assert_eq!(it.seek(target), next(target), "a seek to document {target}");
                    assert_eq!(it.doc(), next(target));
                    stops += u32::from(!live(&target));
                }
            }
        }
        assert!(stops > 0, "no seek went to a packed document");
        store.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The answer of the packs is of ONE snapshot: its dead rows came from the documents of that snapshot. A query
    /// with a text that is run on another snapshot is an error, never an answer of old rows.
    #[test]
    fn a_query_with_a_text_is_refused_on_another_snapshot() {
        let dir = std::env::temp_dir().join(format!("magpie-pack-ask-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
        let span = |id: &str, text: &str| {
            let mut s = Span::new("a", id, "agent_run", 0);
            s.input = text.into();
            s
        };
        store.write(vec![span("s1", "keep this"), span("s2", "keep more")]).unwrap();
        store.commit().unwrap();
        crate::store::testing::publish_packs(&store, &["a".to_string()], None).unwrap();
        let word = Filter { text: Some(Text::Words("keep".into())), ..Default::default() };
        let (old, old_packs) = store.spans();
        let q = store.build(&At::new(&old, &old_packs), &word).unwrap();
        assert_eq!(old.search(&*q, &Count).unwrap(), 2);
        // The next snapshot: one packed span is replaced, so its row is dead there.
        store.upsert(vec![span("s1", "other words")]).unwrap();
        store.commit().unwrap();
        let (new, new_packs) = store.spans();
        let e = new.search(&*q, &Count).unwrap_err().to_string();
        assert!(e.contains("built for one snapshot of the store and is run on another"), "{e}");
        // On its own snapshot the old query still has its answer, and a query for the new one has the new answer.
        assert_eq!(old.search(&*q, &Count).unwrap(), 2);
        assert_eq!(new.search(&*store.build(&At::new(&new, &new_packs), &word).unwrap(), &Count).unwrap(), 1);
        store.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
