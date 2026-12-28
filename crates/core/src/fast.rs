//! The fast search of pieces (ANU-72 build step 3, gate 4; docs/DESIGN-PIECES.md 6.1 to 6.4, and 6.7 points 1 to 4
//! and 8). It answers a part of a text condition on `input` or `output` in a segment where a span has a recipe
//! (a text with a pointer). A segment with no recipe in the field is answered by today's query, and the fast search
//! is not entered (scan.rs `ScanWeight::answer`): a store with no pieces searches as before.
//!
//! The words of a text are the words of its own pieces and the words of its pointer pieces that the own pieces do
//! not have (W, invariant I2). So:
//! - `Word` (one word): today's list of the word in the text field, with its list in the words field. The two
//!   lists of a word never share a span (I2).
//! - `Within` (`contains` or `prefix` with one word): the pattern of `contains.rs` walks the word list of the text
//!   field; each word that matches gives its list there and, by one look-up, its list in the words field. The words
//!   that only the words field of the segment has are a part of the reader state (`Words`), tested with the pattern.
//! - `Phrase` (two words or more), the answer of segment X is A, B, C and, for 10 positions or more, D:
//!   - A: today's phrase query on the own text of X. Every text with no pointer is whole there.
//!   - B: a match in the own text of a span O of any segment Y, inside its own pieces `lo ..= hi` (no gap can lie
//!     inside a match: the guard of `Store::build`), is a match of every span of X whose recipe names `lo ..= hi`
//!     one after the other. The matches of Y are a CELL of the search (one for each segment Y, kept for the search,
//!     reserved in the budget); the spans of X come from the list `r_piece = lo`.
//!   - C: today's phrase query on the stitches of X (`x_in`, `x_out`), only for a phrase of 9 positions or fewer:
//!     the slots of two stitches are 17 positions apart or more, and a phrase of 9 positions has at most 8 left out.
//!     A, B and C are every answer of such a phrase: a middle piece has 8 positions or more (C2), so the phrase lies
//!     in one piece (A or B) or over one border: a glued pair (A or B) or a seam of the span, whose stitch is in its
//!     own document (I3).
//!   - D: a phrase of 10 positions or more. Every span of X with a pointer in the field, that is no answer yet and
//!     has every word in its own text or in W, is tested against its recipe: the places of the words are read in
//!     the own text of the owner of each piece (the word lists with positions), the owners found in the map of the
//!     trace and hour (owners.rs `Texts::map`, columns only). No stored document is read.
//!
//! THE READER STATE AND ITS BUDGET (6.7). The parts of a segment (`SegInfo`, the bits of the numbers it points to,
//! the words that only its words field has) are made when a search first needs them, kept in a cache of the store
//! by the id of the segment, and counted in one budget of the store (`BUDGET`, 64 MiB): bytes are RESERVED before
//! they are allocated, for the capacity of the containers (a list that grows reserves each step before it grows).
//! A part is counted until its last holder lets it go: the cache and each running search that holds it (an `Arc`;
//! the bytes go back when the last one drops), also when a commit replaced the searcher meanwhile. What a search
//! keeps for itself (the cells of B, the work of D) is reserved in the same budget, and at most `SEARCH_BUDGET` for
//! one search: over it, the cells used longest ago that no worker holds go, and are made again when asked for.
//! When a reservation does not fit, first the parts that no search holds go (the one used longest ago first);
//! still no room: the search makes nothing more and does NOT wait: its target segment X is answered by the scan
//! search (scan.rs), whether the part that did not fit is of X or of a segment Y. Before it scans, the worker lets
//! go of the parts that only it holds; the cells of the search stay with the search. Two searches that want one
//! part: one makes it, the other waits for that one part (making a part never waits for room), and nothing is
//! reserved twice.

use std::any::Any;
use std::mem::size_of;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};

use tantivy::columnar::Column;
use tantivy::index::SegmentId;
use tantivy::postings::{BlockSegmentPostings, Postings as _, SegmentPostings, TermInfo};
use tantivy::query::{BooleanQuery, EnableScoring, PhraseQuery, Query, Scorer, TermQuery, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{BitSet, DocId, DocSet, InvertedIndexReader, Searcher, SegmentReader, Term, TERMINATED};
use tantivy_fst::{Automaton, Regex};

use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::{cut, tokenizer};

/// The reader budget of a store (6.7): the bytes of the parts of the reader state, of what running searches hold,
/// and of what is being made. `testing::state_budget` sets another number for one store.
pub(crate) const BUDGET: usize = 64 << 20;
/// What one search keeps for itself, inside `BUDGET` (6.7 point 3). `testing::search_budget` sets another number.
pub(crate) const SEARCH_BUDGET: usize = 16 << 20;
/// A phrase of more positions than this is not looked for in the stitches (C), but tested by D.
const STITCH_PHRASE: u32 = 9;

/// The counts of the fast search (`testing::fast_counts`, `FAST_DONE`). A segment is one part of a text condition on
/// one field of one segment that has a recipe in that field.
pub const FAST_NAMES: [&str; FAST_COUNT] = [
    "segments answered by the fast search: one word",
    "segments answered by the fast search: a phrase",
    "segments answered by the fast search: contains or prefix of one word",
    "segments that fell back to the scan: one word",
    "segments that fell back to the scan: a phrase",
    "segments that fell back to the scan: contains or prefix of one word",
    "segments answered by the scan: contains or prefix of several words (gate 5)",
    "parts of the reader state made",
    "parts dropped for room",
    "cells made (the matches of a segment Y, for B)",
    "cells dropped for room in their search",
    "spans tested against their recipes (D)",
    "of them, an answer",
    "answers found only in a stitch (C)",
    "bytes of the parts dropped for room",
    "segments answered by the direct path (gate 4b)",
    "segments where the shortest key chose the whole answer",
    "direct path stopped: no fuel",
    "direct path stopped: no room",
    "candidates tested by the direct path",
    "of them, an answer",
    "of them, no answer",
    "candidates with a pointer tested by holds",
    "steps of the direct path over their charge (must be 0)",
    "positions read by the direct path",
    "cursors opened by the direct path",
    "segments with no try: the fuel of the call was out",
    "steps spent by the direct path",
    "columns of the pieces opened (at the open: a kept part made, or a column for one query)",
    "kept parts of columns found (no open)",
    "positions files opened (at the open)",
    "candidates with a pointer refused by the word check before holds (gate 4c, D301)",
    "segments started by the rarest word (gate 4c, D300)",
    "candidates of the word start (gate 4c, D300)",
    "fields of a candidate skipped by the bits of the word start (gate 4c, D300)",
    "kept columns of trace ids made (gate 4c, D302)",
    "kept columns of trace ids found (no open, gate 4c, D302)",
    "times the work of D started again past what it keeps (D454)",
    "cursors of D started again from their kept copy (no open, D457)",
    // In `FAST_DONE` only (a build has no store): `contains::automaton`.
    "automatons built for a `contains` or `prefix` of one piece (once for a query, D711)",
    "segments asked what they own, for B of a phrase (once for a call, D714)",
    "lists of `r_piece` read by B of a phrase",
    "bit sets of a whole segment made for the answer of a phrase (D715)",
];
/// The number of counts.
pub const FAST_COUNT: usize = 43;
/// 39: see `FAST_NAMES`.
pub(crate) const AUTOMATONS: usize = 39;
const WORK_AGAIN: usize = 37;
const REWOUND: usize = 38;
const OWNERS_ASKED: usize = 40;
const LISTS_BACK: usize = 41;
const PHRASE_BITS: usize = 42;
pub(crate) const FAST_WORD: usize = 0;
const FALLBACK: usize = 3;
pub(crate) const SCAN_SEVERAL: usize = 6;
const MADE: usize = 7;
const DROPPED: usize = 8;
const CELLS: usize = 9;
const CELLS_DROPPED: usize = 10;
const TESTED: usize = 11;
const TESTED_YES: usize = 12;
const BY_STITCH: usize = 13;
const DROPPED_BYTES: usize = 14;
pub(crate) const N_DIRECT: usize = 15;
pub(crate) const N_WHOLE: usize = 16;
pub(crate) const N_NO_FUEL: usize = 17;
pub(crate) const N_NO_ROOM: usize = 18;
pub(crate) const N_TESTED: usize = 19;
pub(crate) const N_YES: usize = 20;
pub(crate) const N_NO: usize = 21;
pub(crate) const N_HOLDS: usize = 22;
pub(crate) const N_OVER: usize = 23;
pub(crate) const N_POSITIONS: usize = 24;
pub(crate) const N_CURSORS: usize = 25;
pub(crate) const N_NO_TRY: usize = 26;
pub(crate) const N_STEPS: usize = 27;
pub(crate) const N_COL_OPENS: usize = 28;
pub(crate) const N_COL_HITS: usize = 29;
pub(crate) const N_POS_OPENS: usize = 30;
pub(crate) const N_CHECK_NO: usize = 31;
pub(crate) const N_WORD_START: usize = 32;
pub(crate) const N_WORD_CANDS: usize = 33;
pub(crate) const N_BITS_SKIP: usize = 34;
pub(crate) const N_IDS_MADE: usize = 35;
pub(crate) const N_IDS_HITS: usize = 36;
/// What the direct path of one call may hold (gate 4b, D191), inside `BUDGET` and apart from `SEARCH_BUDGET`.
/// `testing::direct_budget` sets another number.
pub(crate) const DIRECT_BUDGET: usize = 4 << 20;

/// In this process, one number for each name of `FAST_NAMES` (`testing::FAST_DONE`).
pub static FAST_DONE: [AtomicU64; FAST_COUNT] = [const { AtomicU64::new(0) }; FAST_COUNT];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn internal(what: &str) -> tantivy::TantivyError {
    tantivy::TantivyError::InternalError(format!("the fast search: {what}"))
}

/// Bytes reserved in the budget of a store. They go back when the lease is dropped.
pub(crate) struct Lease {
    bytes: usize,
    used: Arc<AtomicUsize>,
    /// The bytes of the search that holds it (a cell, the work of D): they count against `SEARCH_BUDGET` too.
    search: Option<Arc<AtomicUsize>>,
}

impl Lease {
    /// `n` of its bytes (at most all) as a lease of their own, in the same counts: what outlives the work that
    /// reserved it (the answer list of the direct path, held by its scorer: B1 of the review of 2026-12-03).
    pub(crate) fn split(&mut self, n: usize) -> Lease {
        let n = n.min(self.bytes);
        self.bytes -= n;
        Lease { bytes: n, used: self.used.clone(), search: self.search.clone() }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Relaxed);
        if let Some(s) = &self.search {
            s.fetch_sub(self.bytes, Relaxed);
        }
    }
}

/// A part, a cell or a work of D: (what, bytes reserved, bytes allocated: the capacities of its containers).
pub(crate) trait Measure: Send + Sync {
    fn measure(&self) -> (&'static str, usize, usize);
}

enum Slot {
    /// A search makes it; the others wait for it (`ReaderState::made`).
    Making,
    /// The part, the tick of its last use, and the bytes it reserved when it was made.
    Ready(Arc<dyn Any + Send + Sync>, u64, usize),
}

#[derive(Default)]
struct Cache {
    map: HashMap<(SegmentId, u8), Slot>,
    tick: u64,
}

/// The counts of a store (`FAST_NAMES`): more than 32, so `Default` by hand.
pub(crate) struct Counts(pub [AtomicU64; FAST_COUNT]);

impl Default for Counts {
    fn default() -> Counts {
        Counts(std::array::from_fn(|_| AtomicU64::new(0)))
    }
}

impl std::ops::Deref for Counts {
    type Target = [AtomicU64; FAST_COUNT];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The reader state of a store (6.7): its parts, in a cache by segment, and the budget.
#[derive(Default)]
pub(crate) struct ReaderState {
    /// `testing::state_budget` (0: `BUDGET`).
    pub budget: AtomicUsize,
    /// `testing::search_budget` (0: `SEARCH_BUDGET`).
    pub search_budget: AtomicUsize,
    /// The bytes reserved now: every part, cell and work that is alive.
    pub used: Arc<AtomicUsize>,
    /// The most bytes reserved at one time, and the reservations refused (`take` with no room): counts of the
    /// ledger of gate 6 (`testing::ledger`), read only by it.
    high: AtomicUsize,
    refused: AtomicU64,
    cache: Mutex<Cache>,
    made: Condvar,
    /// `testing::fast_counts`.
    pub counts: Counts,
    /// `testing::state_parts`: when Some (a test asked), every part, cell and work made since, while it is alive.
    pub live: Mutex<Option<Vec<Weak<dyn Measure>>>>,
    /// `testing::fast_hold`: the next segment of a fast search waits here once it holds its parts and cells.
    pub hold: Mutex<Option<Arc<crate::store::testing::Hold>>>,
    /// `testing::narrow`: 0 adaptive, 1 the direct path always (no fallback), 2 the whole answer always (gate 4b).
    pub narrow: std::sync::atomic::AtomicU8,
    /// `testing::narrow_threshold` (0: `narrow::NARROW`).
    pub narrow_t: std::sync::atomic::AtomicU32,
    /// `testing::narrow_start` (gate 4c, D300): 0 the shorter list, 1 the key always, 2 the rarest word always.
    pub narrow_start: std::sync::atomic::AtomicU8,
    /// `testing::narrow_fuel` (0: `narrow::FUEL`).
    pub fuel: AtomicU64,
    /// `testing::fuel_log`: the fuel of the last call keeps a log of its charges.
    pub fuel_log: std::sync::atomic::AtomicBool,
    pub last_fuel: Mutex<Option<Arc<crate::prim::Fuel>>>,
    /// `testing::direct_budget` (0: `DIRECT_BUDGET`).
    pub direct_budget: AtomicUsize,
    /// `testing::admission`: a hook between the read of a request count and its change (B2 of the review of
    /// 2026-12-03). `admit_on` is read first, so a store with no hook pays one relaxed load.
    pub admit_on: std::sync::atomic::AtomicBool,
    pub admit: Mutex<Option<Arc<Admission>>>,
    /// The answers of the check "a segment has a recipe in field w" (`has_recipe`), kept: a segment never changes,
    /// and the cold check (a DIRECTORY charge for each field) paid on every call for each segment with no recipe
    /// used up the fuel of a call on a store of many segments (the suites of 2026-12-04, `model_rebuild` seed
    /// 7022). Bookkeeping, not in the budget: pruned with the parts (`prune`), and emptied at `RECIPE_MEMO` entries.
    recipes: Mutex<HashMap<(SegmentId, u8), bool>>,
    /// The store reads its files through folders whose reads allocate (`Store::open_on`: S3, or a folder of a test;
    /// a local store maps its files): a kept part that keeps the bytes of a read reserves them (D302, the review of
    /// `cef2d4c`, M1).
    pub owned_reads: std::sync::atomic::AtomicBool,
}

/// The most answers of the check of the recipes that the reader state keeps (2 for each segment).
const RECIPE_MEMO: usize = 4_096;

/// The hook of `testing::admission` for one request count (`which`: 0 the direct count, 1 the search count): the
/// first `parties` admissions wait for each other (at most 5 s) between the read of the count and its change, and
/// the largest value the count reached after an admission is kept.
pub struct Admission {
    pub(crate) which: u8,
    parties: usize,
    arrived: Mutex<usize>,
    all: Condvar,
    /// The largest value of the count after an admission.
    pub peak: AtomicUsize,
    /// True when the parties met (each waited for the others, not for the time out).
    pub met: std::sync::atomic::AtomicBool,
}

impl Admission {
    pub(crate) fn new(which: u8, parties: usize) -> Admission {
        Admission { which, parties, arrived: Mutex::new(0), all: Condvar::new(), peak: AtomicUsize::new(0), met: std::sync::atomic::AtomicBool::new(false) }
    }

    fn pause(&self) {
        let mut n = lock(&self.arrived);
        if *n >= self.parties {
            return;
        }
        *n += 1;
        if *n == self.parties {
            self.met.store(true, Relaxed);
            self.all.notify_all();
            return;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while *n < self.parties {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return;
            }
            n = self.all.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// `testing::fast_hold`: the thread waits here once, if a test set a hold.
pub(crate) fn hold(state: &ReaderState) {
    let hold = lock(&state.hold).take();
    if let Some(h) = hold {
        h.wait();
    }
}

/// The hook of a request count, if a test set one for it.
fn admission(state: &ReaderState, which: u8) -> Option<Arc<Admission>> {
    if !state.admit_on.load(Relaxed) {
        return None;
    }
    lock(&state.admit).clone().filter(|a| a.which == which)
}

/// What an admission to a request count gave.
#[derive(Debug, PartialEq)]
pub(crate) enum Admit {
    Yes,
    /// The request count would pass its limit.
    Over,
    /// The store's budget refused (`reserve` was false).
    NoRoom,
}

/// Takes `n` bytes of a request count (`count`, at most `limit`) and of the store (`reserve`). The count is read and
/// changed in ONE step (a compare-and-swap): two workers that read the same value cannot both pass the limit (B2 of
/// the review of 2026-12-03; before, a check and a later add let both pass). The count is taken first; when the
/// store then refuses, the count gives its bytes back.
pub(crate) fn admit(count: &AtomicUsize, limit: usize, n: usize, hook: Option<&Admission>, reserve: impl FnOnce() -> bool) -> Admit {
    let mut now = count.load(Relaxed);
    loop {
        let Some(next) = now.checked_add(n).filter(|t| *t <= limit) else { return Admit::Over };
        if let Some(h) = hook {
            h.pause();
        }
        match count.compare_exchange_weak(now, next, Relaxed, Relaxed) {
            Ok(_) => {
                // The count as it is now (not the value this admission computed): a lost update shows here.
                if let Some(h) = hook {
                    h.peak.fetch_max(count.load(Relaxed), Relaxed);
                }
                break;
            }
            Err(seen) => now = seen,
        }
    }
    if !reserve() {
        count.fetch_sub(n, Relaxed);
        return Admit::NoRoom;
    }
    Admit::Yes
}

/// Takes the slot of a part out of its cache when the search that makes it fails or panics.
struct Making<'a> {
    state: &'a ReaderState,
    key: (SegmentId, u8),
    done: bool,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        if !self.done {
            lock(&self.state.cache).map.remove(&self.key);
            self.state.made.notify_all();
        }
    }
}

impl ReaderState {
    fn budget(&self) -> usize {
        match self.budget.load(Relaxed) {
            0 => BUDGET,
            n => n,
        }
    }

    /// No test asks for a way of its own inside a filter (`testing::narrow` and the switches next to it).
    pub(crate) fn no_policy(&self) -> bool {
        self.narrow.load(Relaxed) == 0
            && self.narrow_t.load(Relaxed) == 0
            && self.narrow_start.load(Relaxed) == 0
            && self.fuel.load(Relaxed) == 0
            && self.direct_budget.load(Relaxed) == 0
            && !self.fuel_log.load(Relaxed)
    }

    /// For the ledger of gate 6 (`testing::ledger`): [the budget, the bytes reserved now, the most reserved at one
    /// time, the reservations refused].
    pub(crate) fn ledger(&self) -> [u64; 4] {
        [self.budget() as u64, self.used.load(Relaxed) as u64, self.high.load(Relaxed) as u64, self.refused.load(Relaxed)]
    }

    pub(crate) fn count(&self, i: usize, n: u64) {
        self.counts[i].fetch_add(n, Relaxed);
        FAST_DONE[i].fetch_add(n, Relaxed);
    }

    fn register(&self, p: Weak<dyn Measure>) {
        if let Some(live) = lock(&self.live).as_mut() {
            live.retain(|w| w.strong_count() > 0);
            live.push(p);
        }
    }

    /// Takes `n` bytes of the budget, under the lock of the cache: room is made by dropping the parts that no
    /// search holds, the one used longest ago first. False: no room, and nothing was taken.
    fn take(&self, c: &mut Cache, n: usize) -> bool {
        let budget = self.budget();
        loop {
            if self.used.load(Relaxed).checked_add(n).is_some_and(|t| t <= budget) {
                let now = self.used.fetch_add(n, Relaxed) + n;
                self.high.fetch_max(now, Relaxed);
                return true;
            }
            let victim = c.map.iter().filter_map(|(k, s)| match s {
                Slot::Ready(p, t, b) if Arc::strong_count(p) == 1 => Some((*t, *k, *b)),
                _ => None,
            });
            let Some((_, key, bytes)) = victim.min_by_key(|v| v.0) else {
                self.refused.fetch_add(1, Relaxed);
                return false;
            };
            // Its lease goes back when the part drops: here, as nobody else holds it. (A part that a search still
            // holds is never taken out: its bytes are counted until that search lets go.)
            c.map.remove(&key);
            self.count(DROPPED, 1);
            self.count(DROPPED_BYTES, bytes as u64);
        }
    }

    /// A lease of `n` bytes, or None: no room.
    pub(crate) fn reserve(&self, n: usize) -> Option<Lease> {
        let mut c = lock(&self.cache);
        self.take(&mut c, n).then(|| Lease { bytes: n, used: self.used.clone(), search: None })
    }

    /// `n` bytes more for a lease. False: no room (the lease is as it was).
    pub(crate) fn grow(&self, lease: &mut Lease, n: usize) -> bool {
        let mut c = lock(&self.cache);
        if !self.take(&mut c, n) {
            return false;
        }
        lease.bytes += n;
        true
    }

    /// The part `kind` of segment `seg`: from the cache, or made by `make` (which reserves what it allocates). A
    /// part that another search makes is waited for. None: it did not fit.
    fn part<T: Measure + Any>(&self, seg: SegmentId, kind: u8, make: impl FnOnce(&ReaderState) -> tantivy::Result<Option<T>>) -> tantivy::Result<Option<Arc<T>>> {
        let key = (seg, kind);
        let mut c = lock(&self.cache);
        loop {
            c.tick += 1;
            let tick = c.tick;
            let wait = match c.map.get_mut(&key) {
                Some(Slot::Ready(p, t, _)) => {
                    *t = tick;
                    let p = p.clone();
                    drop(c);
                    return p.downcast::<T>().map(Some).map_err(|_| internal("a part of another kind under its key"));
                }
                Some(Slot::Making) => true,
                None => false,
            };
            if !wait {
                break;
            }
            c = self.made.wait(c).unwrap_or_else(|e| e.into_inner());
        }
        c.map.insert(key, Slot::Making);
        drop(c);
        let mut making = Making { state: self, key, done: false };
        let made = make(self)?;
        let mut c = lock(&self.cache);
        let out = made.map(Arc::new);
        match &out {
            Some(p) => {
                c.tick += 1;
                let tick = c.tick;
                c.map.insert(key, Slot::Ready(p.clone(), tick, p.measure().1));
                self.count(MADE, 1);
            }
            None => drop(c.map.remove(&key)),
        }
        making.done = true;
        drop(c);
        self.made.notify_all();
        if let Some(p) = &out {
            self.register(Arc::downgrade(p) as Weak<dyn Measure>);
        }
        Ok(out)
    }

    /// The part `kind` of segment `seg` if it is in the cache, made by nobody here (a look that makes nothing).
    pub(crate) fn peek<T: Any + Send + Sync>(&self, seg: SegmentId, kind: u8) -> Option<Arc<T>> {
        match lock(&self.cache).map.get(&(seg, kind)) {
            Some(Slot::Ready(p, ..)) => p.clone().downcast::<T>().ok(),
            _ => None,
        }
    }

    /// The cache forgets every part that no search holds (`testing::state_budget`: a new budget acts at once).
    pub(crate) fn forget(&self) {
        lock(&self.cache).map.retain(|_, slot| !matches!(slot, Slot::Ready(p, ..) if Arc::strong_count(p) == 1));
    }

    /// The cache forgets the parts of segments that are not in `searcher` and that no search holds (a commit or a
    /// merge replaced them).
    pub(crate) fn prune(&self, searcher: &Searcher) {
        let ids: Vec<SegmentId> = searcher.segment_readers().iter().map(|s| s.segment_id()).collect();
        let mut c = lock(&self.cache);
        c.map.retain(|(seg, _), slot| ids.contains(seg) || !matches!(slot, Slot::Ready(p, ..) if Arc::strong_count(p) == 1));
        drop(c);
        lock(&self.recipes).retain(|(seg, _), _| ids.contains(seg));
    }
}

/// One public call (gate 4b, D191): the search budget of all its parts and fields (16 MiB, the room of the whole
/// answer), the budget of its direct path, its fuel, the columns its searches opened. Every `Store::build` of a call
/// takes the same one (`ask`), so a query of several parts holds `SEARCH_BUDGET` in all, not for each part.
pub(crate) struct Ask {
    pub(crate) search: Arc<AtomicUsize>,
    pub(crate) direct: Arc<AtomicUsize>,
    pub(crate) fuel: Arc<crate::prim::Fuel>,
    /// The fuel could not pay a primitive: every later segment of the call takes the whole answer with no try.
    pub(crate) out: std::sync::atomic::AtomicBool,
    /// The call is a count of a text and nothing else: it reads the text fields' word lists of every segment
    /// (`info_of`). A list of rows can stop before the last segment, and a key can rule a segment out.
    pub(crate) every_text: std::sync::atomic::AtomicBool,
    cols: Mutex<HashMap<SegmentId, Arc<Cols>>>,
    /// The positions of each text field of a segment (the slice of its `.pos` file), opened once for the call.
    pos: Mutex<HashMap<SegmentId, Arc<PosPart>>>,
    /// The kept column of trace ids of each segment that the call used (D302).
    ids: Mutex<HashMap<SegmentId, Arc<TraceIds>>>,
}

impl Ask {
    fn new(state: &ReaderState) -> Ask {
        let steps = match state.fuel.load(Relaxed) {
            0 => crate::narrow::FUEL,
            n => n,
        };
        let fuel = Arc::new(crate::prim::Fuel::new(steps, state.fuel_log.load(Relaxed)));
        if state.fuel_log.load(Relaxed) {
            *lock(&state.last_fuel) = Some(fuel.clone());
        }
        Ask { search: Arc::default(), direct: Arc::default(), fuel, out: Default::default(), every_text: Default::default(), cols: Mutex::default(), pos: Mutex::default(), ids: Mutex::default() }
    }
}

thread_local! {
    static ASK: std::cell::RefCell<Option<Arc<Ask>>> = const { std::cell::RefCell::new(None) };
}

/// While it lives, every `Store::build` on this thread takes one `Ask` (a call that builds several queries holds it).
pub(crate) struct AskScope(bool);

impl Drop for AskScope {
    fn drop(&mut self) {
        if self.0 {
            ASK.with_borrow_mut(|a| *a = None);
        }
    }
}

/// The `Ask` of the call on this thread: made by the first scope, kept by the ones inside it.
pub(crate) fn ask_scope(state: &ReaderState) -> (AskScope, Arc<Ask>) {
    ASK.with_borrow_mut(|a| match a {
        Some(x) => (AskScope(false), x.clone()),
        None => {
            let x = Arc::new(Ask::new(state));
            *a = Some(x.clone());
            (AskScope(true), x)
        }
    })
}

/// The kinds of parts of the reader state.
const SEG_INFO: u8 = 0;
const BITS: u8 = 1;
/// + 0 for `input`, + 1 for `output`.
const WORDS: u8 = 2;
/// The 7 numeric columns of the pieces (D195).
const COLS: u8 = 4;
/// The positions files of the two text fields (D195).
const POS: u8 = 5;
/// The column `trace_id` (gate 4c, D302).
const IDS: u8 = 6;
/// The column `started_at` of the one pass over the lists of words (word.rs, D690).
const TIMES: u8 = 7;

/// The first part of a segment: one pass over its columns of own pieces, two looks at word lists.
pub(crate) struct SegInfo {
    lease: Lease,
    /// [first, end) of the numbers its spans own (`p_in`, `p_out`): the smallest start and the largest END of a
    /// run, from every value (the header of a column has the largest VALUE, which is a start).
    pub(crate) own: Option<(u64, u64)>,
    /// [first, last] of the numbers its spans point to: the first and the last term of `r_piece`.
    pub(crate) pointed: Option<(u64, u64)>,
    /// The words field and the stitches of `input`, `output` have a word.
    pub(crate) has_w: [bool; 2],
    pub(crate) has_x: [bool; 2],
}

impl Measure for SegInfo {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("segment", self.lease.bytes, std::mem::size_of::<SegInfo>())
    }
}

fn u64_of(key: &[u8]) -> Option<u64> {
    <[u8; 8]>::try_from(key).ok().map(u64::from_be_bytes)
}

fn seg_info(state: &ReaderState, seg: &SegmentReader, fs: &Fields) -> tantivy::Result<Option<SegInfo>> {
    let Some(lease) = state.reserve(std::mem::size_of::<SegInfo>()) else { return Ok(None) };
    let ff = seg.fast_fields();
    let mut own: Option<(u64, u64)> = None;
    for name in &f::PIECE_COLUMNS[..2] {
        let p = ff.u64(name)?;
        for i in 0..p.values.num_vals() {
            let r = cut::run_of(p.values.get_val(i));
            own = Some(own.map_or((r.start, r.end), |(a, b)| (a.min(r.start), b.max(r.end))));
        }
    }
    let inv = seg.inverted_index(fs.r_piece)?;
    let terms = inv.terms();
    let pointed = match terms.num_terms() {
        0 => None,
        n => {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            terms.ord_to_term(0, &mut a)?;
            terms.ord_to_term(n as u64 - 1, &mut b)?;
            Some((u64_of(&a).ok_or_else(|| internal("a term of r_piece"))?, u64_of(&b).ok_or_else(|| internal("a term of r_piece"))?))
        }
    };
    let any = |field: Field| -> tantivy::Result<bool> { Ok(seg.inverted_index(field)?.terms().num_terms() > 0) };
    Ok(Some(SegInfo { lease, own, pointed, has_w: [any(fs.w[0])?, any(fs.w[1])?], has_x: [any(fs.x[0])?, any(fs.x[1])?] }))
}

/// The numbers that the spans of a segment point to: one bit for each number of [first, last] of `r_piece`.
pub(crate) struct Bits {
    lease: Lease,
    first: u64,
    words: Vec<u64>,
}

impl Measure for Bits {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("bits", self.lease.bytes, self.words.capacity() * 8)
    }
}

impl Bits {
    pub(crate) fn has(&self, n: u64) -> bool {
        let Some(i) = n.checked_sub(self.first) else { return false };
        self.words.get((i / 64) as usize).is_some_and(|w| w >> (i % 64) & 1 == 1)
    }
}

fn bits(state: &ReaderState, seg: &SegmentReader, fs: &Fields, (first, last): (u64, u64)) -> tantivy::Result<Option<Bits>> {
    let words = (last - first) / 64 + 1;
    let Some(bytes) = words.checked_mul(8).and_then(|b| usize::try_from(b).ok()) else { return Ok(None) };
    let Some(lease) = state.reserve(bytes) else { return Ok(None) };
    let mut b = Bits { lease, first, words: vec![0; words as usize] };
    let inv = seg.inverted_index(fs.r_piece)?;
    let mut terms = inv.terms().stream()?;
    while terms.advance() {
        let i = u64_of(terms.key()).ok_or_else(|| internal("a term of r_piece"))? - first;
        b.words[(i / 64) as usize] |= 1 << (i % 64);
    }
    Ok(Some(b))
}

/// The words that only the words field of a text field of a segment has (not its text field), one after the other.
pub(crate) struct Words {
    lease: Lease,
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl Measure for Words {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("words", self.lease.bytes, self.bytes.capacity() + self.ends.capacity() * 4)
    }
}

impl Words {
    fn word(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.bytes[start..self.ends[i] as usize]
    }

    /// The words from the first one that is not before `start` (the list is in the order of the bytes).
    pub(crate) fn from(&self, start: &[u8]) -> impl Iterator<Item = &[u8]> {
        let (mut lo, mut hi) = (0, self.ends.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.word(mid) < start {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (lo..self.ends.len()).map(|i| self.word(i))
    }
}

/// Grows `v` to hold `more` items more, reserving the bytes of the new capacity first (6.7 point 1). False: no room.
fn room<T>(state: &ReaderState, lease: &mut Lease, v: &mut Vec<T>, more: usize) -> bool {
    let need = v.len() + more;
    if need <= v.capacity() {
        return true;
    }
    let cap = need.max(v.capacity() * 2).max(16);
    if !state.grow(lease, (cap - v.capacity()) * std::mem::size_of::<T>()) {
        return false;
    }
    v.reserve_exact(cap - v.len());
    // An allocator may give more than asked: that is counted too.
    let extra = v.capacity().saturating_sub(cap) * std::mem::size_of::<T>();
    extra == 0 || state.grow(lease, extra)
}

/// Gate 5 (expand.rs): a lease in the store budget and in the search budget of the call.
pub(crate) fn call_lease(state: &ReaderState, ask: &Ask) -> Lease {
    Lease { bytes: 0, used: state.used.clone(), search: Some(ask.search.clone()) }
}

/// Gate 5 (pfast.rs): the parts of a segment that the whole answer of a phrase uses, for a pattern: its first part,
/// the bits of the numbers it points to, its kept columns (free work, as the whole answer). None: no room.
pub(crate) fn info_of(state: &ReaderState, ask: &Ask, seg: &SegmentReader, fs: &Fields) -> tantivy::Result<Option<Arc<SegInfo>>> {
    state.part(seg.segment_id(), SEG_INFO, |st| {
        open_lists(seg, fs, ask.every_text.load(Relaxed), true)?;
        seg_info(st, seg, fs)
    })
}

/// Opens the word lists of a segment that a search is about to read, with one read of the folder where they are
/// neighbours in the file: a reader of a bucket made up to three requests for each list. `texts`: the two text fields.
/// `pieces`: what the first part of the segment looks at (`seg_info`).
pub(crate) fn open_lists(seg: &SegmentReader, fs: &Fields, texts: bool, pieces: bool) -> tantivy::Result<()> {
    let all = [fs.input, fs.output, fs.r_piece, fs.w[0], fs.w[1], fs.x[0], fs.x[1]];
    seg.open_inverted_indexes(&all[if texts { 0 } else { 2 }..if pieces { 7 } else { 2 }])
}

pub(crate) fn bits_of(state: &ReaderState, seg: &SegmentReader, fs: &Fields, pointed: (u64, u64)) -> tantivy::Result<Option<Arc<Bits>>> {
    state.part(seg.segment_id(), BITS, |st| bits(st, seg, fs, pointed))
}

/// The words that only W of text field `which` of the segment has: the kept list of `Within`, for the count of
/// several pieces too (expand.rs, D712). None: no room.
pub(crate) fn words_of(state: &ReaderState, seg: &SegmentReader, fs: &Fields, which: usize) -> tantivy::Result<Option<Arc<Words>>> {
    state.part(seg.segment_id(), WORDS + which as u8, |st| words_only(st, seg, fs, which))
}

/// `words_of` when the list is made already: a look that makes nothing (D717).
pub(crate) fn words_made(state: &ReaderState, seg: &SegmentReader, which: usize) -> Option<Arc<Words>> {
    state.peek(seg.segment_id(), WORDS + which as u8)
}

pub(crate) fn cols_whole(ask: &Ask, state: &ReaderState, seg: &SegmentReader) -> tantivy::Result<Option<Arc<Cols>>> {
    cols_of(ask, state, seg, &mut crate::prim::Tank::free())
}

/// Gate 5 (expand.rs): `n` bytes more for a lease of `call_lease`. No cell is dropped for them. False: no room.
pub(crate) fn call_grow(state: &ReaderState, ask: &Ask, lease: &mut Lease, n: usize) -> bool {
    let limit = match state.search_budget.load(Relaxed) {
        0 => SEARCH_BUDGET,
        n => n,
    };
    let hook = admission(state, 1);
    admit(&ask.search, limit, n, hook.as_deref(), || state.grow(lease, n)) == Admit::Yes
}

fn words_only(state: &ReaderState, seg: &SegmentReader, fs: &Fields, which: usize) -> tantivy::Result<Option<Words>> {
    let Some(lease) = state.reserve(std::mem::size_of::<Words>()) else { return Ok(None) };
    let mut w = Words { lease, bytes: Vec::new(), ends: Vec::new() };
    let own = seg.inverted_index([fs.input, fs.output][which])?;
    let winv = seg.inverted_index(fs.w[which])?;
    let mut terms = winv.terms().stream()?;
    while terms.advance() {
        let key = terms.key();
        if own.terms().get(key)?.is_some() {
            continue;
        }
        if !room(state, &mut w.lease, &mut w.bytes, key.len()) || !room(state, &mut w.lease, &mut w.ends, 1) {
            return Ok(None);
        }
        w.bytes.extend_from_slice(key);
        w.ends.push(w.bytes.len() as u32);
    }
    Ok(Some(w))
}

/// What the fast search does with one part of a text condition (`Store::build`).
#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Word,
    Phrase,
    /// `contains` (true) or `prefix` of one word.
    Within(bool),
}

/// One part of a text condition, for the fast search. Its input and its output search share it, and its cells.
pub(crate) struct Part {
    pub(crate) kind: Kind,
    /// (offset from the first position, word): each word at each place is a requirement of its own (two words at
    /// one position, the forms of a word after a JSON escape, are two).
    pub(crate) words: Vec<(u32, String)>,
    /// The different words, and for each of `words` its place here.
    pub(crate) uniq: Vec<String>,
    pub(crate) of: Vec<usize>,
    /// Positions from the first word to the last.
    len: u32,
    /// Some offset `d` of the phrase has no word in `d - 8 .. d + 8` (64 or fewer words too long to index in a row
    /// around it): no window of a stitch says anything about such a phrase (`over_a_stitch`).
    holes: bool,
    /// The cells of B: the matches in the segments Y, by segment and text field, for the searches of both text
    /// fields. Kept while the query lives; their bytes count in the search budget of the call (6.7 point 3, D191).
    cells: Cells,
    /// The segments of the search that own pieces, for B: asked once for this part (`FastWeight::owners`), by one
    /// worker (`asking`) while the others wait for its list.
    owners: OnceLock<Arc<Owners>>,
    asking: Mutex<()>,
    /// `Within`: the automaton of the pattern of `contains.rs`, built ONCE for the query (D711): today's query of
    /// each text field and the fast search of each use this one. None: the pattern cannot be built (the query is
    /// refused where today's query is made).
    pub(crate) pattern: Option<Arc<Regex>>,
    /// The call: its budgets, its fuel, and the columns of the pieces of each segment, opened once for the call (an
    /// open reads the headers of the blocks of a column: D opened the same columns once for each owner and the search
    /// was mostly that).
    pub(crate) ask: Arc<Ask>,
}

/// The 7 numeric columns of the pieces of a segment, kept in the reader state (D195; `cols_of`). The string column
/// `trace_id` is not kept: its dictionary has no estimate the source proves (D196); it is opened for a query that
/// needs it.
pub(crate) struct Cols {
    /// None: opened for one query only (a layout the preflight declined).
    lease: Option<Lease>,
    estimate: usize,
    pub(crate) p: [Column<u64>; 2],
    pub(crate) o: [Column<u64>; 2],
    pub(crate) r: [Column<u64>; 2],
    pub(crate) time: Column<i64>,
}

impl Measure for Cols {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("columns", self.lease.as_ref().map_or(0, |l| l.bytes), self.estimate)
    }
}

impl Part {
    /// `words`: (position, word) of the plain analyzer, not empty. None: the fast search has no way for it (a
    /// `contains` or `prefix` of several words: gate 5), and the scan answers.
    pub(crate) fn new(words: &[(usize, String)], inside: Option<bool>, ask: Arc<Ask>) -> Option<Part> {
        let first = words[0].0;
        let kind = match (inside, words.len()) {
            (Some(contains), 1) => Kind::Within(contains),
            (Some(_), _) => return None,
            (None, 1) => Kind::Word,
            (None, _) => Kind::Phrase,
        };
        let words: Vec<(u32, String)> = words.iter().map(|(p, w)| ((p - first) as u32, w.clone())).collect();
        let mut uniq: Vec<String> = Vec::new();
        let of = words
            .iter()
            .map(|(_, w)| match uniq.iter().position(|u| u == w) {
                Some(i) => i,
                None => {
                    uniq.push(w.clone());
                    uniq.len() - 1
                }
            })
            .collect();
        let len = words.iter().map(|w| w.0).max().unwrap_or(0) + 1;
        let cells = Cells { map: Mutex::default(), made: Condvar::new(), bytes: ask.search.clone() };
        let holes = (1..len as i64).any(|d| !words.iter().any(|w| (w.0 as i64) >= d - 8 && (w.0 as i64) < d + 8));
        let pattern = match kind {
            Kind::Within(contains) => crate::contains::automaton(&crate::contains::pattern(&words[0].1, contains, true)).ok().map(Arc::new),
            _ => None,
        };
        Some(Part { kind, words, uniq, of, len, holes, cells, owners: OnceLock::new(), asking: Mutex::new(()), pattern, ask })
    }

    fn kind_index(&self) -> usize {
        match self.kind {
            Kind::Word => 0,
            Kind::Phrase => 1,
            Kind::Within(_) => 2,
        }
    }
}

/// A segment Y that owns pieces, for B of a phrase: its place in the searcher and the numbers `[first, end)` that its
/// spans own. For each text field of Y, what its cell can give: `TO_ASK` (not looked at yet), `SOME` (a match lies in an
/// own piece) or `NONE` (no span owns a piece in the field, or no match lies in one: B has nothing to ask it).
struct Owner {
    ord: u32,
    own: (u64, u64),
    ranges: [AtomicU8; 2],
}

/// The owners of a call, with the bytes that the list reserved in the search budget of the call.
struct Owners {
    list: Vec<Owner>,
    lease: Lease,
}

impl Measure for Owners {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("owners", self.lease.bytes, self.list.capacity() * size_of::<Owner>())
    }
}

const TO_ASK: u8 = 0;
const SOME: u8 = 1;
const NONE: u8 = 2;

/// The fast search of one part on one text field, for one search (one `Weight`).
pub(crate) struct FastWeight {
    part: Arc<Part>,
    which: usize,
    fs: Fields,
    searcher: Searcher,
    state: Arc<crate::store::ScanState>,
    /// `Word`: today's list in the text field OR the list in the words field.
    word: Option<Box<dyn Weight>>,
    /// `Phrase` of 9 positions or fewer: the phrase in the stitches (C).
    stitches: Option<Box<dyn Weight>>,
    /// `Within`: the pattern of `contains.rs`.
    pattern: Option<Arc<Regex>>,
    /// The time range of the filter level of the part (`from <= started_at < to`; scan.rs `Scan::range`): D tests
    /// only the candidates inside it. The other answers (A, B, C) are whole: they cost no test of a span.
    pub(crate) range: (Option<i64>, Option<i64>),
}

/// The cells of one search, with the bytes it holds (6.7 point 3).
struct Cells {
    map: Mutex<CellMap>,
    made: Condvar,
    bytes: Arc<AtomicUsize>,
}

#[derive(Default)]
struct CellMap {
    map: HashMap<(SegmentId, u8), CellSlot>,
    tick: u64,
}

enum CellSlot {
    Making,
    Ready(Arc<Cell>, u64),
}

/// The matches of a phrase in the own texts of the live spans of a segment Y that own pieces: for each, the own
/// pieces `lo ..= hi` that it lies in. Sorted, each once.
struct Cell {
    lease: Lease,
    ranges: Vec<(u64, u64)>,
    /// The live spans of the segment with the phrase in their own text of the field: the answer A of the segment.
    docs: Found,
}

impl Measure for Cell {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("cell", self.lease.bytes, self.ranges.capacity() * 16 + self.docs.bytes())
    }
}

/// The spans of an answer in one segment. A sorted list while they are few, which the answer of most phrases is: a
/// bit set of the whole segment was made, copied and read word by word for each segment and field, 39% of a count
/// that finds 87 spans in 454,445 (F214). One bit for each document of the segment from the moment the list would
/// take as many bytes, or when spans come in no order and the list is not short.
enum Found {
    Few(Vec<DocId>),
    Bits(BitSet),
}

/// A list of this many spans takes one more at any place (the spans of B come in the order of the pieces).
const FEW_ANYWHERE: usize = 64;

impl Found {
    fn contains(&self, d: DocId) -> bool {
        match self {
            Found::Few(v) => v.binary_search(&d).is_ok(),
            Found::Bits(b) => b.contains(d),
        }
    }

    /// The bytes of its container.
    fn bytes(&self) -> usize {
        match self {
            Found::Few(v) => v.capacity() * size_of::<DocId>(),
            Found::Bits(b) => bitset_bytes(b.max_value()),
        }
    }

    /// The list is full, and with more room it takes as many bytes as the bits of the segment.
    fn full(v: &Vec<DocId>, max_doc: u32) -> bool {
        v.len() == v.capacity() && (v.capacity() * 2).max(16) * size_of::<DocId>() >= bitset_bytes(max_doc)
    }

    /// As bits, for a part that adds spans in no order (B, D).
    fn bits(&mut self, max_doc: u32, state: &ReaderState) -> &mut BitSet {
        if let Found::Few(v) = self {
            state.count(PHRASE_BITS, 1);
            let mut b = BitSet::with_max_value(max_doc);
            v.iter().for_each(|d| {
                b.insert(*d);
            });
            *self = Found::Bits(b);
        }
        match self {
            Found::Bits(b) => b,
            Found::Few(_) => unreachable!("made bits above"),
        }
    }

    /// One more span, at any place.
    fn insert(&mut self, d: DocId, max_doc: u32, state: &ReaderState) {
        if let Found::Few(v) = self {
            if let Err(at) = v.binary_search(&d) {
                if !Found::full(v, max_doc) && (at == v.len() || v.len() < FEW_ANYWHERE) {
                    v.insert(at, d);
                    return;
                }
            } else {
                return;
            }
        }
        self.bits(max_doc, state).insert(d);
    }

    /// More spans, sorted, none of them in the answer yet.
    fn merge(&mut self, more: &[DocId], max_doc: u32, state: &ReaderState) {
        if more.is_empty() {
            return;
        }
        match self {
            Found::Few(v) if (v.len() + more.len()) * size_of::<DocId>() < bitset_bytes(max_doc) => {
                // The room is the length that was tested: a list that doubles can take more bytes than the bits.
                v.reserve_exact(more.len());
                v.extend_from_slice(more);
                v.sort_unstable();
            }
            _ => {
                let b = self.bits(max_doc, state);
                more.iter().for_each(|d| {
                    b.insert(*d);
                });
            }
        }
    }

    /// A copy of the answer A of a cell, to add the other parts to: the cell stays for B of the other segments.
    fn copy(&self, state: &ReaderState) -> Found {
        match self {
            Found::Few(v) => Found::Few(v.clone()),
            Found::Bits(b) => {
                state.count(PHRASE_BITS, 1);
                Found::Bits(b.clone())
            }
        }
    }

    fn scorer(self, boost: tantivy::Score) -> Box<dyn Scorer> {
        match self {
            // Also for no span, and never Tantivy's `EmptyScorer` (D718): Tantivy takes that one out of the OR of the
            // two text fields, and the scorer of the other field then stands alone. Tantivy's own phrase scorer names
            // a lower bound where a union names the next match, so an AND went on to a later condition and gave its
            // refusal where pieces off answers (`an_empty_phrase_answer_reaches_no_later_condition`).
            Found::Few(docs) => Box::new(tantivy::query::ConstScorer::new(FewDocs { docs, at: 0 }, boost)),
            Found::Bits(b) => docs(b, boost),
        }
    }
}

/// The spans of a sorted list, as a scorer walks them.
struct FewDocs {
    docs: Vec<DocId>,
    at: usize,
}

impl DocSet for FewDocs {
    fn advance(&mut self) -> DocId {
        self.at = (self.at + 1).min(self.docs.len());
        self.doc()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        self.at += self.docs[self.at..].partition_point(|d| *d < target);
        self.doc()
    }

    fn doc(&self) -> DocId {
        self.docs.get(self.at).copied().unwrap_or(TERMINATED)
    }

    fn size_hint(&self) -> u32 {
        self.docs.len() as u32
    }
}

/// The bytes of a bit set for documents up to `max` (Tantivy: one `u64` for 64 of them).
fn bitset_bytes(max: u32) -> usize {
    (max as usize).div_ceil(64) * 8
}

impl FastWeight {
    pub(crate) fn new(part: Arc<Part>, which: usize, fs: Fields, searcher: Searcher, state: Arc<crate::store::ScanState>) -> tantivy::Result<FastWeight> {
        state.reader.prune(&searcher);
        let field = [fs.input, fs.output][which];
        let scoring = EnableScoring::disabled_from_searcher(&searcher);
        let term = |f: Field, w: &str| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(f, w), IndexRecordOption::Basic)) };
        let (mut word, mut stitches, mut pattern) = (None, None, None);
        match part.kind {
            Kind::Word => word = Some(BooleanQuery::union(vec![term(field, &part.words[0].1), term(fs.w[which], &part.words[0].1)]).weight(scoring)?),
            Kind::Phrase if part.len <= STITCH_PHRASE => {
                let terms = part.words.iter().map(|(o, w)| (*o as usize, Term::from_field_text(fs.x[which], w))).collect();
                stitches = Some(PhraseQuery::new_with_offset(terms).weight(scoring)?);
            }
            Kind::Phrase => {}
            // The automaton of the part; with none (not reached: the query was refused), the error of its build.
            Kind::Within(contains) => {
                pattern = Some(match &part.pattern {
                    Some(p) => p.clone(),
                    None => Arc::new(crate::contains::automaton(&crate::contains::pattern(&part.words[0].1, contains, true))?),
                })
            }
        }
        Ok(FastWeight { part, which, fs, searcher, state, word, stitches, pattern, range: (None, None) })
    }

    fn reader(&self) -> &ReaderState {
        &self.state.reader
    }

    /// The fast search of a part with no weights of its own: for `holds` of the direct path (narrow.rs).
    pub(crate) fn bare(part: Arc<Part>, fs: Fields, searcher: Searcher, state: Arc<crate::store::ScanState>) -> FastWeight {
        FastWeight { part, which: 0, fs, searcher, state, word: None, stitches: None, pattern: None, range: (None, None) }
    }

    /// A lease in the direct budget of the call (gate 4b, D191).
    pub(crate) fn direct_lease(&self) -> Lease {
        Lease { bytes: 0, used: self.reader().used.clone(), search: Some(self.part.ask.direct.clone()) }
    }

    /// Room for `more` entries in `v`, reserved in the budget of the meter and paid (GROW).
    pub(crate) fn room<T>(&self, m: &mut Meter, v: &mut Vec<T>, more: usize) -> bool {
        room_in(self, m, v, more)
    }

    /// `n` bytes more in the budget of the meter (a cursor, the bytes of a text).
    pub(crate) fn grow(&self, m: &mut Meter, n: usize) -> bool {
        grow_meter(self, m, n)
    }

    /// The reservation of one cursor (`CURSOR_BYTES`) before it is opened.
    pub(crate) fn grow_cursor(&self, m: &mut Meter) -> bool {
        grow_meter_as(self, m, CURSOR_BYTES, crate::prim::Prim::RoomCursor)
    }

    /// Room for one more entry of `entry` bytes in a map of `len` entries and room for `cap`: when it is full its
    /// table grows; the new table is reserved before, and its moves paid (GROW).
    pub(crate) fn map_entry(&self, m: &mut Meter, len: usize, cap: usize, entry: usize) -> bool {
        len < cap || (grow_meter(self, m, table(2 * cap + 4, entry)) && m.pay(crate::prim::Prim::Grow, crate::prim::grow(2 * cap + 4)))
    }

    /// The columns of the pieces of a segment for the direct path: a COLUMN OPEN paid for each the first time in the
    /// call. Ok(None): no fuel.
    pub(crate) fn cols_metered(&self, seg: &SegmentReader, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<Arc<Cols>>> {
        cols_of(&self.part.ask, self.reader(), seg, tank)
    }

    /// The kept column of trace ids of a segment for the direct path (D302): its look-up, open and the walk of its
    /// dictionary's blocks paid from `tank` the first time in the reader state (the walk by the blocks its index
    /// counts). Ok(None): no fuel or no room (the direct path stops; nothing is made after the stop: D190's bound), or
    /// `declined` (a layout the preflight does not know: the caller opens the column for its call only).
    pub(crate) fn ids_metered(&self, seg: &SegmentReader, tank: &mut crate::prim::Tank, declined: &mut bool) -> tantivy::Result<Option<Arc<TraceIds>>> {
        ids_of(&self.part.ask, self.reader(), seg, tank, declined)
    }

    /// The kept column of trace ids of a segment when the call or the reader state HAS it: a look that makes
    /// nothing (the whole answer, which makes no kept column: D190's bound).
    pub(crate) fn ids_kept(&self, seg: &SegmentReader) -> Option<Arc<TraceIds>> {
        let id = seg.segment_id();
        let pinned = lock(&self.part.ask.ids).get(&id).cloned();
        pinned.or_else(|| self.reader().peek::<TraceIds>(id, IDS))
    }

    /// The store's reads allocate (`ReaderState::owned_reads`): a column opened for a call holds a copy of its bytes.
    pub(crate) fn owned_reads(&self) -> bool {
        self.reader().owned_reads.load(Relaxed)
    }

    /// The answer of segment X, which has a recipe in the field. None: a part or a cell did not fit, and the scan
    /// answers X (the worker has let go of every part that only it held: they were held here).
    pub(crate) fn answer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Option<Box<dyn Scorer>>> {
        let kind = self.part.kind_index();
        crate::store::testing::IN_FAST.with(|c| c.set(true));
        let out = match self.part.kind {
            Kind::Word => self.word_scorer(seg, boost),
            Kind::Within(_) => self.within(seg).map(|d| d.map(|d| docs(d, boost))),
            Kind::Phrase => self.phrase(seg).map(|d| d.map(|d| d.scorer(boost))),
        };
        crate::store::testing::IN_FAST.with(|c| c.set(false));
        let out = out?;
        self.reader().count(if out.is_some() { FAST_WORD + kind } else { FALLBACK + kind }, 1);
        Ok(out)
    }

    /// `Word`: the list in the text field, with the list in the words field when the segment has one. Like every
    /// kind it needs the first part of the segment: with no room for it, the scan answers.
    fn word_scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Option<Box<dyn Scorer>>> {
        let Some(info) = self.info(seg)? else { return Ok(None) };
        // The two lists never share a span (I2): when their lengths sum to the documents of the segment, every
        // span has the word, and nothing is read (as Tantivy's own list of a word in every document).
        let w = &self.part.words[0].1;
        let mut n = 0;
        for field in [[self.fs.input, self.fs.output][self.which], self.fs.w[self.which]] {
            n += seg.inverted_index(field)?.get_term_info(&Term::from_field_text(field, w))?.map_or(0, |t| t.doc_freq);
        }
        let out: Box<dyn Scorer> = match n == seg.max_doc() {
            true => Box::new(tantivy::query::AllScorer::new(seg.max_doc())),
            false => self.word.as_ref().expect("a word has its weight").scorer(seg, boost)?,
        };
        self.hold();
        drop(info);
        Ok(Some(out))
    }

    /// The kept columns of a segment for the whole answer (free work). Ok(None): no room: the scan answers the target.
    fn cols(&self, seg: &SegmentReader) -> tantivy::Result<Option<Arc<Cols>>> {
        cols_of(&self.part.ask, self.reader(), seg, &mut crate::prim::Tank::free())
    }

    fn info(&self, seg: &SegmentReader) -> tantivy::Result<Option<Arc<SegInfo>>> {
        info_of(self.reader(), &self.part.ask, seg, &self.fs)
    }

    fn hold(&self) {
        hold(self.reader());
    }

    /// The segments of the search that own pieces, with the numbers they own: asked ONCE for this phrase of the call
    /// (the list is the part's: an OR of two phrases has two), for B of every segment and both text fields. Before, B
    /// of each segment and field asked every segment of the search (a lock and a look-up in the reader state for
    /// each): 4,900 times for one count over 70 segments (F214). None: no room (the next one asks again).
    fn owners(&self) -> tantivy::Result<Option<&[Owner]>> {
        if let Some(o) = self.part.owners.get() {
            return Ok(Some(&o.list));
        }
        // One worker asks; the others wait here and take its list (a worker that found no room leaves none, and
        // the next one asks again).
        let _one = lock(&self.part.asking);
        if let Some(o) = self.part.owners.get() {
            return Ok(Some(&o.list));
        }
        let (mut list, mut lease) = (Vec::new(), self.search_lease());
        for (ord, yseg) in (0..).zip(self.searcher.segment_readers()) {
            let Some(yinfo) = self.info(yseg)? else { return Ok(None) };
            self.reader().count(OWNERS_ASKED, 1);
            let Some(own) = yinfo.own else { continue };
            if !room_search(self, &mut lease, &mut list, 1) {
                return Ok(None);
            }
            list.push(Owner { ord, own, ranges: [AtomicU8::new(TO_ASK), AtomicU8::new(TO_ASK)] });
        }
        // Under `asking`: this is the one list of the call.
        let owners = self.part.owners.get_or_init(|| Arc::new(Owners { list, lease }));
        self.reader().register(Arc::downgrade(owners) as Weak<dyn Measure>);
        Ok(Some(&owners.list))
    }

    fn within(&self, seg: &SegmentReader) -> tantivy::Result<Option<BitSet>> {
        let Some(info) = self.info(seg)? else { return Ok(None) };
        let regex: &Regex = self.pattern.as_deref().expect("a pattern");
        let (field, wfield) = ([self.fs.input, self.fs.output][self.which], self.fs.w[self.which]);
        let (inv, winv) = (seg.inverted_index(field)?, seg.inverted_index(wfield)?);
        let has_w = info.has_w[self.which];
        let mut out = BitSet::with_max_value(seg.max_doc());
        // One reader of blocks for each word list: the list of the text field has frequencies, the list of W has
        // none, and a reader made for one misreads the other (Tantivy keeps the options of its list).
        let (mut block, mut wblock) = (None, None);
        let mut stream = inv.terms().search(regex).into_stream()?;
        while stream.advance() {
            put(&inv, stream.value(), &mut block, &mut out)?;
            if has_w {
                if let Some(info) = winv.terms().get(stream.key())? {
                    put(&winv, &info, &mut wblock, &mut out)?;
                }
            }
        }
        let mut words = None;
        if has_w {
            let Some(w) = self.reader().part(seg.segment_id(), WORDS + self.which as u8, |st| words_only(st, seg, &self.fs, self.which))? else { return Ok(None) };
            // The list is in the order of the bytes: a `prefix` tests only the words that start with its word.
            let start: &[u8] = match self.part.kind {
                Kind::Within(false) => self.part.words[0].1.as_bytes(),
                _ => b"",
            };
            for word in w.from(start).take_while(|x| x.starts_with(start)) {
                if accepts(regex, word) {
                    if let Some(info) = winv.terms().get(word)? {
                        put(&winv, &info, &mut wblock, &mut out)?;
                    }
                }
            }
            words = Some(w);
        }
        self.hold();
        drop((info, words));
        Ok(Some(out))
    }

    fn phrase(&self, seg: &SegmentReader) -> tantivy::Result<Option<Found>> {
        let Some(info) = self.info(seg)? else { return Ok(None) };
        let alive = |d: DocId| !seg.is_deleted(d);
        // A: the matches in the own text of this field, from the cell of this segment and field: one match pass for
        // each segment and field in a search, for A here and for B of every segment.
        let Some(own) = self.cell(seg, self.which)? else { return Ok(None) };
        let (max_doc, state) = (seg.max_doc(), self.reader());
        let mut found = own.docs.copy(state);
        drop(own);
        // C: the stitches (9 positions or fewer). Its spans come in their order: they go into the answer together.
        if let Some(w) = self.stitches.as_ref().filter(|_| info.has_x[self.which]) {
            let mut c = w.scorer(seg, 1.0)?;
            let mut more = Vec::new();
            while c.doc() != TERMINATED {
                if alive(c.doc()) && !found.contains(c.doc()) {
                    // A list of them never takes more bytes than the bits of the segment.
                    if more.len() == more.capacity() && Found::full(&more, max_doc) {
                        found.merge(&more, max_doc, state);
                        more.clear();
                        found.bits(max_doc, state);
                    }
                    more.push(c.doc());
                    self.reader().count(BY_STITCH, 1);
                }
                c.advance();
            }
            found.merge(&more, max_doc, state);
        }
        let Some(cols) = self.cols(seg)? else { return Ok(None) };
        let (r, p) = (&cols.r[self.which], &cols.p[self.which]);
        // B: the matches of the segments that own the numbers this one points to. A cell is let go after its use:
        // the search keeps it, and can drop it for room (6.7 point 3).
        if let Some(pointed) = info.pointed {
            let Some(bits) = self.reader().part(seg.segment_id(), BITS, |st| bits(st, seg, &self.fs, pointed))? else { return Ok(None) };
            let pieces = seg.inverted_index(self.fs.r_piece)?;
            // The recipe of a span as its packed runs (never one number for each piece: a value holds up to 256),
            // reserved in the budget of the search before it is read.
            let (mut recipe, mut lease) = (Vec::new(), self.search_lease());
            // One reader of blocks for every list of `r_piece` of this segment (as `put`): a list was opened whole
            // for each range.
            let mut block: Option<BlockSegmentPostings> = None;
            let Some(owners) = self.owners()? else { return Ok(None) };
            for owner in owners {
                if owner.own.0 > pointed.1 || owner.own.1 <= pointed.0 {
                    continue;
                }
                let yseg = self.searcher.segment_reader(owner.ord);
                for ywhich in 0..2 {
                    match owner.ranges[ywhich].load(Relaxed) {
                        NONE => continue,
                        SOME => {}
                        _ => {
                            // A field of Y in which no span owns a piece has no match for B.
                            let Some(ycols) = self.cols(yseg)? else { return Ok(None) };
                            if ycols.p[ywhich].values.num_vals() == 0 {
                                owner.ranges[ywhich].store(NONE, Relaxed);
                                continue;
                            }
                        }
                    }
                    let Some(cell) = self.cell(yseg, ywhich)? else { return Ok(None) };
                    // The ranges of a cell are the same each time it is made: a cell with none is not asked again
                    // (a look-up with a lock for each segment X, for nothing).
                    owner.ranges[ywhich].store(if cell.ranges.is_empty() { NONE } else { SOME }, Relaxed);
                    for &(lo, hi) in &cell.ranges {
                        if lo < pointed.0 || lo > pointed.1 || !bits.has(lo) {
                            continue;
                        }
                        let Some(list) = pieces.get_term_info(&Term::from_field_u64(self.fs.r_piece, lo))? else { continue };
                        self.reader().count(LISTS_BACK, 1);
                        let list = match &mut block {
                            Some(b) => {
                                pieces.reset_block_postings_from_terminfo(&list, b)?;
                                b
                            }
                            None => block.insert(pieces.read_block_postings_from_terminfo(&list, IndexRecordOption::Basic)?),
                        };
                        while !list.docs().is_empty() {
                            for &d in list.docs() {
                                if alive(d) && !found.contains(d) {
                                    recipe.clear();
                                    if !room_search(self, &mut lease, &mut recipe, r.index.value_row_ids(d).len()) {
                                        return Ok(None);
                                    }
                                    recipe.extend(r.values_for_doc(d));
                                    if names(&recipe, lo, hi) {
                                        found.insert(d, max_doc, state);
                                    }
                                }
                            }
                            list.advance();
                        }
                    }
                }
            }
        }
        // D: 10 positions or more.
        let mut work = None;
        if self.part.len > STITCH_PHRASE {
            let Some(w) = self.long(seg, &info, &r, &p, found.bits(max_doc, state))? else { return Ok(None) };
            work = Some(w);
        }
        self.hold();
        drop((info, work));
        Ok(Some(found))
    }

    /// The cell of text field `which` of segment `yseg`, made when first asked for. None: it did not fit.
    fn cell(&self, yseg: &SegmentReader, which: usize) -> tantivy::Result<Option<Arc<Cell>>> {
        let y = (yseg.segment_id(), which as u8);
        let cells = &self.part.cells;
        let mut m = lock(&cells.map);
        loop {
            m.tick += 1;
            let tick = m.tick;
            let wait = match m.map.get_mut(&y) {
                Some(CellSlot::Ready(c, t)) => {
                    *t = tick;
                    return Ok(Some(c.clone()));
                }
                Some(CellSlot::Making) => true,
                None => false,
            };
            if !wait {
                break;
            }
            m = cells.made.wait(m).unwrap_or_else(|e| e.into_inner());
        }
        m.map.insert(y, CellSlot::Making);
        drop(m);
        let made = self.make_cell(yseg, which);
        let mut m = lock(&cells.map);
        let out = match made {
            Ok(Some(c)) => {
                let c = Arc::new(c);
                m.tick += 1;
                let tick = m.tick;
                m.map.insert(y, CellSlot::Ready(c.clone(), tick));
                self.reader().count(CELLS, 1);
                Ok(Some(c))
            }
            other => {
                m.map.remove(&y);
                other.map(|_| None)
            }
        };
        drop(m);
        cells.made.notify_all();
        if let Ok(Some(c)) = &out {
            self.reader().register(Arc::downgrade(c) as Weak<dyn Measure>);
        }
        out
    }

    /// A lease in the budget of the store and of this search: the cells used longest ago that no worker holds go
    /// first when the search is over its limit. None: no room.
    fn search_lease(&self) -> Lease {
        Lease { bytes: 0, used: self.reader().used.clone(), search: Some(self.part.cells.bytes.clone()) }
    }

    fn search_grow(&self, lease: &mut Lease, n: usize) -> bool {
        let limit = match self.reader().search_budget.load(Relaxed) {
            0 => SEARCH_BUDGET,
            n => n,
        };
        let cells = &self.part.cells;
        let hook = admission(self.reader(), 1);
        loop {
            match admit(&cells.bytes, limit, n, hook.as_deref(), || self.reader().grow(lease, n)) {
                Admit::Yes => return true,
                Admit::NoRoom => return false,
                Admit::Over => {}
            }
            // Over the limit of the call: the oldest cell of this part that no worker holds goes, then again.
            let mut m = lock(&cells.map);
            let victim = m.map.iter().filter_map(|(k, s)| match s {
                CellSlot::Ready(c, t) if Arc::strong_count(c) == 1 => Some((*t, *k)),
                _ => None,
            });
            let Some((_, y)) = victim.min_by_key(|v| v.0) else { return false };
            m.map.remove(&y);
            self.reader().count(CELLS_DROPPED, 1);
        }
    }

    /// The matches of the phrase in the own text of field `which` of the live spans of `yseg`: the spans (A of that
    /// segment) and, for the spans that own pieces of the field, the own pieces each match lies in (for B).
    fn make_cell(&self, yseg: &SegmentReader, which: usize) -> tantivy::Result<Option<Cell>> {
        // The spans of A as a list that grows (each step reserved before), as bits when the list is as large.
        let max_doc = yseg.max_doc();
        let mut cell = Cell { lease: self.search_lease(), ranges: Vec::new(), docs: Found::Few(Vec::new()) };
        let Some(cols) = self.cols(yseg)? else { return Ok(None) };
        let last = self.part.len - 1;
        let (p, o) = (&cols.p[which], &cols.o[which]);
        let pieces = p.values.num_vals() > 0;
        // The own runs of a span (packed, reserved) and the ends of its own pieces.
        let (mut own, mut ends): (Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new());
        let mut fits = true;
        // The matcher's own buffers, in the search budget of the call until the cell is made: first its list and
        // its places for each different word, made before the first look-up (the probe of the gate 4c review:
        // 5,592,000 bytes for a phrase of 3,000 absent words, with no reservation).
        let mut tmp = self.search_lease();
        let lists = self.part.uniq.len().checked_mul(size_of::<SegmentPostings>() + size_of::<Vec<u32>>());
        if !lists.is_some_and(|b| self.search_grow(&mut tmp, b)) {
            return Ok(None);
        }
        let room = &mut |v: &mut Vec<u32>, more: usize| room_search(self, &mut tmp, v, more);
        let all = matches_in(yseg, [self.fs.input, self.fs.output][which], &self.part, |d| !yseg.is_deleted(d), room, |d, starts| {
            // The spans come in their order.
            match &mut cell.docs {
                Found::Few(v) if Found::full(v, max_doc) => {
                    if !self.search_grow(&mut cell.lease, bitset_bytes(max_doc)) {
                        fits = false;
                        return false;
                    }
                    cell.docs.bits(max_doc, self.reader()).insert(d);
                }
                Found::Few(v) => {
                    if !room_search(self, &mut cell.lease, v, 1) {
                        fits = false;
                        return false;
                    }
                    v.push(d);
                }
                Found::Bits(b) => {
                    b.insert(d);
                }
            }
            if !pieces || !p.index.has_value(d) {
                return true;
            }
            own.clear();
            ends.clear();
            if !room_search(self, &mut cell.lease, &mut own, p.index.value_row_ids(d).len()) || !room_search(self, &mut cell.lease, &mut ends, o.index.value_row_ids(d).len()) {
                fits = false;
                return false;
            }
            own.extend(p.values_for_doc(d));
            ends.extend(o.values_for_doc(d));
            let pieces = own.iter().map(|v| cut::run_of(*v).end - cut::run_of(*v).start).sum::<u64>() as usize;
            for &s in starts {
                let piece = |x: u32| ends.partition_point(|e| (*e >> 1) <= x as u64);
                let (j0, j1) = (piece(s), piece(s + last));
                if j1 >= pieces || ends[j0..j1].iter().any(|e| e & 1 == 1) {
                    continue; // not reached: the guard of `Store::build` keeps a phrase off a gap
                }
                if !room_search(self, &mut cell.lease, &mut cell.ranges, 1) {
                    fits = false;
                    return false;
                }
                cell.ranges.push((nth(&own, j0), nth(&own, j1)));
            }
            true
        })?;
        drop(tmp);
        if !fits || !all {
            return Ok(None);
        }
        cell.ranges.sort_unstable();
        cell.ranges.dedup();
        Ok(Some(cell))
    }

    /// D: the spans of X with a pointer in the field that are no answer yet and have every word of the phrase in
    /// their own text or in W, each tested against its recipe. None: the work did not fit.
    fn long(&self, seg: &SegmentReader, info: &SegInfo, r: &Column<u64>, p: &Column<u64>, found: &mut BitSet) -> tantivy::Result<Option<Arc<Mutex<DWork>>>> {
        let which = self.which;
        let field = [self.fs.input, self.fs.output][which];
        let (inv, winv) = (seg.inverted_index(field)?, seg.inverted_index(self.fs.w[which])?);
        let wfield = self.fs.w[which];
        // The lists of each word: in the own text, and in W (a pointer text whose W is empty is still a candidate:
        // by its own words). Their sizes first; a list is opened only while candidates are left.
        let lists_of = |word: &str| -> tantivy::Result<[Option<TermInfo>; 2]> {
            Ok([inv.get_term_info(&Term::from_field_text(field, word))?, if info.has_w[which] { winv.get_term_info(&Term::from_field_text(wfield, word))? } else { None }])
        };
        // The tables of each different word (its lists' infos, its count, its place in the order) and the two lists
        // of one word open at a time, reserved before they are made (as the matcher's lists).
        let mut tmp = self.search_lease();
        let n = self.part.uniq.len();
        let tables = n.checked_mul(size_of::<[Option<TermInfo>; 2]>() + size_of::<u32>() + size_of::<usize>()).and_then(|b| b.checked_add(2 * size_of::<SegmentPostings>()));
        if !tables.is_some_and(|b| self.search_grow(&mut tmp, b)) {
            return Ok(None);
        }
        // Made with the capacity reserved above: a `collect` of results does not know its length, and grows past it.
        let mut infos: Vec<[Option<TermInfo>; 2]> = Vec::with_capacity(n);
        for w in &self.part.uniq {
            infos.push(lists_of(w)?);
        }
        let freq: Vec<u32> = infos.iter().map(|i| i.iter().flatten().map(|t| t.doc_freq).sum()).collect();
        let open = |u: usize| -> tantivy::Result<Vec<SegmentPostings>> {
            let mut out = Vec::with_capacity(2);
            for (inv, info) in [&inv, &winv].into_iter().zip(&infos[u]) {
                if let Some(info) = info {
                    out.push(inv.read_postings_from_terminfo(info, IndexRecordOption::Basic)?);
                }
            }
            Ok(out)
        };
        // The candidates: the spans of the rarest word (in either list) with a pointer in the field, that are no
        // answer yet; then each other word, by a seek in its lists.
        let mut order: Vec<usize> = (0..infos.len()).collect();
        order.sort_by_key(|u| (freq[*u], *u));
        // The candidates and the places of the stitches: reserved before they grow, in the search budget of the call
        // until the work of D is made (B1 of the review of 2026-12-03).
        let mut cands: Vec<DocId> = Vec::new();
        if !room_search(self, &mut tmp, &mut cands, freq[order[0]] as usize) {
            return Ok(None);
        }
        for mut l in open(order[0])? {
            while l.doc() != TERMINATED {
                cands.push(l.doc());
                l.advance();
            }
        }
        cands.sort_unstable();
        cands.dedup();
        // A span outside the time range of the level is no answer of the level (every span has a start): it is no
        // candidate (D455: on real agent runs D tested 1,470 spans of a phrase for 8 in the hour asked for).
        let Some(cols) = self.cols(seg)? else { return Ok(None) };
        let (from, to) = self.range;
        let inside = |d: DocId| self.range == (None, None) || cols.time.first(d).is_some_and(|v| from.is_none_or(|a| v >= a) && to.is_none_or(|b| v < b));
        cands.retain(|d| !found.contains(*d) && !seg.is_deleted(*d) && inside(*d) && r.values_for_doc(*d).next().is_some() && !r.values_for_doc(*d).eq(p.values_for_doc(*d)));
        for &u in &order[1..] {
            if cands.is_empty() {
                break;
            }
            let mut lists = open(u)?;
            cands.retain(|d| lists.iter_mut().any(|l| (if l.doc() < *d { l.seek(*d) } else { l.doc() }) == *d));
        }
        // A match that A and B do not find goes over a seam of the span, and the span has the stitch of that seam:
        // the words of the phrase around the seam are in its stitches, in one slot. A candidate with no such window
        // of the phrase in its stitches has no answer of D (the test below would read its owners for nothing).
        if !cands.is_empty() {
            let xinv = seg.inverted_index(self.fs.x[which])?;
            // A list of the stitches and its places for each different word, reserved before they are made.
            let x = n.checked_mul(size_of::<Option<SegmentPostings>>() + size_of::<Vec<u32>>());
            if !x.is_some_and(|b| self.search_grow(&mut tmp, b)) {
                return Ok(None);
            }
            let mut lists = Vec::with_capacity(self.part.uniq.len());
            for word in &self.part.uniq {
                lists.push(xinv.read_postings(&Term::from_field_text(self.fs.x[which], word), IndexRecordOption::WithFreqsAndPositions)?);
            }
            let mut places: Vec<Vec<u32>> = vec![Vec::new(); lists.len()];
            let mut fits = true;
            cands.retain(|d| {
                if !fits {
                    return false;
                }
                for (l, out) in lists.iter_mut().zip(places.iter_mut()) {
                    out.clear();
                    if let Some(l) = l {
                        if l.doc() < *d {
                            l.seek(*d);
                        }
                        if l.doc() == *d {
                            if !room_search(self, &mut tmp, out, l.term_freq() as usize) {
                                fits = false;
                                return false;
                            }
                            l.positions(out);
                        }
                    }
                }
                over_a_stitch(&self.part, &places)
            });
            if !fits {
                return Ok(None);
            }
        }
        let work = Arc::new(Mutex::new(DWork::new(Meter::free(self.search_lease()))));
        if cands.is_empty() {
            return Ok(Some(work));
        }
        self.reader().register(Arc::downgrade(&work) as Weak<dyn Measure>);
        // The anchor: a word of the phrase with few spans in this segment.
        let anchor = (0..self.part.words.len()).min_by_key(|i| (freq[self.part.of[*i]], *i)).expect("a phrase has words");
        let mut w = lock(&work);
        // The id of the trace of each candidate, read once for each trace (`narrow::Ids`, as the direct path reads
        // them): from the kept column of trace ids when the call or the reader state has it, else from a column
        // opened for this query (the whole answer makes no kept column: D190's bound). All of it is reserved in the
        // search budget of the call before it is made: the open by its preflight, the block that a decode
        // decompresses into with its zstd context, each id and its place in the map (gate 6 integration: before,
        // none of it was reserved). No room: the scan answers the segment. The ids live for this segment only, so
        // they have a lease of their own, given back with them (the work's lease lives as long as the call).
        let mut held = Meter::free(self.search_lease());
        let (mut ids, mut recipe): (crate::narrow::Ids, Vec<u64>) = (crate::narrow::Ids::whole(), Vec::new());
        for d in cands {
            let id = match ids.of(self, seg, d, &mut held)? {
                Ok("") => continue,
                Ok(id) => id,
                Err(_) => return Ok(None),
            };
            let hour = cols.time.first(d).unwrap_or_default().div_euclid(HOUR_MS);
            // What the work keeps is for one trace hour (its owners, their places), and the candidates of one trace
            // lie together: past `WORK_KEEP`, at the first candidate of another trace hour, it starts again and its
            // bytes go back (D454: on real agent runs with a candidate in each of many traces the works of the
            // workers of one count used up the search budget of the call, and the scan answered). Never inside one
            // trace hour: its candidates need the same owners (a trace of thousands of spans made them again for each).
            // The cursors stay (one for each segment, field and word: the query bounds them, not the traces).
            if w.meter.lease.bytes - w.cursor_bytes() > WORK_KEEP && (w.key != id || w.hour != hour) {
                w.forget();
                self.reader().count(WORK_AGAIN, 1);
            }
            recipe.clear();
            if !room_in(self, &mut w.meter, &mut recipe, r.index.value_row_ids(d).len()) {
                return Ok(None);
            }
            recipe.extend(r.values_for_doc(d));
            self.reader().count(TESTED, 1);
            match self.holds(&mut w, id, hour, &recipe, anchor)? {
                None => return Ok(None),
                Some(true) => {
                    found.insert(d);
                    self.reader().count(TESTED_YES, 1);
                }
                Some(false) => {}
            }
        }
        drop(w);
        Ok(Some(work))
    }

    /// Does the text of `runs` (the packed recipe of a span of trace `id`, hour `hour`) hold the phrase? The pieces
    /// that hold the anchor word are in the index of the trace hour (made once, from the owners); only around such a
    /// piece of the recipe are the other words looked for, in the owners of the pieces they fall in. A run is never
    /// expanded: its hits are the entries of the index from its first number to its last. Each step is paid before
    /// it runs (RUN, STEP, the binary searches). None: no room, or no fuel.
    pub(crate) fn holds(&self, w: &mut DWork, id: &str, hour: i64, runs: &[u64], anchor: usize) -> tantivy::Result<Option<bool>> {
        use crate::prim::{search, Prim};
        // The key of the trace hour in the work's own buffer, which grows only after its room is reserved (the
        // re-review of 2026-12-03: a copy of the id was made for each call before any reservation); each map keeps
        // its own copy, reserved before it is made.
        if w.key.capacity() < id.len() {
            if !self.work_room(w, id.len() - w.key.capacity()) {
                return Ok(None);
            }
            let more = id.len() - w.key.len();
            w.key.reserve_exact(more);
        }
        w.key.clear();
        w.key.push_str(id);
        w.hour = hour;
        let key = (std::mem::take(&mut w.key), hour);
        if !w.maps.contains_key(&key) {
            let Some(map) = self.owner_map(w, id, hour)? else { return Ok(None) };
            if !self.map_room(w, |w| (w.maps.len(), w.maps.capacity()), size_of::<((String, i64), Arc<Vec<OwnRun>>)>()) || !self.work_room(w, id.len()) {
                return Ok(None);
            }
            w.maps.insert((id.to_string(), hour), Arc::new(map));
        }
        let map = w.maps[&key].clone();
        // The index holds the places of ONE word: its key is the trace hour AND that word (A1 of the review of
        // 2026-12-03: one work serves both text fields, and each field chooses its own anchor).
        let akey = (key.0, key.1, self.part.of[anchor] as u16);
        if !w.anchors.contains_key(&akey) {
            let Some(index) = self.anchor_index(w, &map, self.part.of[anchor])? else { return Ok(None) };
            if !self.map_room(w, |w| (w.anchors.len(), w.anchors.capacity()), size_of::<((String, i64, u16), Arc<Vec<(u64, u32)>>)>()) || !self.work_room(w, id.len()) {
                return Ok(None);
            }
            w.anchors.insert((id.to_string(), hour, akey.2), Arc::new(index));
        }
        let index = w.anchors[&akey].clone();
        w.key = akey.0;
        let o_star = self.part.words[anchor].0 as i64;
        for (ri, v) in runs.iter().enumerate() {
            let run = cut::run_of(*v);
            if !w.meter.pay(Prim::Run, search(index.len())) {
                return Ok(None);
            }
            let from = w.meter.done;
            let mut e = crate::prim::partition_point(&index, &mut w.meter.done, |x| x.0 < run.start);
            w.meter.within(search(index.len()), from);
            while e < index.len() && index[e].0 < run.end {
                if !w.meter.pay(Prim::Run, 1) {
                    return Ok(None);
                }
                w.meter.done += 1;
                let (n, a) = index[e];
                e += 1;
                let at0 = (ri, n - run.start);
                // Every other word, at its place relative to the start of the anchor's piece, in the piece of the
                // recipe where that place falls (the walk goes over whole pieces in the middle, and over the borders
                // of runs).
                let mut all = true;
                for (j, (off, _)) in self.part.words.iter().enumerate() {
                    if j == anchor {
                        continue;
                    }
                    let (mut place, mut rel) = (at0, a as i64 - o_star + *off as i64);
                    let at = loop {
                        let Some((seg, doc, which, s, e)) = self.piece_of(w, &map, number_at(runs, place))? else { return Ok(None) };
                        if rel < 0 {
                            let Some(before) = prev_place(runs, place) else { break None };
                            place = before;
                            let Some((.., s2, e2)) = self.piece_of(w, &map, number_at(runs, place))? else { return Ok(None) };
                            rel += (e2 - s2) as i64;
                        } else if rel >= (e - s) as i64 {
                            rel -= (e - s) as i64;
                            let Some(after) = next_place(runs, place) else { break None };
                            place = after;
                        } else {
                            break Some((seg, doc, which, s + rel as u32));
                        }
                    };
                    let Some((seg, doc, which, x)) = at else {
                        all = false;
                        break;
                    };
                    if self.places(w, seg, doc, which, self.part.of[j])?.is_none() {
                        return Ok(None);
                    }
                    let places2 = &w.places[&(seg, doc, which, self.part.of[j] as u16)];
                    if !w.meter.pay(Prim::Step, search(places2.len())) {
                        return Ok(None);
                    }
                    let from = w.meter.done;
                    let hit = crate::prim::binary_search_by(places2, &mut w.meter.done, |p| p.cmp(&x)).is_ok();
                    w.meter.within(search(places2.len()), from);
                    if !hit {
                        all = false;
                        break;
                    }
                }
                if all {
                    return Ok(Some(true));
                }
            }
        }
        Ok(Some(false))
    }

    /// The owner of piece `n` of a trace hour, its text field and its positions there [start, end). Paid: a binary
    /// search in the map (STEP), and the ends of the owner's own pieces the first time. None: no room, or no fuel.
    fn piece_of(&self, w: &mut DWork, map: &[OwnRun], n: u64) -> tantivy::Result<Option<(u32, DocId, u8, u32, u32)>> {
        if !w.meter.pay(crate::prim::Prim::Step, crate::prim::search(map.len())) {
            return Ok(None);
        }
        let from = w.meter.done;
        let i = crate::prim::partition_point(map, &mut w.meter.done, |run| run.first <= n);
        w.meter.within(crate::prim::search(map.len()), from);
        let Some(run) = i.checked_sub(1).map(|i| map[i]).filter(|run| n < run.first + run.count) else {
            return Err(internal(&format!("piece {n} of a recipe has no live owner in its trace and hour (the store is damaged)")));
        };
        let idx = (run.base as u64 + (n - run.first)) as usize;
        Ok(self.piece_at(w, run, idx)?.map(|(s, e)| (run.seg, run.doc, run.which, s, e)))
    }

    /// For each place of word `u` in an own piece of the trace hour of `map`: (the number of the piece, the place
    /// from the start of the piece), sorted. Made from the owners: one look in a word list for each owner text.
    fn anchor_index(&self, w: &mut DWork, map: &[OwnRun], u: usize) -> tantivy::Result<Option<Vec<(u64, u32)>>> {
        use crate::prim::{search, sort, Prim};
        let mut out: Vec<(u64, u32)> = Vec::new();
        // The runs by owner text, in the order of their pieces (a copy of the map, reserved).
        let mut runs: Vec<OwnRun> = Vec::new();
        if !room_in(self, &mut w.meter, &mut runs, map.len()) || !w.meter.pay(Prim::Sort, sort(map.len())) {
            return Ok(None);
        }
        runs.extend_from_slice(map);
        let from = w.meter.done;
        crate::prim::sort_by_key(&mut runs, &mut w.meter.done, |r| (r.seg, r.doc, r.which, r.base));
        w.meter.within(sort(map.len()), from);
        for text in runs.chunk_by(|a, b| (a.seg, a.doc, a.which) == (b.seg, b.doc, b.which)) {
            let (seg, doc, which) = (text[0].seg, text[0].doc, text[0].which);
            if self.piece_at(w, text[0], text[0].base as usize)?.is_none() || self.places(w, seg, doc, which, u)?.is_none() {
                return Ok(None);
            }
            // Borrowed from the work, not copied: the places and the pieces of the owner, and the meter, are three
            // fields of it.
            let (places, pieces) = (&w.places[&(seg, doc, which, u as u16)], &w.pieces[&(seg, doc, which)]);
            if places.is_empty() {
                continue;
            }
            let charge = places.len() as u64 * (search(pieces.len()) + text.len() as u64);
            if !room_in(self, &mut w.meter, &mut out, places.len()) || !w.meter.pay(Prim::Step, charge) {
                return Ok(None);
            }
            let from = w.meter.done;
            for &q in places {
                // The own piece that holds the place, and its number by the run of the text that has it.
                let j = crate::prim::partition_point(pieces, &mut w.meter.done, |p| p.1 <= q);
                let Some(&(s, _)) = pieces.get(j) else { continue };
                w.meter.done += text.len() as u64;
                let Some(run) = text.iter().find(|r| (r.base as usize..(r.base as u64 + r.count) as usize).contains(&j)) else { continue };
                out.push((run.first + (j - run.base as usize) as u64, q - s));
            }
            w.meter.within(charge, from);
        }
        if !w.meter.pay(Prim::Sort, sort(out.len())) {
            return Ok(None);
        }
        let from = w.meter.done;
        crate::prim::sort_by_key(&mut out, &mut w.meter.done, |x| *x);
        w.meter.within(sort(out.len()), from);
        Ok(Some(out))
    }

    /// `n` bytes more for the work: in the search budget of the call (gate 4's D) or in its direct budget.
    fn work_room(&self, w: &mut DWork, n: usize) -> bool {
        grow_meter(self, &mut w.meter, n)
    }

    /// Room for one more entry in a map of the work: when the map is full its table grows, and the new table is
    /// reserved before (the old one is not given back: what is reserved stays above what is allocated), and its
    /// moves paid (GROW).
    fn map_room(&self, w: &mut DWork, len_cap: impl Fn(&DWork) -> (usize, usize), entry: usize) -> bool {
        let (len, cap) = len_cap(w);
        len < cap || (self.work_room(w, table(2 * cap + 4, entry)) && w.meter.pay(crate::prim::Prim::Grow, crate::prim::grow(2 * cap + 4)))
    }

    /// The own runs of the live spans of a trace that start in an hour (as owners.rs `Texts::map`), from the columns
    /// of the segments whose spans can start in it, each step reserved and paid (COLUMN OPEN, LOOK, WALK, VALUE,
    /// VALUES, SORT). Sorted by the first number.
    fn owner_map(&self, w: &mut DWork, trace: &str, hour: i64) -> tantivy::Result<Option<Vec<OwnRun>>> {
        use crate::prim::{look, sort, values, walk, Prim, VALUE};
        let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));
        let mut runs: Vec<OwnRun> = Vec::new();
        for (i, seg) in self.searcher.segment_readers().iter().enumerate() {
            let Some(cols) = cols_of(&self.part.ask, self.reader(), seg, &mut w.meter.tank)? else { return Ok(None) };
            let time = &cols.time;
            if time.values.num_vals() == 0 || from.is_some_and(|from| time.max_value() < from) || to.is_some_and(|to| time.min_value() >= to) {
                continue;
            }
            let inv = seg.inverted_index(self.fs.trace_id)?;
            if !w.meter.pay(Prim::Look, look(trace.len())) {
                return Ok(None);
            }
            let Some(info) = inv.terms().get(trace.as_bytes())? else { continue };
            // The walk's cursor reserved before it is opened (the re-plant of 2026-12-04: it had no room).
            if !grow_meter_as(self, &mut w.meter, CURSOR_BYTES, Prim::RoomCursor) || !w.meter.pay(Prim::Walk, walk(info.doc_freq)) {
                return Ok(None);
            }
            let p = &cols.p;
            let mut list = crate::prim::opening(|| inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic))?;
            while list.doc() != TERMINATED {
                let doc = list.doc();
                // A dead document is no owner: I1 gives a live one.
                if !seg.is_deleted(doc) {
                    if !w.meter.pay(Prim::Value, VALUE) {
                        return Ok(None);
                    }
                    if time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {
                        for (which, column) in p.iter().enumerate() {
                            if !w.meter.pay(Prim::Offsets, crate::prim::OFFSETS) {
                                return Ok(None);
                            }
                            w.meter.tank.read(crate::prim::READ_OFFSETS);
                            let n = column.index.value_row_ids(doc).len();
                            if !w.meter.pay(Prim::Values, values(n)) || !room_in(self, &mut w.meter, &mut runs, n) {
                                return Ok(None);
                            }
                            let mut base = 0u32;
                            for v in column.values_for_doc(doc) {
                                let r = cut::run_of(v);
                                runs.push(OwnRun { first: r.start, count: r.end - r.start, seg: i as u32, doc, which: which as u8, base });
                                base += (r.end - r.start) as u32;
                            }
                        }
                    }
                }
                list.advance();
            }
        }
        if !w.meter.pay(Prim::Sort, sort(runs.len())) {
            return Ok(None);
        }
        let from = w.meter.done;
        crate::prim::sort_by_key(&mut runs, &mut w.meter.done, |r| r.first);
        w.meter.within(sort(runs.len()), from);
        Ok(Some(runs))
    }

    /// The positions [start, end) in its text field of own piece `idx` of an owner. The ends of its own pieces are
    /// read once (VALUES, paid).
    fn piece_at(&self, w: &mut DWork, run: OwnRun, idx: usize) -> tantivy::Result<Option<(u32, u32)>> {
        let key = (run.seg, run.doc, run.which);
        if !w.pieces.contains_key(&key) {
            let seg = &self.searcher.segment_readers()[run.seg as usize];
            let Some(cols) = cols_of(&self.part.ask, self.reader(), seg, &mut w.meter.tank)? else { return Ok(None) };
            let o = &cols.o[run.which as usize];
            if !w.meter.pay(crate::prim::Prim::Offsets, crate::prim::OFFSETS) {
                return Ok(None);
            }
            w.meter.tank.read(crate::prim::READ_OFFSETS);
            let n = o.index.value_row_ids(run.doc).len();
            if !self.map_room(w, |w| (w.pieces.len(), w.pieces.capacity()), size_of::<((u32, DocId, u8), Vec<(u32, u32)>)>()) || !self.work_room(w, n * 8) || !w.meter.pay(crate::prim::Prim::Values, crate::prim::values(n)) {
                return Ok(None);
            }
            let (mut v, mut start) = (Vec::with_capacity(n), 0u64);
            for e in o.values_for_doc(run.doc) {
                v.push((start as u32, (e >> 1) as u32));
                start = (e >> 1) + if e & 1 == 1 { tokenizer::GAP as u64 } else { 0 };
            }
            w.pieces.insert(key, v);
        }
        Ok(Some(*w.pieces[&key].get(idx).ok_or_else(|| internal("an owner has fewer own pieces than its run says (the store is damaged)"))?))
    }

    /// The positions of word `u` in text field `which` of document `doc` of segment `seg`, read once: a cursor for
    /// each segment, field and word (LOOK and OPEN with the blocks of its positions; a target before the cursor
    /// opens a new one), a SEEK, POSITIONS. Each paid before it runs. None: no room, or no fuel.
    fn places<'w>(&self, w: &'w mut DWork, seg: u32, doc: DocId, which: u8, u: usize) -> tantivy::Result<Option<&'w Vec<u32>>> {
        use crate::prim::{look, Cursor, Prim};
        let key = (seg, doc, which, u as u16);
        if !w.places.contains_key(&key) {
            let reader = &self.searcher.segment_readers()[seg as usize];
            let field = [self.fs.input, self.fs.output][which as usize];
            let ckey = (seg, which, u as u16);
            let reopen = match w.cursors.get(&ckey) {
                None => true,
                Some(None) => false,
                Some(Some(l)) => l.doc() > doc,
            };
            // Gate 4's D (free work) starts an open cursor again from its kept copy (D457): the owners of the next
            // trace are before the cursor, and a new open for each trace and word read the list's blocks again (on
            // real agent runs 47% of the samples of D). The direct path opens again, paid as before.
            let rewound = reopen && !w.meter.tank.metered() && w.cursors.get_mut(&ckey).and_then(Option::as_mut).is_some_and(Cursor::rewind);
            if rewound {
                self.reader().count(REWOUND, 1);
            }
            if reopen && !rewound {
                let is_new = !w.cursors.contains_key(&ckey);
                if is_new && (!self.map_room(w, |w| (w.cursors.len(), w.cursors.capacity()), size_of::<((u32, u8, u16), Option<Cursor>)>()) || !grow_meter_as(self, &mut w.meter, CURSOR_BYTES, Prim::RoomCursor)) {
                    return Ok(None);
                }
                if !is_new {
                    // Opened again in its slot: the reservation of the cursor it replaces serves (a test's log only).
                    w.meter.tank.note_room(Prim::RoomCursor, 0);
                }
                let word = &self.part.uniq[u];
                if !w.meter.pay(Prim::Look, look(word.len())) {
                    return Ok(None);
                }
                let inv = reader.inverted_index(field)?;
                // Looked up by its bytes, as in `Lists::cursor`: no term (a buffer) is made.
                let cursor = match inv.terms().get(word.as_bytes())? {
                    None => None,
                    Some(info) => {
                        let blocks = match w.meter.tank.metered() {
                            true => match pos_blocks(&self.part.ask, self.reader(), self.searcher.index(), reader, &self.fs, field, &info, &mut w.meter)? {
                                Some(b) => b,
                                None => return Ok(None),
                            },
                            false => 0,
                        };
                        let Some(mut c) = Cursor::open(&inv, &info, true, Some(blocks), &mut w.meter.tank)? else { return Ok(None) };
                        if !w.meter.tank.metered() {
                            if !grow_meter_as(self, &mut w.meter, CURSOR_BYTES, Prim::RoomCursor) {
                                return Ok(None);
                            }
                            c.keep_start();
                        }
                        self.reader().count(N_CURSORS, w.meter.tank.metered() as u64);
                        Some(c)
                    }
                };
                w.cursors.insert(ckey, cursor);
            }
            let mut tf = 0;
            if let Some(Some(l)) = w.cursors.get_mut(&ckey) {
                if l.seek(doc, &mut w.meter.tank).is_none() {
                    return Ok(None);
                }
                if l.doc() == doc {
                    tf = l.term_freq() as usize;
                }
            }
            if !self.map_room(w, |w| (w.places.len(), w.places.capacity()), size_of::<((u32, DocId, u8, u16), Vec<u32>)>()) || !self.work_room(w, tf * 4) {
                return Ok(None);
            }
            let mut out = Vec::with_capacity(tf);
            if let Some(Some(l)) = w.cursors.get_mut(&ckey).filter(|_| tf > 0) {
                if l.positions(&mut out, &mut w.meter.tank).is_none() {
                    return Ok(None);
                }
                self.reader().count(N_POSITIONS, w.meter.tank.metered() as u64);
            }
            w.places.insert(key, out);
        }
        Ok(Some(&w.places[&key]))
    }
}

/// One own run of a live span of a trace hour: the numbers `first .. first + count` are the own pieces `base ..` of
/// its text `which`.
#[derive(Clone, Copy)]
struct OwnRun {
    first: u64,
    count: u64,
    seg: u32,
    doc: DocId,
    which: u8,
    base: u32,
}

/// The bytes of the table of a hash map with room for `cap` entries of `entry` bytes (hashbrown: a power of two of
/// buckets for 8/7 of the room, one control byte each, and one group).
fn table(cap: usize, entry: usize) -> usize {
    let buckets = match cap {
        0 => return 0,
        1..=3 => 4,
        4..=7 => 8,
        _ => (cap * 8 / 7).next_power_of_two(),
    };
    buckets * (entry + 1) + 16
}

/// What a cursor of a word list holds (Tantivy's blocks of documents, frequencies and positions): an estimate,
/// counted the same way in the reservation and in what is allocated.
pub(crate) const CURSOR_BYTES: usize = 4096;
/// The most that the work of D keeps reserved from one candidate to the next (gate 4's D; D454).
const WORK_KEEP: usize = 1 << 20;

/// How the work of D is counted: its lease (in the search budget of the call for gate 4's D, in its direct budget for
/// the direct path of gate 4b) and its fuel (free for gate 4's D: `Tank::free`).
pub(crate) struct Meter {
    pub(crate) lease: Lease,
    pub(crate) tank: crate::prim::Tank,
    pub(crate) direct: bool,
    /// The compares and steps of this crate's own loops, and what was charged for them (`N_OVER` when more).
    pub(crate) done: u64,
    pub(crate) charged: u64,
    /// The own loops whose compares passed their own charge (`within`): `N_OVER`.
    pub(crate) over: u64,
}

impl Meter {
    /// The meter of gate 4's D: its lease in the search budget, no fuel.
    pub(crate) fn free(lease: Lease) -> Meter {
        Meter { lease, tank: crate::prim::Tank::free(), direct: false, done: 0, charged: 0, over: 0 }
    }

    /// Pays `n` steps of `p`. The charges of this crate's own loops (RUN, STEP, SORT, MATCH) are counted in
    /// `charged`, against their compares in `done`: more done than charged is `N_OVER`. False: no fuel.
    pub(crate) fn pay(&mut self, p: crate::prim::Prim, n: u64) -> bool {
        use crate::prim::Prim::*;
        if matches!(p, Run | Step | Sort | Match) {
            self.charged += n;
        }
        self.tank.pay(p, n)
    }

    /// One own loop paid `charge` and started when `done` was `from`: its compares must be at most its charge.
    pub(crate) fn within(&mut self, charge: u64, from: u64) {
        if self.done - from > charge {
            self.over += 1;
        }
    }
}

/// The work of D in one segment: the maps of the trace hours of its candidates, the places of the own pieces of an
/// owner, the positions of the words of the phrase in owners, the cursors of their word lists. Reserved in the
/// budget of the search before it is allocated.
pub(crate) struct DWork {
    pub(crate) meter: Meter,
    maps: HashMap<(String, i64), Arc<Vec<OwnRun>>>,
    /// For each trace hour and anchor word (its index in the part's words): the places of the word in the pieces
    /// of the trace hour, sorted by piece (`anchor_index`).
    anchors: HashMap<(String, i64, u16), Arc<Vec<(u64, u32)>>>,
    pieces: HashMap<(u32, DocId, u8), Vec<(u32, u32)>>,
    places: HashMap<(u32, DocId, u8, u16), Vec<u32>>,
    cursors: HashMap<(u32, u8, u16), Option<crate::prim::Cursor>>,
    /// The key of the trace hour being looked up (reused; it grows only after its room is reserved), and after a
    /// look-up the trace id and the hour of the last one.
    key: String,
    hour: i64,
}

impl DWork {
    pub(crate) fn new(meter: Meter) -> DWork {
        DWork { meter, maps: HashMap::new(), anchors: HashMap::new(), pieces: HashMap::new(), places: HashMap::new(), cursors: HashMap::new(), key: String::new(), hour: 0 }
    }

    /// What is reserved for the cursors: their table and, for each, the cursor and its kept copy (`places`); never
    /// more than the whole reservation.
    fn cursor_bytes(&self) -> usize {
        (table(self.cursors.capacity(), size_of::<((u32, u8, u16), Option<crate::prim::Cursor>)>()) + self.cursors.len() * 2 * CURSOR_BYTES).min(self.meter.lease.bytes)
    }

    /// Lets go of everything it keeps for trace hours (each is made again when asked for) and of their
    /// reservation; the cursors, their reservation and the counts of its meter stay.
    fn forget(&mut self) {
        (self.maps, self.anchors, self.pieces, self.places, self.key) = Default::default();
        let keep = self.cursor_bytes();
        self.meter.lease = self.meter.lease.split(keep);
    }

    /// What its containers allocated: the tables of the maps and the lists in them.
    fn allocated(&self) -> usize {
        table(self.maps.capacity(), size_of::<((String, i64), Arc<Vec<OwnRun>>)>())
            + self.maps.iter().map(|(k, v)| k.0.capacity() + v.capacity() * size_of::<OwnRun>()).sum::<usize>()
            + table(self.anchors.capacity(), size_of::<((String, i64, u16), Arc<Vec<(u64, u32)>>)>())
            + self.anchors.iter().map(|(k, v)| k.0.capacity() + v.capacity() * size_of::<(u64, u32)>()).sum::<usize>()
            + table(self.pieces.capacity(), size_of::<((u32, DocId, u8), Vec<(u32, u32)>)>())
            + self.pieces.values().map(|v| v.capacity() * 8).sum::<usize>()
            + table(self.places.capacity(), size_of::<((u32, DocId, u8, u16), Vec<u32>)>())
            + self.places.values().map(|v| v.capacity() * 4).sum::<usize>()
            + table(self.cursors.capacity(), size_of::<((u32, u8, u16), Option<crate::prim::Cursor>)>())
            + self.cursors.len() * CURSOR_BYTES
            + self.key.capacity()
    }
}

impl Measure for Mutex<DWork> {
    fn measure(&self) -> (&'static str, usize, usize) {
        let w = lock(self);
        ("work of D", w.meter.lease.bytes, w.allocated())
    }
}

/// The columns of the pieces of a segment, kept (D195, D196). Each of the 7 numeric columns is first LOOKED AT
/// (`look_column`): found once in the columnar's directory, its handle kept, its tail and headers read through
/// `file_slice` (bytes of the file: no open, no decode). From the counts it reads, its open is charged and reserved
/// BEFORE it runs. A layout the preflight does not know is declined before any open.
pub(crate) const LOOK_BYTES: usize = 8 * 1024;
/// The reader objects of one open column (its `Arc`s and structs), on top of its blocks.
pub(crate) const READER_BYTES: usize = 1024;
/// A block of the blockwise-linear codec in memory, with room (its line, its bit unpacker, its offset).
const BLOCK_BYTES: usize = 64;
/// A block meta of an optional index in memory, with room.
const META_BYTES: usize = 32;
/// The 7 numeric columns of the pieces: `p`, `o`, `r` of both text fields, then `started_at`.
pub(crate) fn kept_names() -> [&'static str; 7] {
    [f::PIECE_COLUMNS[0], f::PIECE_COLUMNS[1], f::PIECE_COLUMNS[2], f::PIECE_COLUMNS[3], f::PIECE_COLUMNS[4], f::PIECE_COLUMNS[5], f::STARTED_AT]
}

/// What the preflight of a column found: its handle (None: the segment has no value of it), the bytes its open
/// allocates at most, and the work of the open (block headers and metas).
pub(crate) struct Look {
    handle: Option<tantivy::columnar::DynamicColumnHandle>,
    pub(crate) bytes: usize,
    pub(crate) work: u64,
    /// For a test: the codec of the values (0 bit-packed, 1 linear, 2 blockwise-linear) and the cardinality.
    pub(crate) codec: u8,
    pub(crate) cardinality: u8,
    /// The number of values (`ColumnStats::num_rows` of the values, what `values.num_vals()` gives once open).
    pub(crate) rows: u64,
    /// A dictionary (the column of trace ids, `look_ids`): the blocks that its index counts; 0 for a numeric column.
    pub(crate) dict_blocks: u64,
}

fn vint(b: &[u8], at: &mut usize) -> Option<u64> {
    let (mut v, mut shift) = (0u64, 0u32);
    loop {
        let x = *b.get(*at)?;
        *at += 1;
        v |= u64::from(x & 127) << shift;
        if x >= 128 {
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// u64 values at `at..end` of a column: a codec byte, then `ColumnStats` (min, gcd, amplitude, rows). The bytes and
/// the work of their open, the codec and the number of values. None: a codec this does not know.
fn values_cost(fs: &tantivy::directory::FileSlice, at: usize, end: usize) -> std::io::Result<Option<(usize, u64, u8, u64)>> {
    if at >= end {
        return Ok(None);
    }
    let head = fs.slice(at..end.min(at + 48)).read_bytes()?;
    let b = head.as_slice();
    let mut i = 1;
    let (Some(_), Some(_), Some(_), Some(rows)) = (vint(b, &mut i), vint(b, &mut i), vint(b, &mut i), vint(b, &mut i)) else { return Ok(None) };
    Ok(match b[0] {
        0 | 1 => Some((0, 16, b[0], rows)),
        // The open of a blockwise-linear column decodes for each block a line (two VInts) and a bit width, then walks
        // the blocks again (`blockwise_linear.rs`, `load`): 4 steps a block (B3 of the review of 2026-12-03: 1 before).
        2 => {
            let blocks = rows.div_ceil(512);
            Some((2 * blocks as usize * BLOCK_BYTES, 16 + 4 * blocks, 2, rows))
        }
        _ => None,
    })
}

/// An optional index at `at` (its first VInt is `num_docs`): the bytes and the work of its open (its block metas).
fn optional_cost(fs: &tantivy::directory::FileSlice, at: usize, end: usize) -> std::io::Result<Option<(usize, u64)>> {
    if at >= end {
        return Ok(None);
    }
    let head = fs.slice(at..end.min(at + 10)).read_bytes()?;
    let mut i = 0;
    let Some(docs) = vint(head.as_slice(), &mut i) else { return Ok(None) };
    // Each block meta decoded and its entry written (`deserialize_optional_index_block_metadatas`): 2 steps a block.
    let blocks = docs.div_ceil(65_536) + 1;
    Ok(Some((3 * blocks as usize * META_BYTES, 8 + 2 * blocks)))
}

/// The preflight of one numeric column (D196). Ok(None): DECLINED (a layout this does not know); nothing was opened.
pub(crate) fn look_column(ff: &tantivy::fastfield::FastFieldReaders, name: &str) -> tantivy::Result<Option<Look>> {
    use tantivy::columnar::ColumnType;
    let Some(h) = ff.dynamic_column_handles(name)?.into_iter().find(|h| matches!(h.column_type(), ColumnType::U64 | ColumnType::I64)) else {
        return Ok(Some(Look { handle: None, bytes: READER_BYTES, work: 1, codec: 255, cardinality: 255, rows: 0, dict_blocks: 0 }));
    };
    // The format version is not public: only format 2 (every store of schema 12, D211) is accepted.
    if !format!("{h:?}").contains("format_version: V2") {
        return Ok(None);
    }
    let got = layout(h.file_slice())?;
    Ok(got.map(|(bytes, work, codec, card, rows)| Look { handle: Some(h), bytes, work, codec, cardinality: card, rows, dict_blocks: 0 }))
}

/// The layout of the bytes of a numeric column (`open_column_u64`'s: a cardinality byte, its index, its values, the
/// u32 length of the index): (the bytes its open allocates at most, the work of the open, its codec, its
/// cardinality, its values). None: a layout this does not know (declined). Reads bytes of the file only: nothing is
/// opened.
fn layout(fs: &tantivy::directory::FileSlice) -> std::io::Result<Option<(usize, u64, u8, u8, u64)>> {
    let n = tantivy::HasLen::len(fs);
    if n < 6 {
        return Ok(None);
    }
    let tail = fs.slice(n - 4..n).read_bytes()?;
    let idx = u32::from_le_bytes(tail.as_slice().try_into().expect("4 bytes")) as usize;
    if idx == 0 || idx + 4 >= n {
        return Ok(None);
    }
    let card = fs.slice(0..1).read_bytes()?.as_slice()[0];
    let index = match card {
        0 => Some((0, 0)),
        1 => optional_cost(fs, 1, idx)?,
        2 => {
            // Format 2: [cardinality][optional index][start offsets as u64 values][u32 length of the optional index].
            if idx < 9 {
                return Ok(None);
            }
            let t = fs.slice(idx - 4..idx).read_bytes()?;
            let ol = u32::from_le_bytes(t.as_slice().try_into().expect("4 bytes")) as usize;
            if 1 + ol + 4 > idx {
                return Ok(None);
            }
            match (optional_cost(fs, 1, 1 + ol)?, values_cost(fs, 1 + ol, idx - 4)?) {
                (Some((ob, ow)), Some((sb, sw, ..))) => Some((ob + sb, ow + sw)),
                _ => None,
            }
        }
        _ => None,
    };
    let (Some((ib, iw)), Some((vb, vw, codec, rows))) = (index, values_cost(fs, idx, n - 4)?) else { return Ok(None) };
    Ok(Some((READER_BYTES + ib + vb, 64 + iw + vw, codec, card, rows)))
}

/// The zstd decompression context that `read_block` of tantivy-sstable 0.27 makes in C (`Decompressor::new()`) for
/// each compressed block of a dictionary it decodes, and frees after it (D302 version 2, point 2 (c)): one at a time
/// for a worker, reserved with the block it decompresses into. 95,984 bytes after a decode with zstd 1.6.0
/// (`ZSTD_sizeof_DCtx`, `tests/ids.rs` T32, which fails when this is too small); a Rust counting allocator does not
/// see it.
pub(crate) const ZSTD_DCTX_BYTES: usize = 128 * 1024;

/// The reader objects of an open dictionary of sstable version 3 (D302): its `Arc`s and structs, the FST's head and
/// the block store's two slices. A constant: the index of version 3 is slices of the file (tantivy-sstable 0.27
/// `index/v3.rs`, `load`, `BlockAddrStore::open`; version 2 made an entry for each block). T22 checks it.
const DICT_BYTES: usize = 1024;

/// A record of the store of block addresses of an sstable index of version 3 (`BlockAddrBlockMetadata`: an offset,
/// the start of a block, two slopes, two widths, the blocks less one), in bytes.
const BLOCK_RECORD: usize = 8 + 16 + 4 + 4 + 2 + 2;

/// The preflight of the column `trace_id` of a segment (D302): its handle found once in the columnar's directory; the
/// u32 at its end, the length of its dictionary (`open_column_bytes`: the dictionary, the column of ordinals, that
/// length); the 20 bytes of the dictionary's footer (the offset of its index, its terms, its version: version 3
/// only); the column of ordinals by the rules of a numeric column (`layout`). Bytes of the file only: nothing is
/// opened. Ok(None): DECLINED (another layout or version, or no such column).
pub(crate) fn look_ids(ff: &tantivy::fastfield::FastFieldReaders) -> tantivy::Result<Option<Look>> {
    let Some(h) = ff.dynamic_column_handles(f::TRACE_ID)?.into_iter().find(|h| h.column_type() == tantivy::columnar::ColumnType::Str) else { return Ok(None) };
    if !format!("{h:?}").contains("format_version: V2") {
        return Ok(None);
    }
    let fs = h.file_slice();
    let n = tantivy::HasLen::len(fs);
    if n < 4 + 20 + 6 {
        return Ok(None);
    }
    let tail = fs.slice(n - 4..n).read_bytes()?;
    let dict = u32::from_le_bytes(tail.as_slice().try_into().expect("4 bytes")) as usize;
    if dict < 20 || dict + 4 + 6 > n {
        return Ok(None);
    }
    let footer = fs.slice(dict - 20..dict).read_bytes()?;
    let b = footer.as_slice();
    let index_offset = u64::from_le_bytes(b[0..8].try_into().expect("8 bytes"));
    let version = u32::from_le_bytes(b[16..20].try_into().expect("4 bytes"));
    if version != 3 || index_offset > (dict - 20) as u64 {
        return Ok(None);
    }
    // The blocks of the dictionary, from its index (tantivy-sstable 0.27, `index/mod.rs` `serialize`, `index/v3.rs`):
    // the index lies between the offset in the footer and the footer; its last 8 bytes are the length of its FST
    // (0: no index, ONE block); after the FST, the store of block addresses: a u64 length, then records of
    // `BLOCK_RECORD` bytes, the last 2 of each the blocks of that record less one. Read in steps of at most 4 KiB.
    let (start, end) = (index_offset as usize, dict - 20);
    if end < start + 8 {
        return Ok(None);
    }
    let fst = u64::from_le_bytes(fs.slice(end - 8..end).read_bytes()?.as_slice().try_into().expect("8 bytes"));
    let (dict_blocks, read) = if fst == 0 {
        (1, 8)
    } else {
        let store = match start.checked_add(fst as usize) {
            Some(x) if x + 8 <= end - 8 => x,
            _ => return Ok(None),
        };
        let len = u64::from_le_bytes(fs.slice(store..store + 8).read_bytes()?.as_slice().try_into().expect("8 bytes")) as usize;
        if len == 0 || len % BLOCK_RECORD != 0 || store + 8 + len > end - 8 {
            return Ok(None);
        }
        let (mut blocks, mut at) = (0u64, store + 8);
        while at < store + 8 + len {
            let to = (at + 4096 / BLOCK_RECORD * BLOCK_RECORD).min(store + 8 + len);
            for r in fs.slice(at..to).read_bytes()?.as_slice().chunks_exact(BLOCK_RECORD) {
                blocks += u64::from(u16::from_le_bytes([r[BLOCK_RECORD - 2], r[BLOCK_RECORD - 1]])) + 1;
            }
            at = to;
        }
        (blocks, 16 + len)
    };
    let Some((bytes, work, codec, card, rows)) = layout(&fs.slice(dict..n - 4))? else { return Ok(None) };
    Ok(Some(Look { handle: Some(h), bytes: DICT_BYTES + bytes, work: 64 + read as u64 + work, codec, cardinality: card, rows, dict_blocks }))
}

/// The open of a looked-at column, from its kept handle.
fn open_u64(ff: &tantivy::fastfield::FastFieldReaders, name: &str, look: &Look) -> tantivy::Result<Column<u64>> {
    match &look.handle {
        Some(h) => h.open_u64_lenient()?.ok_or_else(|| internal("a numeric column that does not open as u64")),
        None => Ok(ff.u64(name)?),
    }
}

fn open_i64(ff: &tantivy::fastfield::FastFieldReaders, name: &str, look: &Look) -> tantivy::Result<Column<i64>> {
    match &look.handle {
        Some(h) => match h.open()? {
            tantivy::columnar::DynamicColumn::I64(c) => Ok(c),
            _ => Err(internal("started_at is not an i64 column")),
        },
        None => Ok(ff.i64(name)?),
    }
}

/// One looked-at column opened from its kept handle and dropped (for a test that measures the open alone).
pub(crate) fn open_looked(seg: &SegmentReader, name: &str, look: &Look) -> tantivy::Result<()> {
    if name == f::STARTED_AT {
        drop(open_i64(seg.fast_fields(), name, look)?);
    } else {
        drop(open_u64(seg.fast_fields(), name, look)?);
    }
    Ok(())
}

/// The 7 columns opened from their looks.
fn open_cols(ff: &tantivy::fastfield::FastFieldReaders, looks: &[Look], names: &[&str; 7], lease: Option<Lease>, estimate: usize) -> tantivy::Result<Cols> {
    let u = |i: usize| open_u64(ff, names[i], &looks[i]);
    Ok(Cols { lease, estimate, p: [u(0)?, u(1)?], o: [u(2)?, u(3)?], r: [u(4)?, u(5)?], time: open_i64(ff, names[6], &looks[6])? })
}

/// The preflight of the 7 columns of a segment, paid from `tank` (a block of the directory for each name, then the
/// read of its headers). Ok(None): no fuel (the tank failed) or declined (`declined` set).
fn look_all(seg: &SegmentReader, tank: &mut crate::prim::Tank, declined: &mut bool) -> tantivy::Result<Option<Vec<Look>>> {
    let ff = seg.fast_fields();
    let mut looks = Vec::with_capacity(7);
    for name in kept_names() {
        if !tank.pay(crate::prim::Prim::Directory, crate::prim::directory(name.len())) {
            return Ok(None);
        }
        tank.read(crate::prim::READ_DIRECTORY);
        match look_column(ff, name)? {
            Some(l) => looks.push(l),
            None => {
                *declined = true;
                return Ok(None);
            }
        }
    }
    Ok(Some(looks))
}

/// The part `COLS` of a segment, made by ONE builder of the reader state (`ReaderState::part`): the preflight is
/// reserved and paid, then the open is paid and reserved by its estimate, then the columns are opened from the kept
/// handles. Ok(None): no fuel (the tank failed), no room, or declined (`declined` set).
fn make_cols(st: &ReaderState, seg: &SegmentReader, tank: &mut crate::prim::Tank, declined: &mut bool, made: &mut bool) -> tantivy::Result<Option<Cols>> {
    *made = true;
    let Some(mut lease) = st.reserve(7 * LOOK_BYTES) else { return Ok(None) };
    let Some(looks) = look_all(seg, tank, declined)? else { return Ok(None) };
    let bytes: usize = looks.iter().map(|l| l.bytes).sum();
    let work: u64 = looks.iter().map(|l| l.work).sum();
    // A folder whose reads allocate (S3) gives each open a copy of its whole column, which the kept column holds as
    // long as the part lives: reserved before the opens, in the part's lease, as for the column of trace ids
    // (`make_ids`; gate 6 integration: before, the seven copies were kept with no reservation). A mapped file is no
    // copy.
    let owned: usize = match st.owned_reads.load(Relaxed) {
        true => looks.iter().filter_map(|l| l.handle.as_ref()).map(|h| h.num_bytes().get_bytes() as usize).sum(),
        false => 0,
    };
    if !tank.pay(crate::prim::Prim::ColumnOpen, work) || !st.grow(&mut lease, bytes + owned) {
        return Ok(None);
    }
    st.count(N_COL_OPENS, 7);
    let estimate = 7 * LOOK_BYTES + bytes + owned;
    Ok(Some(open_cols(seg.fast_fields(), &looks, &kept_names(), Some(lease), estimate)?))
}

/// THE ACQUISITION of the columns of a segment (D195): the call's pin, else the reader state's part (one builder;
/// others wait for it). Ok(None): no fuel (the tank failed) or no room (the direct path stops; the whole answer falls
/// back to the scan of its target). A layout the preflight declines: the whole answer (a free tank) opens the
/// columns for its query only, as gate 4 did; the direct path stops.
fn cols_of(ask: &Ask, state: &ReaderState, seg: &SegmentReader, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<Arc<Cols>>> {
    let id = seg.segment_id();
    if let Some(c) = lock(&ask.cols).get(&id) {
        return Ok(Some(c.clone()));
    }
    let (mut declined, mut made) = (false, false);
    let got = state.part(id, COLS, |st| make_cols(st, seg, tank, &mut declined, &mut made))?;
    let c = match got {
        Some(c) => {
            if !made {
                state.count(N_COL_HITS, 1);
            }
            c
        }
        None if declined && !tank.metered() => {
            state.count(N_COL_OPENS, 7);
            let ff = seg.fast_fields();
            let names = kept_names();
            let looks: Vec<Look> = names.iter().map(|_| Look { handle: None, bytes: 0, work: 0, codec: 255, cardinality: 255, rows: 0, dict_blocks: 0 }).collect();
            Arc::new(open_cols(ff, &looks, &names, None, 0)?)
        }
        None => return Ok(None),
    };
    lock(&ask.cols).insert(id, c.clone());
    Ok(Some(c))
}

/// The column `started_at` of a segment, for a range next to words (word.rs). Opening it is work for each block of 512
/// values (200,000 instructions for 400,000 spans, F175: more than the search itself), so it is kept as the columns
/// of the pieces are: in the budget of the store, forgotten with its segment or when the room is needed.
pub(crate) struct Times {
    /// None: opened for one query only (no room, or a layout the preflight declined).
    lease: Option<Lease>,
    estimate: usize,
    pub(crate) col: Column<i64>,
}

impl Measure for Times {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("times", self.lease.as_ref().map_or(0, |l| l.bytes), self.estimate)
    }
}

fn make_times(st: &ReaderState, seg: &SegmentReader) -> tantivy::Result<Option<Times>> {
    let Some(mut lease) = st.reserve(LOOK_BYTES) else { return Ok(None) };
    let Some(look) = look_column(seg.fast_fields(), f::STARTED_AT)? else { return Ok(None) };
    let Some(handle) = &look.handle else { return Ok(None) };
    // A folder whose reads allocate: the open column holds its bytes (`make_ids`).
    let owned = if st.owned_reads.load(Relaxed) { handle.num_bytes().get_bytes() as usize } else { 0 };
    if !st.grow(&mut lease, look.bytes + owned) {
        return Ok(None);
    }
    let tantivy::columnar::DynamicColumn::I64(col) = handle.open()? else { return Err(internal("started_at is not a column of i64")) };
    Ok(Some(Times { lease: Some(lease), estimate: LOOK_BYTES + look.bytes + owned, col }))
}

pub(crate) fn times_of(state: &ReaderState, seg: &SegmentReader) -> tantivy::Result<Arc<Times>> {
    Ok(match state.part(seg.segment_id(), TIMES, |st| make_times(st, seg))? {
        Some(t) => t,
        None => Arc::new(Times { lease: None, estimate: 0, col: seg.fast_fields().i64(f::STARTED_AT)? }),
    })
}

/// The call's pins of kept columns, positions files and columns of trace ids (D302) get room for every segment of
/// its searcher once, before the direct path of a segment runs
/// (bookkeeping of the call: a few words for each segment, not in a budget).
pub(crate) fn pin_room(ask: &Ask, segments: usize) {
    let mut cols = lock(&ask.cols);
    if cols.capacity() < segments {
        let more = segments - cols.len();
        cols.reserve(more);
    }
    drop(cols);
    let mut pos = lock(&ask.pos);
    if pos.capacity() < segments {
        let more = segments - pos.len();
        pos.reserve(more);
    }
    drop(pos);
    // D302: the kept columns of trace ids that the call pins.
    let mut ids = lock(&ask.ids);
    if ids.capacity() < segments {
        let more = segments - ids.len();
        ids.reserve(more);
    }
}

/// "A text of the segment has a recipe in field `which`": from the kept columns when they are there (a PEEK: nothing
/// is made, so a store with no pieces never makes a part). Else (a COLD segment) from the HEADER of the recipe
/// column, paid from `tank` before it is read (the re-review of 2026-12-03, MAJOR 2: the column was found and opened
/// before any charge): a DIRECTORY charge for its name, then the preflight's reads of its headers (as `look_all`);
/// the column is not opened (its count of values is in the header). A layout the preflight declines: a free tank
/// (the whole answer) opens the column for this check only, as gate 4 did; a metered one does not know.
/// Ok(None): no fuel (the tank failed), or a declined layout on a metered tank. An answer is kept in the reader
/// state (`recipes`): the check is paid once for a segment and field, not on every call.
pub(crate) fn has_recipe(state: &ReaderState, seg: &SegmentReader, which: usize, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<bool>> {
    has_column(state, seg, 4 + which, tank)
}

/// "A span of the segment owns a piece in text field `which`" (`p_in`, `p_out` have a value): found as `has_recipe`
/// finds a recipe (a peek, or the header of the column; kept in the same memo), so a store with no pieces makes no
/// part for it. Gate 5 step 3 (pfast.rs): such a field is an owner field, and its own text is matched once in a call.
pub(crate) fn owns_pieces(state: &ReaderState, seg: &SegmentReader, which: usize, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<bool>> {
    has_column(state, seg, which, tank)
}

/// Column `col` of `f::PIECE_COLUMNS` (0, 1: the own runs; 4, 5: the recipes) has a value in the segment.
fn has_column(state: &ReaderState, seg: &SegmentReader, col: usize, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<bool>> {
    let which = col % 2;
    if let Some(c) = state.peek::<Cols>(seg.segment_id(), COLS) {
        return Ok(Some(if col < 2 { &c.p } else { &c.r }[which].values.num_vals() > 0));
    }
    // The memo's key: 0, 1 the recipes (as before), 2, 3 the own runs.
    let key = (seg.segment_id(), if col < 2 { 2 + which as u8 } else { which as u8 });
    if let Some(known) = lock(&state.recipes).get(&key) {
        return Ok(Some(*known));
    }
    let name = f::PIECE_COLUMNS[col];
    if !tank.pay(crate::prim::Prim::Directory, crate::prim::directory(name.len())) {
        return Ok(None);
    }
    tank.read(crate::prim::READ_DIRECTORY);
    let known = match look_column(seg.fast_fields(), name)? {
        Some(l) => Some(l.handle.is_some() && l.rows > 0),
        None if !tank.metered() => Some(seg.fast_fields().u64(name)?.values.num_vals() > 0),
        None => None,
    };
    if let Some(k) = known {
        let mut memo = lock(&state.recipes);
        if memo.len() >= RECIPE_MEMO {
            memo.clear();
        }
        memo.insert(key, k);
    }
    Ok(known)
}

/// The column `trace_id` of a segment, kept in the reader state (gate 4c, D302; kind `IDS`, by segment id as `COLS`):
/// the column (its dictionary and its column of ordinals) and the blocks of its dictionary from their headers
/// (`prim::dict_blocks`: the largest once decompressed, their count), read once for the life of the segment. Before
/// D302 each call that needed a trace id with no trace key opened the column and walked its blocks again.
pub(crate) struct TraceIds {
    lease: Lease,
    estimate: usize,
    pub(crate) col: tantivy::columnar::StrColumn,
    pub(crate) blocks: (u64, u64),
}

impl Measure for TraceIds {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("trace ids", self.lease.bytes, self.estimate)
    }
}

/// The part `IDS` of a segment, made by ONE builder of the reader state: the preflight is reserved and paid (a block
/// of the directory), then the open is paid (COLUMN OPEN, the work of the column of ordinals and the footer) and
/// reserved by its estimate, then the column is opened from the kept handle, then the walk of the headers of the
/// dictionary's blocks is paid by the dictionary's bytes (BLOCKS) and made. Ok(None): no fuel (the tank failed), no
/// room, or declined (`declined` set). Every stop drops what was made, the lease with it.
fn make_ids(st: &ReaderState, seg: &SegmentReader, tank: &mut crate::prim::Tank, declined: &mut bool) -> tantivy::Result<Option<TraceIds>> {
    use crate::prim::{blocks_counted, directory, Prim};
    let Some(mut lease) = st.reserve(LOOK_BYTES) else { return Ok(None) };
    if !tank.pay(Prim::Directory, directory(f::TRACE_ID.len())) {
        return Ok(None);
    }
    tank.read(crate::prim::READ_DIRECTORY);
    let Some(look) = look_ids(seg.fast_fields())? else {
        *declined = true;
        return Ok(None);
    };
    let handle = look.handle.as_ref().expect("a looked-at column of trace ids has its handle");
    // A folder whose reads allocate (S3) gives the open a copy of the whole column, which the dictionary and the
    // ordinals keep as long as the part lives: reserved before the open, in the part's lease (the review of
    // `cef2d4c`, M1). A mapped file is no copy.
    let owned = if st.owned_reads.load(Relaxed) { handle.num_bytes().get_bytes() as usize } else { 0 };
    if !tank.pay(Prim::ColumnOpen, look.work) || !st.grow(&mut lease, look.bytes + owned) {
        return Ok(None);
    }
    let tantivy::columnar::DynamicColumn::Str(col) = handle.open()? else { return Err(internal("the column of trace ids is not a string column")) };
    let dict = col.dictionary();
    // The walk of the headers of its blocks, charged by the blocks that its index counts and stopped there (the
    // review of `cef2d4c`, M2: by the dictionary's bytes, the walk of one segment of `small` was more than the fuel
    // of a call). More blocks than the index counts: declined.
    if !tank.pay(Prim::Blocks, blocks_counted(look.dict_blocks)) {
        return Ok(None);
    }
    let Some(b) = crate::prim::dict_blocks_upto(dict.sstable_slice.read_bytes()?.as_slice(), look.dict_blocks) else {
        *declined = true;
        return Ok(None);
    };
    st.count(N_IDS_MADE, 1);
    Ok(Some(TraceIds { lease, estimate: LOOK_BYTES + look.bytes + owned, col, blocks: b }))
}

/// The open of a looked-at column of trace ids from its kept handle, and the walk of its dictionary's blocks, then
/// dropped (for T22: what the making of the part allocates, the reservation of the preflight aside).
pub(crate) fn open_ids(look: &Look) -> tantivy::Result<(u64, u64)> {
    let handle = look.handle.as_ref().ok_or_else(|| internal("no column of trace ids"))?;
    let tantivy::columnar::DynamicColumn::Str(col) = handle.open()? else { return Err(internal("the column of trace ids is not a string column")) };
    crate::prim::dict_blocks_upto(col.dictionary().sstable_slice.read_bytes()?.as_slice(), look.dict_blocks).ok_or_else(|| internal("more blocks than the index counts"))
}

/// THE ACQUISITION of the column of trace ids of a segment (D302): the call's pin, else the reader state's part (one
/// builder; others wait for it). Ok(None): no fuel (the tank failed), no room, or declined (`declined` set).
fn ids_of(ask: &Ask, state: &ReaderState, seg: &SegmentReader, tank: &mut crate::prim::Tank, declined: &mut bool) -> tantivy::Result<Option<Arc<TraceIds>>> {
    let id = seg.segment_id();
    if let Some(c) = lock(&ask.ids).get(&id) {
        return Ok(Some(c.clone()));
    }
    let mut made = false;
    let got = state.part(id, IDS, |st| {
        made = true;
        make_ids(st, seg, tank, declined)
    })?;
    let Some(c) = got else { return Ok(None) };
    if !made {
        state.count(N_IDS_HITS, 1);
    }
    lock(&ask.ids).insert(id, c.clone());
    Ok(Some(c))
}

/// The positions files of the two text fields of a segment, kept (D195): an OPTIONAL slice for each field (a segment
/// may have postings in one text field only).
pub(crate) struct PosPart {
    lease: Lease,
    slices: [Option<tantivy::directory::FileSlice>; 2],
}

impl Measure for PosPart {
    fn measure(&self) -> (&'static str, usize, usize) {
        ("positions files", self.lease.bytes, self.lease.bytes)
    }
}

fn make_pos(st: &ReaderState, index: &tantivy::Index, seg: &SegmentReader, fs: &Fields, tank: &mut crate::prim::Tank) -> tantivy::Result<Option<PosPart>> {
    let fields = index.schema().num_fields();
    if !tank.pay(crate::prim::Prim::Composite, crate::prim::composite(fields)) {
        return Ok(None);
    }
    let Some(lease) = st.reserve(512 + 64 * fields) else { return Ok(None) };
    let path = std::path::PathBuf::from(format!("{}.pos", seg.segment_id().uuid_string()));
    let file = tantivy::directory::Directory::open_read(index.directory(), &path).map_err(|e| internal(&format!("the positions of a segment: {e}")))?;
    let composite = tantivy::directory::CompositeFile::open(&file)?;
    st.count(N_POS_OPENS, 1);
    Ok(Some(PosPart { lease, slices: [composite.open_read(fs.input), composite.open_read(fs.output)] }))
}

/// B, the bitpacked blocks of a term's positions (the VInt at the head of its positions range), for the charge of an
/// OPEN with positions: from the kept positions files of the segment (one acquisition path, as the columns). A field
/// with no slice is an error only here, where a term of it has positions. Ok(None): no fuel or no room.
pub(crate) fn pos_blocks(ask: &Ask, state: &ReaderState, index: &tantivy::Index, seg: &SegmentReader, fs: &Fields, field: Field, info: &TermInfo, meter: &mut Meter) -> tantivy::Result<Option<u64>> {
    let id = seg.segment_id();
    let pinned = lock(&ask.pos).get(&id).cloned();
    let p = match pinned {
        Some(p) => p,
        None => {
            let Some(p) = state.part(id, POS, |st| make_pos(st, index, seg, fs, &mut meter.tank))? else { return Ok(None) };
            lock(&ask.pos).insert(id, p.clone());
            p
        }
    };
    let which = if field == fs.input { 0 } else { 1 };
    let slice = p.slices[which].as_ref().ok_or_else(|| internal("a term with positions in a text field whose segment has no positions file"))?;
    if !meter.pay(crate::prim::Prim::Head, crate::prim::HEAD) {
        return Ok(None);
    }
    meter.tank.read(crate::prim::READ_HEAD);
    Ok(Some(crate::prim::pos_blocks(slice, info)?))
}

/// `n` bytes more for the work of a meter: in the search budget of the call (gate 4's D, `search_grow`) or in its
/// direct budget (`DIRECT_BUDGET`; nothing is dropped to make room there: no room is a stop of the direct path).
fn grow_meter(fw: &FastWeight, m: &mut Meter, n: usize) -> bool {
    grow_meter_as(fw, m, n, crate::prim::Prim::Room)
}

/// `grow_meter`, noted in a test's log as `kind` (`Room`, or `RoomCursor` for a cursor).
fn grow_meter_as(fw: &FastWeight, m: &mut Meter, n: usize, kind: crate::prim::Prim) -> bool {
    if !m.direct {
        return fw.search_grow(&mut m.lease, n);
    }
    let limit = match fw.reader().direct_budget.load(Relaxed) {
        0 => DIRECT_BUDGET,
        n => n,
    };
    let hook = admission(fw.reader(), 0);
    let yes = admit(&fw.part.ask.direct, limit, n, hook.as_deref(), || fw.reader().grow(&mut m.lease, n)) == Admit::Yes;
    // The log notes a GRANTED reservation only (a refused one reserves nothing).
    if yes {
        m.tank.note_room(kind, n);
    }
    yes
}

/// Room for `more` entries in `v` for a meter: its new capacity reserved before it grows, and the moves paid (GROW).
fn room_in<T>(fw: &FastWeight, m: &mut Meter, v: &mut Vec<T>, more: usize) -> bool {
    let need = v.len() + more;
    if need <= v.capacity() {
        return true;
    }
    let cap = need.max(v.capacity() * 2).max(16);
    if !grow_meter(fw, m, (cap - v.capacity()) * std::mem::size_of::<T>()) || !m.pay(crate::prim::Prim::Grow, crate::prim::grow(cap)) {
        return false;
    }
    v.reserve_exact(cap - v.len());
    let extra = v.capacity().saturating_sub(cap) * std::mem::size_of::<T>();
    extra == 0 || grow_meter(fw, m, extra)
}

fn room_search<T>(fw: &FastWeight, lease: &mut Lease, v: &mut Vec<T>, more: usize) -> bool {
    let need = v.len() + more;
    if need <= v.capacity() {
        return true;
    }
    let cap = need.max(v.capacity() * 2).max(16);
    if !fw.search_grow(lease, (cap - v.capacity()) * std::mem::size_of::<T>()) {
        return false;
    }
    v.reserve_exact(cap - v.len());
    let extra = v.capacity().saturating_sub(cap) * std::mem::size_of::<T>();
    extra == 0 || fw.search_grow(lease, extra)
}

fn docs(d: BitSet, boost: tantivy::Score) -> Box<dyn Scorer> {
    Box::new(tantivy::query::ConstScorer::new(tantivy::query::BitSetDocSet::from(d), boost))
}

/// The documents of a word list into `out`.
fn put(inv: &InvertedIndexReader, info: &TermInfo, block: &mut Option<BlockSegmentPostings>, out: &mut BitSet) -> tantivy::Result<()> {
    let b = match block {
        Some(b) => {
            inv.reset_block_postings_from_terminfo(info, b)?;
            b
        }
        None => block.insert(inv.read_block_postings_from_terminfo(info, IndexRecordOption::Basic)?),
    };
    loop {
        let docs = b.docs();
        if docs.is_empty() {
            return Ok(());
        }
        docs.iter().for_each(|d| {
            out.insert(*d);
        });
        b.advance();
    }
}

/// The pattern takes the whole word.
pub(crate) fn accepts(a: &Regex, word: &[u8]) -> bool {
    let mut s = a.start();
    for b in word {
        if !a.can_match(&s) {
            return false;
        }
        s = a.accept(&s, *b);
    }
    a.is_match(&s)
}

/// The stitches of a span (`places`: the positions of each word of the phrase in them) hold the phrase around some
/// offset `d` of it (a seam between offsets `d - 1` and `d`): every word of the offsets `d - 8 .. d + 8` at its place
/// in one slot, the word of offset `d` at the middle of the slot. The words of a part are in the order of their
/// offsets, so a window is a slice of them. A phrase with a window of no word (words too long to index all around
/// an offset) is not filtered (`Part::holes`).
fn over_a_stitch(part: &Part, places: &[Vec<u32>]) -> bool {
    if part.holes {
        return true;
    }
    if places.iter().all(Vec::is_empty) {
        return false;
    }
    let (slot, half) = (cut::SLOT_POSITIONS as i64, cut::SLOT_POSITIONS as i64 / 2);
    (1..part.len as i64).any(|d| {
        let a = part.words.partition_point(|w| (w.0 as i64) < d - 8);
        let b = part.words.partition_point(|w| (w.0 as i64) < d + 8);
        let rel = part.words[a].0 as i64 - d;
        places[part.of[a]].iter().any(|y| {
            let base = *y as i64 - half - rel;
            base >= 0 && base % slot == 0 && (a..b).all(|i| places[part.of[i]].binary_search(&((base + half + part.words[i].0 as i64 - d) as u32)).is_ok())
        })
    })
}

/// The recipe (packed runs, `cut::run_of`) names `lo ..= hi` one after the other: from a place of `lo`, the places
/// that follow hold `lo + 1`, `lo + 2`, ... (inside a run the numbers follow each other; at its end the next run must
/// start with the next number).
pub(crate) fn names(runs: &[u64], lo: u64, hi: u64) -> bool {
    runs.iter().enumerate().any(|(i, v)| {
        if !cut::run_of(*v).contains(&lo) {
            return false;
        }
        let (mut ri, mut n) = (i, lo);
        while n < hi {
            if n + 1 >= cut::run_of(runs[ri]).end {
                ri += 1;
                if ri == runs.len() || cut::run_of(runs[ri]).start != n + 1 {
                    return false;
                }
            }
            n += 1;
        }
        true
    })
}

/// Number `j` of a list of packed runs (`j` below the count of its numbers).
pub(crate) fn nth(runs: &[u64], mut j: usize) -> u64 {
    for v in runs {
        let r = cut::run_of(*v);
        let c = (r.end - r.start) as usize;
        if j < c {
            return r.start + j as u64;
        }
        j -= c;
    }
    unreachable!("a piece past the own runs of a span")
}

/// The place after `(run, index)` in a recipe of packed runs, None at its end.
fn next_place(runs: &[u64], (r, j): (usize, u64)) -> Option<(usize, u64)> {
    let c = cut::run_of(runs[r]);
    if j + 1 < c.end - c.start {
        Some((r, j + 1))
    } else {
        (r + 1 < runs.len()).then_some((r + 1, 0))
    }
}

/// The place before `(run, index)`, None at the start.
fn prev_place(runs: &[u64], (r, j): (usize, u64)) -> Option<(usize, u64)> {
    if j > 0 {
        Some((r, j - 1))
    } else {
        r.checked_sub(1).map(|r| {
            let c = cut::run_of(runs[r]);
            (r, c.end - c.start - 1)
        })
    }
}

/// The number at a place of a recipe of packed runs.
fn number_at(runs: &[u64], (r, j): (usize, u64)) -> u64 {
    cut::run_of(runs[r]).start + j
}

/// Each document of `seg` that `keep` takes and that has every word of the phrase in `field`, with the positions
/// where the phrase starts in it (each word at its offset: today's rule of a phrase). `found` returns false to stop.
/// `room(v, more)` reserves room for `more` entries more in a buffer of the matcher (the positions of a word in a
/// document, the starts of its matches) BEFORE it grows (B1 of the review of 2026-12-03). Ok(false): no room.
fn matches_in(seg: &SegmentReader, field: Field, part: &Part, keep: impl Fn(DocId) -> bool, room: &mut dyn FnMut(&mut Vec<u32>, usize) -> bool, mut found: impl FnMut(DocId, &[u32]) -> bool) -> tantivy::Result<bool> {
    let inv = seg.inverted_index(field)?;
    let mut lists = Vec::with_capacity(part.uniq.len());
    for u in &part.uniq {
        match inv.read_postings(&Term::from_field_text(field, u), IndexRecordOption::WithFreqsAndPositions)? {
            Some(l) => lists.push(l),
            None => return Ok(true),
        }
    }
    let lead = (0..lists.len()).min_by_key(|i| lists[*i].doc_freq()).expect("a phrase has words");
    let mut places: Vec<Vec<u32>> = vec![Vec::new(); lists.len()];
    let mut starts = Vec::new();
    // The requirement with the fewest places leads the compare of positions.
    let mut target = lists[lead].doc();
    while target != TERMINATED {
        let mut all = true;
        for l in lists.iter_mut() {
            let d = if l.doc() < target { l.seek(target) } else { l.doc() };
            if d != target {
                target = d;
                all = false;
                break;
            }
        }
        if !all {
            continue;
        }
        if keep(target) {
            // The word with the fewest places in this span leads. The places of another word are read when it is
            // asked, and not at all once no start is left: as Tantivy's phrase does. Reading the places of every
            // word of every span that has all the words was 39% of a count (F214).
            places.iter_mut().for_each(Vec::clear);
            let first = (0..part.words.len()).min_by_key(|i| lists[part.of[*i]].term_freq()).expect("a phrase has words");
            let (o0, u0) = (part.words[first].0, part.of[first]);
            if !read_places(&mut lists[u0], &mut places[u0], room) {
                return Ok(false);
            }
            starts.clear();
            if !room(&mut starts, places[u0].len()) {
                return Ok(false);
            }
            starts.extend(places[u0].iter().filter_map(|q| q.checked_sub(o0)));
            for ((o, _), u) in part.words.iter().zip(&part.of) {
                if starts.is_empty() {
                    break;
                }
                if !read_places(&mut lists[*u], &mut places[*u], room) {
                    return Ok(false);
                }
                starts.retain(|s| places[*u].binary_search(&(s + o)).is_ok());
            }
            if !starts.is_empty() && !found(target, &starts) {
                return Ok(true);
            }
        }
        target = lists[lead].advance();
    }
    Ok(true)
}

/// The places of a word in the span its list is at, read once for the span (a word in a span has a place: an empty
/// list of places is one not read yet). `room` reserves before the list grows. False: no room.
fn read_places(list: &mut SegmentPostings, places: &mut Vec<u32>, room: &mut dyn FnMut(&mut Vec<u32>, usize) -> bool) -> bool {
    if places.is_empty() {
        if !room(places, list.term_freq() as usize) {
            return false;
        }
        list.positions(places);
    }
    true
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    /// A review of bae66db7: C merged one span into a list of 60 of a segment of 3,000 spans, and the list doubled
    /// to 480 bytes, where the bits of the segment are 376 (D715: a list takes fewer bytes than the bits).
    #[test]
    fn a_merged_list_takes_fewer_bytes_than_the_bits() {
        let state = ReaderState::default();
        let mut found = Found::Few((0..60).collect()).copy(&state);
        found.merge(&[123], 3_000, &state);
        assert!((0..60).chain([123]).all(|d| found.contains(d)));
        assert!(found.bytes() <= bitset_bytes(3_000), "{} bytes, the bits {}", found.bytes(), bitset_bytes(3_000));
    }

    /// B2 of the review of 2026-12-03: two workers of one call read a request count at the same moment; the count
    /// must never pass its limit (each of them alone fits, both together do not). The same function admits to the
    /// direct count and to the search count.
    #[test]
    fn two_admissions_never_pass_the_limit() {
        for which in [0u8, 1] {
            let count = Arc::new(AtomicUsize::new(0));
            let hook = Arc::new(Admission::new(which, 2));
            let got: Vec<Admit> = std::thread::scope(|s| {
                let hs: Vec<_> = (0..2).map(|_| s.spawn(|| admit(&count, 100, 64, Some(&hook), || true))).collect();
                hs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            assert!(hook.met.load(Relaxed), "the two admissions ran at once");
            assert!(count.load(Relaxed) <= 100 && hook.peak.load(Relaxed) <= 100, "count {} {which}: {got:?}", count.load(Relaxed));
            assert_eq!(got.iter().filter(|a| **a == Admit::Yes).count(), 1, "{got:?}");
        }
    }

    /// The store refuses after the count took its bytes: the count gives them back.
    #[test]
    fn a_refusal_of_the_store_gives_the_count_back() {
        let count = AtomicUsize::new(10);
        assert_eq!(admit(&count, 100, 64, None, || false), Admit::NoRoom);
        assert_eq!(count.load(Relaxed), 10);
    }
}
