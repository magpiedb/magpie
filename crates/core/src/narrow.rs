//! The search inside a filter (ANU-72 build step 3, gate 4b; docs/DESIGN-PIECES.md "Gate 4b"; D188 to D191).
//!
//! A FLAT level of a span filter (`Store::build`): a text of one word or a phrase (`Words`, `Phrase`), at least one
//! KEY (a positive term condition of the same level: the trace id, a session, a user, a name, ...), at most a time
//! range, and nothing else (no `and`, `or`, `not`, `errorText`, `inputText`, `outputText`). Such a level is `Narrow`: in a segment with a recipe
//! (a text with a pointer), when the shortest key's list has `T` documents or fewer (`doc_freq`, one look in the word
//! list, no probe: D189), the DIRECT PATH tests each live document of that list, alone, by today's rule: the other
//! keys by a seek in their lists, the range by the value of `started_at`, each text part by its own word lists (a
//! text with no pointer) or by `holds` of D on its recipe (a phrase with a pointer), or its list in W (one word with
//! a pointer, I2). Every other segment, and every other shape, is today's whole answer (`whole`: gate 4).
//!
//! The direct path works ONLY through the primitives of prim.rs, each paid BEFORE it runs from the fuel of its call
//! (D190): a primitive that the fuel cannot pay does not start, everything the direct path made for the segment is
//! dropped (its leases first), and `whole` answers it; every later segment of the call takes `whole` with no try.
//! Its memory is reserved in the direct budget of the call (`DIRECT_BUDGET`, apart from the search budget of
//! `whole`, D191). No answer is ever made of parts of both paths. A stop for no room, or for no fuel, is no error;
//! an error (of reading, of damage) is the error of the query.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};

use tantivy::query::{ConstScorer, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{DocId, DocSet, Searcher, SeekDangerResult, SegmentReader, Term, TERMINATED};

use crate::fast::{Ask, DWork, FastWeight, Kind, Meter, Part};
use crate::prim::{self, Cursor, Prim, Tank};
use crate::span::{f, Fields};
use crate::store::ScanState;

/// `T`: a segment takes the direct path when the shortest key's list has this many documents or fewer (D189).
/// `testing::narrow_threshold` sets another number for one store.
pub(crate) const NARROW: u32 = 1_024;
/// `F`: the steps of the direct path of one call (D190). `testing::narrow_fuel` sets another number.
pub(crate) const FUEL: u64 = 1_000_000;

/// The test policy (`testing::narrow`; the default is `ADAPTIVE`).
pub(crate) const ADAPTIVE: u8 = 0;
pub(crate) const DIRECT: u8 = 1;
pub(crate) const WHOLE: u8 = 2;

/// The words of a part that the word check asks for each candidate with a pointer (gate 4c, D301, bounded): the
/// rarest in the field. Each costs a SEEK or two for each candidate (up to 640 steps): a phrase of 253 words asked
/// whole cost 160,000 steps a candidate and stopped a call of the model test for no fuel.
pub(crate) const CHECK_WORDS: usize = 4;

/// The start of the direct path (`testing::narrow_start`, gate 4c; the default is the shorter list, 0).
pub(crate) const START_KEY: u8 = 1;
pub(crate) const START_WORD: u8 = 2;

/// A flat level of a span filter with a text and a key (see the module doc).
pub(crate) struct Narrow {
    pub keys: Vec<Term>,
    /// `from <= started_at < to`.
    pub range: (Option<i64>, Option<i64>),
    /// The text parts: one word or a phrase each.
    pub parts: Vec<Arc<Part>>,
    /// Today's query of the level (gate 4 as built).
    pub whole: Box<dyn Query>,
    pub fields: Fields,
    pub state: Arc<ScanState>,
    pub ask: Arc<Ask>,
}

impl Clone for Narrow {
    fn clone(&self) -> Narrow {
        Narrow { keys: self.keys.clone(), range: self.range, parts: self.parts.clone(), whole: self.whole.box_clone(), fields: self.fields, state: self.state.clone(), ask: self.ask.clone() }
    }
}

impl std::fmt::Debug for Narrow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Narrow({:?}, {:?})", self.keys, self.whole)
    }
}

impl Query for Narrow {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        // The prune of the kept parts, once for each query (D195): the unheld parts of segments that left this
        // query's searcher go.
        if let Some(s) = scoring.searcher() {
            self.state.reader.prune(s);
        }
        Ok(Box::new(NarrowWeight { whole: self.whole.weight(scoring)?, searcher: scoring.searcher().cloned(), fast: self.parts.iter().map(|_| OnceLock::new()).collect(), n: self.clone() }))
    }
}

struct NarrowWeight {
    n: Narrow,
    whole: Box<dyn Weight>,
    searcher: Option<Searcher>,
    /// For each part, its fast search with no weights of its own (for `holds`), made when first needed.
    fast: Vec<OnceLock<FastWeight>>,
}

/// Why the direct path stopped.
pub(crate) enum Stop {
    Fuel,
    Room,
}

/// What the choice and the direct path give a segment.
enum Outcome {
    /// The answers of the direct path, and the lease of their list.
    Docs((Vec<DocId>, crate::fast::Lease)),
    /// A key is not in the segment: no answer (as `whole`).
    Empty,
    /// The shortest key's list is longer than `T`: `whole` answers, nothing was made.
    Whole,
    Stopped(Stop),
}

pub(crate) type Go<T> = Result<T, Stop>;

impl NarrowWeight {
    fn reader(&self) -> &crate::fast::ReaderState {
        &self.n.state.reader
    }

    fn fast(&self, i: usize, searcher: &Searcher) -> &FastWeight {
        self.fast[i].get_or_init(|| FastWeight::bare(self.n.parts[i].clone(), self.n.fields, searcher.clone(), self.n.state.clone()))
    }

    /// The answer of a segment. None: `whole` answers it.
    fn answer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Option<Box<dyn Scorer>>> {
        let Some(searcher) = &self.searcher else { return Ok(None) };
        let policy = self.reader().narrow.load(Relaxed);
        if policy == WHOLE {
            return Ok(None);
        }
        // The fuel of the call is out: the whole answer, before any other work (D195).
        if self.n.ask.out.load(Relaxed) && policy != DIRECT {
            self.reader().count(crate::fast::N_NO_TRY, 1);
            return Ok(None);
        }
        let spent = self.n.ask.fuel.spent();
        // 1. No recipe in either text field: today's answer (every segment of a store with no pieces). A peek at the
        // kept columns, else (a cold segment) the header of the recipe column, paid from the call's fuel BEFORE it is
        // read (the re-review of 2026-12-03, MAJOR 2); nothing is made. No fuel: the stop for no fuel. A layout the
        // preflight declines: the whole answer.
        let mut tank = Tank::new(self.n.ask.fuel.clone());
        let mut recipe = Some(false);
        for which in 0..2 {
            recipe = crate::fast::has_recipe(self.reader(), seg, which, &mut tank)?;
            if recipe != Some(false) {
                break;
            }
        }
        let out = match recipe {
            Some(false) => return Ok(None),
            None if !tank.failed() => return Ok(None),
            None => Ok(Outcome::Stopped(Stop::Fuel)),
            Some(true) => {
                crate::fast::pin_room(&self.n.ask, searcher.segment_readers().len());
                crate::store::testing::IN_DIRECT.with(|c| c.set(true));
                let out = self.choose_and_test(seg, searcher, tank);
                crate::store::testing::IN_DIRECT.with(|c| c.set(false));
                out
            }
        };
        self.reader().count(crate::fast::N_STEPS, self.n.ask.fuel.spent().saturating_sub(spent));
        match out? {
            Outcome::Docs((docs, lease)) => {
                self.reader().count(crate::fast::N_DIRECT, 1);
                let scorer = Box::new(ConstScorer::new(Listed { docs, at: 0, _lease: lease }, boost));
                crate::fast::hold(self.reader());
                Ok(Some(scorer))
            }
            Outcome::Empty => Ok(Some(Box::new(EmptyScorer))),
            Outcome::Whole => Ok(None),
            Outcome::Stopped(stop) => {
                let (count, what) = match stop {
                    Stop::Fuel => {
                        // Nothing is made after a stop (D190's bound: the whole answer and at most F steps; the
                        // review of `cef2d4c`, M2): a part that the direct path could not pay is made by a later
                        // call that can.
                        self.n.ask.out.store(true, Relaxed);
                        (crate::fast::N_NO_FUEL, "no fuel")
                    }
                    Stop::Room => (crate::fast::N_NO_ROOM, "no room"),
                };
                self.reader().count(count, 1);
                if policy == DIRECT {
                    return Err(tantivy::TantivyError::InternalError(format!("the direct path stopped ({what}), and the test policy Direct has no fallback")));
                }
                Ok(None)
            }
        }
    }

    /// The choice (D189) and the direct path (`tank`: the call's fuel, which paid the check of the recipes).
    fn choose_and_test(&self, seg: &SegmentReader, searcher: &Searcher, tank: Tank) -> tantivy::Result<Outcome> {
        let reader = self.reader();
        let fw = self.fast(0, searcher);
        let mut m = Meter { lease: fw.direct_lease(), tank, direct: true, done: 0, charged: 0, over: 0 };
        // 2. The choice: one LOOK for each key; the shortest list (its list reserved before it is made).
        let mut keys = Vec::new();
        if !fw.room(&mut m, &mut keys, self.n.keys.len()) {
            return Ok(Outcome::Stopped(stop_of(&m)));
        }
        for key in &self.n.keys {
            if !m.pay(Prim::Look, prim::look(key.serialized_value_bytes().len())) {
                return Ok(Outcome::Stopped(Stop::Fuel));
            }
            match seg.inverted_index(key.field())?.get_term_info(key)? {
                None => return Ok(Outcome::Empty),
                Some(info) => keys.push((key, info)),
            }
        }
        keys.sort_by_key(|(_, info)| info.doc_freq);
        let t = match reader.narrow_t.load(Relaxed) {
            0 => NARROW,
            n => n,
        };
        let k = keys[0].1.doc_freq as u64;
        // The term infos of the words of the parts, one LOOK each when first needed: the choice, the cursors, the
        // word check and the anchor share them (no word is looked up twice in a segment).
        let mut infos: Infos = Vec::new();
        if !fw.room(&mut m, &mut infos, self.n.parts.len()) {
            return Ok(Outcome::Stopped(stop_of(&m)));
        }
        for part in &self.n.parts {
            let mut v = Vec::new();
            if !fw.room(&mut m, &mut v, part.uniq.len()) {
                return Ok(Outcome::Stopped(stop_of(&m)));
            }
            v.resize(part.uniq.len(), [None, None, None, None]);
            infos.push(v);
        }
        // 2b. The start (gate 4c, D300, bounded): the rarest required word `u` of the parts, by `c(u)`, the length of
        // its four lists (the text field and W, input and output: four LOOKs), when it is shorter than the key's list.
        // The LOOKs are made only when they are fewer than the key's candidates (`4 × words < k`), or when a test
        // forces the word. Every answer of the level has each word of each part in a list of a field that holds it
        // (I2), so the union of the four lists of `u` holds every answer.
        let forced = reader.narrow_start.load(Relaxed);
        let words: usize = self.n.parts.iter().map(|p| p.uniq.len()).sum();
        let mut word: Option<(usize, usize, u64)> = None;
        if forced == START_WORD || (forced != START_KEY && (4 * words as u64) < k) {
            for (pi, part) in self.n.parts.iter().enumerate() {
                for u in 0..part.uniq.len() {
                    let mut c = 0;
                    for slot in 0..4 {
                        match term_info(&mut infos[pi], self, seg, part, u, slot, &mut m)? {
                            Ok(info) => c += info.map_or(0, |i| i.doc_freq as u64),
                            Err(s) => return Ok(Outcome::Stopped(s)),
                        }
                    }
                    if word.is_none_or(|w| c < w.2) {
                        word = Some((pi, u, c));
                    }
                }
            }
        }
        let start = match word {
            // The word is in no list of the segment: no span of it holds the part, so no answer (as `whole`).
            Some((.., 0)) => return Ok(Outcome::Empty),
            Some(w) if forced == START_WORD || w.2 < k => Some(w),
            _ => None,
        };
        if start.map_or(k, |w| w.2) > t as u64 && reader.narrow.load(Relaxed) != DIRECT {
            reader.count(crate::fast::N_WHOLE, 1);
            return Ok(Outcome::Whole);
        }
        let out = self.direct(seg, searcher, &keys, start, &mut infos, &mut m)?;
        reader.count(crate::fast::N_OVER, m.over);
        Ok(match out {
            Ok(docs) => Outcome::Docs(docs),
            Err(s) => Outcome::Stopped(s),
        })
    }

    /// 3. THE DIRECT PATH of a segment (point 2 of the design): the candidates, the other keys, the range, each part.
    /// `start`: the word start of D300 (part, word, `c`), or None: the shortest key.
    fn direct(&self, seg: &SegmentReader, searcher: &Searcher, keys: &[(&Term, tantivy::postings::TermInfo)], start: Option<(usize, usize, u64)>, infos: &mut Infos, m: &mut Meter) -> tantivy::Result<Go<(Vec<DocId>, crate::fast::Lease)>> {
        let reader = self.reader();
        let fw = self.fast(0, searcher);
        let alive = |d: DocId| !seg.is_deleted(d);
        let mut cands: Vec<DocId> = Vec::new();
        // For the word start: for each candidate, bit `which` when the word is in a list of that text field.
        let mut bits: Vec<u8> = Vec::new();
        match start {
            None => {
                // The candidates: a WALK of the shortest key's list (its live documents, in order).
                let (k0, info0) = &keys[0];
                // The walk's cursor (its blocks) and the candidates, reserved before.
                if !fw.grow_cursor(m) || !fw.room(m, &mut cands, info0.doc_freq as usize) {
                    return Ok(Err(stop_of(m)));
                }
                if prim::walk_list(&*seg.inverted_index(k0.field())?, info0, alive, &mut cands, &mut m.tank)?.is_none() {
                    return Ok(Err(Stop::Fuel));
                }
            }
            Some((pi, u, _)) => {
                // The word start (D300): a WALK of each of the four lists of the word (live documents), then their
                // UNION: each document once, with the bits of the fields whose lists have it. Reserved before.
                reader.count(crate::fast::N_WORD_START, 1);
                let mut lists: Vec<Vec<DocId>> = Vec::new();
                if !fw.room(m, &mut lists, 4) {
                    return Ok(Err(stop_of(m)));
                }
                let mut bit_of = [0u8; 4];
                for slot in 0..4 {
                    let info = match term_info(&mut infos[pi], self, seg, &self.n.parts[pi], u, slot, m)? {
                        Ok(i) => i,
                        Err(s) => return Ok(Err(s)),
                    };
                    let Some(info) = info else { continue };
                    let mut l: Vec<DocId> = Vec::new();
                    // The walk's cursor (its blocks) and the list, reserved before (as the walk of the key).
                    if !fw.grow_cursor(m) || !fw.room(m, &mut l, info.doc_freq as usize) {
                        return Ok(Err(stop_of(m)));
                    }
                    if prim::walk_list(&*seg.inverted_index(list_field(&self.n.fields, slot))?, &info, alive, &mut l, &mut m.tank)?.is_none() {
                        return Ok(Err(Stop::Fuel));
                    }
                    bit_of[lists.len()] = 1 << (slot / 2);
                    lists.push(l);
                }
                let total: usize = lists.iter().map(Vec::len).sum();
                if !fw.room(m, &mut cands, total) || !fw.room(m, &mut bits, total) {
                    return Ok(Err(stop_of(m)));
                }
                if !m.pay(Prim::Union, prim::union(total)) {
                    return Ok(Err(Stop::Fuel));
                }
                let from = m.done;
                prim::union_lists(&lists, &bit_of, &mut cands, &mut bits, &mut m.done);
                m.within(prim::union(total), from);
                reader.count(crate::fast::N_WORD_CANDS, cands.len() as u64);
            }
        }
        // Each other key: a cursor on its list, a SEEK to each candidate (they only go forward). From the word start,
        // EVERY key (the shortest too: it is no longer the source).
        for (key, info) in &keys[usize::from(start.is_none())..] {
            let inv = seg.inverted_index(key.field())?;
            let mut keep: Vec<bool> = Vec::new();
            if !fw.grow_cursor(m) || !fw.room(m, &mut keep, cands.len()) {
                return Ok(Err(stop_of(m)));
            }
            let Some(mut c) = Cursor::open(&inv, info, false, None, &mut m.tank)? else { return Ok(Err(Stop::Fuel)) };
            for &d in &cands {
                match c.seek(d, &mut m.tank) {
                    None => return Ok(Err(Stop::Fuel)),
                    Some(x) => keep.push(x == d),
                }
            }
            retain(&mut cands, &mut bits, &keep);
        }
        // The range: the VALUE of `started_at` of each candidate, `from <= v < to` (every span has one).
        let Some(cols) = fw.cols_metered(seg, &mut m.tank)? else { return Ok(Err(stop_of(m))) };
        if self.n.range != (None, None) {
            let (from, to) = self.n.range;
            let mut keep: Vec<bool> = Vec::new();
            if !fw.room(m, &mut keep, cands.len()) {
                return Ok(Err(stop_of(m)));
            }
            for &d in &cands {
                if !m.pay(Prim::Value, prim::VALUE) {
                    return Ok(Err(Stop::Fuel));
                }
                let v = cols.time.first(d);
                keep.push(v.is_some_and(|v| from.is_none_or(|a| v >= a) && to.is_none_or(|b| v < b)));
            }
            retain(&mut cands, &mut bits, &keep);
        }
        // The trace id of a candidate: the text of a trace key, or TEXT of its ordinal (KEYS once: the longest id).
        let trace_key: Option<String> = match keys.iter().find(|(k, _)| k.field() == self.n.fields.trace_id) {
            None => None,
            Some((k, _)) => {
                // Its bytes reserved before the copy is made.
                let value = k.value();
                let Some(t) = value.as_str() else { return Err(tantivy::TantivyError::InternalError("a trace id that is not text".into())) };
                if !fw.grow(m, t.len()) {
                    return Ok(Err(stop_of(m)));
                }
                Some(t.to_string())
            }
        };
        let mut ids = Ids::direct();
        // 4. Each part, on the candidates left: a part holds when its input or its output holds.
        for (pi, part) in self.n.parts.iter().enumerate() {
            if cands.is_empty() {
                break;
            }
            let fwp = self.fast(pi, searcher);
            let mut pass: Vec<bool> = Vec::new();
            if !fwp.room(m, &mut pass, cands.len()) {
                return Ok(Err(stop_of(m)));
            }
            pass.resize(cands.len(), false);
            let mut work: Option<DWork> = None;
            // The word of the word start, when it is of this part: its bits say in which fields it is.
            let known = start.filter(|w| w.0 == pi).map(|w| w.1);
            for which in 0..2 {
                let mut lists = match Lists::new(part, fwp, &mut infos[pi], m) {
                    Ok(l) => l,
                    Err(s) => return Ok(Err(s)),
                };
                for (ci, &d) in cands.iter().enumerate() {
                    if pass[ci] {
                        continue;
                    }
                    reader.count(crate::fast::N_TESTED, (which == 0) as u64);
                    // D300: the word is in no list of this field of the candidate, so the part does not hold in it.
                    if known.is_some() && bits[ci] & (1 << which) == 0 {
                        reader.count(crate::fast::N_BITS_SKIP, 1);
                        continue;
                    }
                    // A pointer in the field: a recipe that is not its own run (D150). VALUES of r and p.
                    let (r, p) = (&cols.r[which], &cols.p[which]);
                    // The offsets of each column, paid before they are read (B3 of the review of 2026-12-03).
                    if !m.pay(Prim::Offsets, prim::OFFSETS) {
                        return Ok(Err(Stop::Fuel));
                    }
                    m.tank.read(prim::READ_OFFSETS);
                    let nr = r.index.value_row_ids(d).len();
                    if !m.pay(Prim::Offsets, prim::OFFSETS) {
                        return Ok(Err(Stop::Fuel));
                    }
                    m.tank.read(prim::READ_OFFSETS);
                    let np = p.index.value_row_ids(d).len();
                    if !m.pay(Prim::Values, prim::values(nr) + prim::values(np)) {
                        return Ok(Err(Stop::Fuel));
                    }
                    let pointer = nr > 0 && !r.values_for_doc(d).eq(p.values_for_doc(d));
                    let holds = match (&part.kind, pointer) {
                        (Kind::Word, _) => match lists.word(self, seg, which, d, pointer, m)? {
                            Ok(x) => x,
                            Err(s) => return Ok(Err(s)),
                        },
                        (Kind::Phrase, false) => match lists.phrase(self, seg, which, d, m)? {
                            Ok(x) => x,
                            Err(s) => return Ok(Err(s)),
                        },
                        (Kind::Phrase, true) => {
                            // D301: each word of the part in the own list or the W list of the field first, before
                            // the recipe, the trace id, the owner map, the anchor index and `holds`.
                            match lists.words_in(self, seg, which, d, known, m)? {
                                Ok(true) => {}
                                Ok(false) => {
                                    reader.count(crate::fast::N_CHECK_NO, 1);
                                    continue;
                                }
                                Err(s) => return Ok(Err(s)),
                            }
                            reader.count(crate::fast::N_HOLDS, 1);
                            // The recipe in packed runs (never expanded), the trace id and the hour.
                            let mut runs: Vec<u64> = Vec::new();
                            if !fwp.room(m, &mut runs, nr) {
                                return Ok(Err(stop_of(m)));
                            }
                            runs.extend(r.values_for_doc(d));
                            let id: &str = match trace_key.as_deref() {
                                Some(t) => t,
                                None => match ids.of(fwp, seg, d, m)? {
                                    Ok(x) => x,
                                    Err(s) => return Ok(Err(s)),
                                },
                            };
                            if !m.pay(Prim::Value, prim::VALUE) {
                                return Ok(Err(Stop::Fuel));
                            }
                            let hour = cols.time.first(d).unwrap_or_default().div_euclid(crate::rollup::HOUR_MS);
                            let anchor = match lists.anchor(self, seg, which, m)? {
                                Ok(a) => a,
                                Err(s) => return Ok(Err(s)),
                            };
                            let w = match &mut work {
                                Some(w) => w,
                                None => work.insert(DWork::new(Meter { lease: fwp.direct_lease(), tank: Tank::new(self.n.ask.fuel.clone()), direct: true, done: 0, charged: 0, over: 0 })),
                            };
                            match fwp.holds(w, id, hour, &runs, anchor)? {
                                Some(x) => x,
                                None => return Ok(Err(stop_of(&w.meter))),
                            }
                        }
                        (Kind::Within(_), _) => return Err(tantivy::TantivyError::InternalError("a contains or prefix in the direct path".into())),
                    };
                    pass[ci] = holds;
                }
            }
            if let Some(w) = &work {
                reader.count(crate::fast::N_OVER, w.meter.over);
            }
            let before = cands.len();
            retain(&mut cands, &mut bits, &pass);
            reader.count(crate::fast::N_NO, (before - cands.len()) as u64);
        }
        reader.count(crate::fast::N_YES, cands.len() as u64);
        // The list of answers outlives the work of the segment: its bytes go with it to the scorer.
        let lease = m.lease.split(cands.capacity() * std::mem::size_of::<DocId>());
        Ok(Ok((cands, lease)))
    }
}

/// The answers of the direct path of a segment, in order (no bit set of the segment: D188), with the lease of their
/// list: counted while the scorer lives (B1 of the review of 2026-12-03).
struct Listed {
    docs: Vec<DocId>,
    at: usize,
    _lease: crate::fast::Lease,
}

impl DocSet for Listed {
    fn advance(&mut self) -> DocId {
        self.at += 1;
        self.doc()
    }

    fn doc(&self) -> DocId {
        self.docs.get(self.at).copied().unwrap_or(TERMINATED)
    }

    fn size_hint(&self) -> u32 {
        self.docs.len() as u32
    }
}

/// The stop of a meter: no fuel when its tank could not pay, else no room.
fn stop_of(m: &Meter) -> Stop {
    if m.tank.failed() {
        Stop::Fuel
    } else {
        Stop::Room
    }
}

/// The trace ids of a segment's candidates, by their ordinals in the column (TEXT by the largest block). For the
/// direct path (`direct`), and for the whole answer of gate 4 (`whole`: a free meter on the search budget of the
/// call).
pub(crate) struct Ids {
    /// The direct path: the kept column is MADE when the reader state has none (paid by the call). The whole answer
    /// (false) makes none (D190's bound): it takes a kept column that exists, else opens the column for its query,
    /// reserved by the preflight.
    make: bool,
    /// The column `trace_id` of the segment, kept in the reader state (gate 4c, D302): its look-up, open and the walk
    /// of its dictionary's blocks are paid once for the life of the segment, not for each call.
    kept: Option<Arc<crate::fast::TraceIds>>,
    /// A layout the preflight of D302 declined: the column opened for this call only, its open charged by its bytes
    /// (the way of gate 4b).
    col: Option<tantivy::columnar::StrColumn>,
    /// The blocks of its dictionary, from their headers (`prim::dict_blocks`): (the largest once decompressed, their
    /// count). From the kept column, or read once for the call before the first text of an ordinal.
    blocks: Option<(u64, u64)>,
    known: std::collections::HashMap<u64, String>,
}

impl Ids {
    fn direct() -> Ids {
        Ids { make: true, kept: None, col: None, blocks: None, known: std::collections::HashMap::new() }
    }

    /// For the whole answer (fast.rs `long`).
    pub(crate) fn whole() -> Ids {
        Ids { make: false, ..Ids::direct() }
    }

    /// The id of the trace of document `d` ("" when it has none). A stop: no fuel or no room.
    pub(crate) fn of(&mut self, fw: &FastWeight, seg: &SegmentReader, d: DocId, m: &mut Meter) -> tantivy::Result<Go<&str>> {
        if self.kept.is_none() && self.col.is_none() {
            let kept = match self.make {
                true => {
                    let mut declined = false;
                    match fw.ids_metered(seg, &mut m.tank, &mut declined)? {
                        Some(k) => Some(k),
                        None if declined => None,
                        None => return Ok(Err(stop_of(m))),
                    }
                }
                false => fw.ids_kept(seg),
            };
            if let Some(k) = kept {
                // The buffer that each text decompresses its block into and the zstd context of the decode
                // (Tantivy's, one at a time, made in each call; D302 version 2 (c)): reserved once for the call,
                // as when the column was opened for the call.
                if !fw.grow(m, k.blocks.0 as usize + crate::fast::ZSTD_DCTX_BYTES) {
                    return Ok(Err(stop_of(m)));
                }
                self.blocks = Some(k.blocks);
                self.kept = Some(k);
            }
        }
        if self.kept.is_none() && self.col.is_none() {
            // The column found by its name in the directory (paid before: B3 of the review of 2026-12-03), then
            // opened from that handle (no second look-up), its open paid by its bytes.
            if !m.pay(Prim::Directory, prim::directory(f::TRACE_ID.len())) {
                return Ok(Err(Stop::Fuel));
            }
            // Its memory reserved before, as a look of the kept columns (`make_cols`): the decoded block of the
            // directory and its list of ranges (the re-plant of 2026-12-04: 5,866 bytes made with no room), then
            // the reader objects of the open column.
            if !fw.grow(m, crate::fast::LOOK_BYTES + crate::fast::READER_BYTES) {
                return Ok(Err(stop_of(m)));
            }
            m.tank.read(prim::READ_DIRECTORY);
            let handle = seg.fast_fields().dynamic_column_handles(f::TRACE_ID)?.into_iter().find(|h| h.column_type() == tantivy::columnar::ColumnType::Str);
            let Some(handle) = handle else { return Err(tantivy::TantivyError::InternalError("a segment with spans has trace ids".into())) };
            // The whole answer comes here for every segment whose column is not kept: its open is reserved by the
            // preflight of the column (bytes of the file: a record for each block of 512 ordinals when they rise
            // with the documents; the fixed reservation above covers the open of a small segment only). The direct
            // path comes here only for a layout that the preflight declined.
            if !self.make {
                if let Some(look) = crate::fast::look_ids(seg.fast_fields())? {
                    if !fw.grow(m, look.bytes) {
                        return Ok(Err(stop_of(m)));
                    }
                }
            }
            if !m.pay(Prim::ColumnOpen, prim::column_open(handle.num_bytes().get_bytes())) {
                return Ok(Err(Stop::Fuel));
            }
            // A folder whose reads allocate (S3): the open copies the whole column, held for the call (the review of
            // `cef2d4c`, M1).
            if fw.owned_reads() && !fw.grow(m, handle.num_bytes().get_bytes() as usize) {
                return Ok(Err(stop_of(m)));
            }
            let tantivy::columnar::DynamicColumn::Str(col) = handle.open()? else { return Err(tantivy::TantivyError::InternalError("the column of trace ids is not a string column".into())) };
            self.col = Some(col);
        }
        let trace = match (&self.kept, &self.col) {
            (Some(k), _) => &k.col,
            (None, Some(c)) => c,
            (None, None) => unreachable!("opened above"),
        };
        if !m.pay(Prim::Value, prim::VALUE) {
            return Ok(Err(Stop::Fuel));
        }
        let Some(ord) = trace.term_ords(d).next() else { return Ok(Ok("")) };
        if self.known.contains_key(&ord) {
            return Ok(Ok(&self.known[&ord]));
        }
        let (content, blocks) = match self.blocks {
            Some(b) => b,
            None => {
                // The headers of the dictionary's blocks, paid by its bytes before they are read (no entry is read:
                // the KEYS walk of every entry, charged by the compressed bytes, is gone).
                let dict = trace.dictionary();
                if !m.pay(Prim::Blocks, prim::blocks(tantivy::HasLen::len(&dict.sstable_slice) as u64)) {
                    return Ok(Err(Stop::Fuel));
                }
                let b = prim::dict_blocks(dict.sstable_slice.read_bytes()?.as_slice());
                // The buffer that each text decompresses its block into and the zstd context of the decode
                // (Tantivy's, one at a time; D302 version 2 (c)): reserved once.
                if !fw.grow(m, b.0 as usize + crate::fast::ZSTD_DCTX_BYTES) {
                    return Ok(Err(stop_of(m)));
                }
                *self.blocks.insert(b)
            }
        };
        if !m.pay(Prim::Text, prim::text(content, blocks)) {
            return Ok(Err(Stop::Fuel));
        }
        // The text (an id lies in one block) and its entry in the map: reserved before they are made.
        let content = content as usize;
        if !fw.grow(m, content) || !fw.map_entry(m, self.known.len(), self.known.capacity(), std::mem::size_of::<(u64, String)>()) {
            return Ok(Err(stop_of(m)));
        }
        let mut id = String::with_capacity(content);
        trace.ord_to_str(ord, &mut id)?;
        id.shrink_to_fit();
        if !self.make {
            // The whole answer reads the id of every trace of its candidates: each keeps the reservation of what it
            // holds, not of the block it was decoded from.
            drop(m.lease.split(content.saturating_sub(id.capacity())));
        }
        Ok(Ok(self.known.entry(ord).or_insert(id)))
    }
}

/// For each part, for each of its different words, its term info in the four lists `slot` (`2 × which` the text field
/// `which`, `+ 1` its W list): None not looked up yet, Some(None) not in the segment. One LOOK each, once.
type Infos = Vec<Vec<[Option<Option<tantivy::postings::TermInfo>>; 4]>>;

/// The field of list `slot` of `Infos`.
fn list_field(fs: &Fields, slot: usize) -> tantivy::schema::Field {
    match slot % 2 {
        0 => [fs.input, fs.output][slot / 2],
        _ => fs.w[slot / 2],
    }
}

/// The term info of word `u` of `part` in list `slot`, from `infos` (the table of the part), or a LOOK, paid first.
fn term_info(infos: &mut [[Option<Option<tantivy::postings::TermInfo>>; 4]], nw: &NarrowWeight, seg: &SegmentReader, part: &Part, u: usize, slot: usize, m: &mut Meter) -> tantivy::Result<Go<Option<tantivy::postings::TermInfo>>> {
    if let Some(info) = &infos[u][slot] {
        return Ok(Ok(info.clone()));
    }
    let word = &part.uniq[u];
    if !m.pay(Prim::Look, prim::look(word.len())) {
        return Ok(Err(Stop::Fuel));
    }
    // Looked up by its bytes (what `get_term_info` does with a term): no term is made (a term is a buffer).
    let info = seg.inverted_index(list_field(&nw.n.fields, slot))?.terms().get(word.as_bytes())?;
    infos[u][slot] = Some(info.clone());
    Ok(Ok(info))
}

/// Keeps the candidates (and their bits of the word start, when there are) whose mark is true.
fn retain(cands: &mut Vec<DocId>, bits: &mut Vec<u8>, keep: &[bool]) {
    let mut i = 0;
    cands.retain(|_| (keep[i], i += 1).0);
    if !bits.is_empty() {
        let mut i = 0;
        bits.retain(|_| (keep[i], i += 1).0);
    }
}

/// The cursors of one part and one text field in a segment, made when first needed (LOOK, OPEN), and the anchor.
struct Lists<'p> {
    part: &'p Part,
    /// The weight of the part: the budget of the call (every buffer below is reserved before it grows).
    fw: &'p FastWeight,
    /// The term infos of the part's words (`Infos`), shared with the choice and with the other field.
    infos: &'p mut [[Option<Option<tantivy::postings::TermInfo>>; 4]],
    /// For each different word: its cursor in the text field (None: not in the segment), and in W.
    own: Vec<Option<Option<Cursor>>>,
    w: Vec<Option<Option<Cursor>>>,
    places: Vec<Vec<u32>>,
    /// The requirements of the phrase: (offset, word), made once (reserved in `new`), not for each candidate.
    reqs: Vec<(u32, usize)>,
    starts: Vec<u32>,
    anchor: Option<usize>,
    /// The words in the order of the word check (D301): (the length of its two lists in the field, the word).
    order: Option<Vec<(u32, usize)>>,
}

impl<'p> Lists<'p> {
    /// The lists of a part in one field: their slots (a cursor in each, for each different word, in the text field
    /// and in W), the places of each word and the requirements of the phrase, RESERVED before they are made (the
    /// re-review of 2026-12-03: a phrase of 3,000 absent words made 5.6 MB of slots twice with no reservation).
    /// Err: no room or no fuel (the exact fallback answers).
    fn new(part: &'p Part, fw: &'p FastWeight, infos: &'p mut [[Option<Option<tantivy::postings::TermInfo>>; 4]], m: &mut Meter) -> Go<Lists<'p>> {
        let n = part.uniq.len();
        let bytes = n
            .checked_mul(2 * std::mem::size_of::<Option<Option<Cursor>>>() + std::mem::size_of::<Vec<u32>>())
            .and_then(|b| b.checked_add(part.words.len().checked_mul(std::mem::size_of::<(u32, usize)>())?));
        if !bytes.is_some_and(|b| fw.grow(m, b)) {
            return Err(stop_of(m));
        }
        // Their setup paid before it runs (the gate 4c review, finding 1): one GROW step for each slot made.
        if !m.pay(Prim::Grow, prim::grow(3 * n + part.words.len())) {
            return Err(Stop::Fuel);
        }
        let (mut own, mut w, mut places, mut reqs) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(part.words.len()));
        own.resize_with(n, || None);
        w.resize_with(n, || None);
        places.resize_with(n, Vec::new);
        reqs.extend(part.words.iter().zip(&part.of).map(|((o, _), u)| (*o, *u)));
        Ok(Lists { part, fw, infos, own, w, places, reqs, starts: Vec::new(), anchor: None, order: None })
    }

    /// The cursor of word `u` in list `list` of field `which` (0: the text field, with positions for a phrase; 1: its
    /// W list, no frequencies), opened once (LOOK from the table, OPEN).
    fn cursor(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, u: usize, list: usize, m: &mut Meter) -> tantivy::Result<Go<Option<&mut Cursor>>> {
        if [&self.own, &self.w][list][u].is_none() {
            let slot = 2 * which + list;
            let info = match term_info(self.infos, nw, seg, self.part, u, slot, m)? {
                Ok(i) => i,
                Err(s) => return Ok(Err(s)),
            };
            let field = list_field(&nw.n.fields, slot);
            let positions = list == 0 && matches!(self.part.kind, Kind::Phrase);
            let c = match info {
                None => None,
                Some(info) => {
                    let inv = seg.inverted_index(field)?;
                    let blocks = match positions {
                        true => match crate::fast::pos_blocks(&nw.n.ask, nw.reader(), nw.searcher.as_ref().expect("a searcher").index(), seg, &nw.n.fields, field, &info, m)? {
                            Some(b) => Some(b),
                            None => return Ok(Err(stop_of(m))),
                        },
                        false => None,
                    };
                    if !self.fw.grow_cursor(m) {
                        return Ok(Err(stop_of(m)));
                    }
                    let Some(c) = Cursor::open(&inv, &info, positions, blocks, &mut m.tank)? else { return Ok(Err(Stop::Fuel)) };
                    nw.reader().count(crate::fast::N_CURSORS, 1);
                    Some(c)
                }
            };
            [&mut self.own, &mut self.w][list][u] = Some(c);
        }
        Ok(Ok([&mut self.own, &mut self.w][list][u].as_mut().and_then(|c| c.as_mut())))
    }

    /// Is the cursor of word `u` in list `list` on document `d` (a SEEK)?
    fn has(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, u: usize, list: usize, d: DocId, m: &mut Meter) -> tantivy::Result<Go<bool>> {
        let c = match self.cursor(nw, seg, which, u, list, m)? {
            Ok(c) => c,
            Err(s) => return Ok(Err(s)),
        };
        let Some(c) = c else { return Ok(Ok(false)) };
        Ok(match c.seek(d, &mut m.tank) {
            None => Err(Stop::Fuel),
            Some(x) => Ok(x == d),
        })
    }

    /// One word: a SEEK in its own list, or (a text with a pointer) in its W list (I2).
    fn word(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, d: DocId, pointer: bool, m: &mut Meter) -> tantivy::Result<Go<bool>> {
        for list in 0..1 + usize::from(pointer) {
            match self.has(nw, seg, which, 0, list, d, m)? {
                Ok(true) => return Ok(Ok(true)),
                Ok(false) => {}
                Err(s) => return Ok(Err(s)),
            }
        }
        Ok(Ok(false))
    }

    /// D301, the word check of a text with a pointer: the `CHECK_WORDS` rarest words the part requires in this field
    /// (the lengths of the two lists, the LOOKs of the anchor) are each in the candidate's own list of the field or
    /// in its W list (I2: the words of its pointers are in W), a SEEK on each (the cursors of the segment and field go
    /// forward with the candidates). `known`: a word that the word start found in a list of this field (not asked
    /// again). False: a word is in neither, and the field does not hold (no recipe, trace id, owner map, anchor index
    /// or `holds` is made). A necessary condition only: `holds` decides the rest.
    fn words_in(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, d: DocId, known: Option<usize>, m: &mut Meter) -> tantivy::Result<Go<bool>> {
        if self.order.is_none() {
            let n = self.part.uniq.len();
            let mut order: Vec<(u32, usize)> = Vec::new();
            if !self.fw.room(m, &mut order, n) {
                return Ok(Err(stop_of(m)));
            }
            for u in 0..n {
                match self.freq(nw, seg, which, u, m)? {
                    Ok(f) => order.push((f, u)),
                    Err(s) => return Ok(Err(s)),
                }
            }
            if !m.pay(Prim::Sort, prim::sort(n)) {
                return Ok(Err(Stop::Fuel));
            }
            let from = m.done;
            prim::sort_by_key(&mut order, &mut m.done, |x| *x);
            m.within(prim::sort(n), from);
            self.order = Some(order);
        }
        let mut asked = 0;
        for i in 0..self.part.uniq.len() {
            let u = self.order.as_ref().expect("made above")[i].1;
            if known == Some(u) {
                continue;
            }
            if asked == CHECK_WORDS {
                break;
            }
            asked += 1;
            let mut found = false;
            for list in 0..2 {
                match self.has(nw, seg, which, u, list, d, m)? {
                    Ok(true) => {
                        found = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(s) => return Ok(Err(s)),
                }
            }
            if !found {
                return Ok(Ok(false));
            }
        }
        Ok(Ok(true))
    }

    /// The documents of word `u` in the field and in its W list (`doc_freq`, from the table).
    fn freq(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, u: usize, m: &mut Meter) -> tantivy::Result<Go<u32>> {
        let mut n = 0;
        for list in 0..2 {
            match term_info(self.infos, nw, seg, self.part, u, 2 * which + list, m)? {
                Ok(info) => n += info.map_or(0, |t| t.doc_freq),
                Err(s) => return Ok(Err(s)),
            }
        }
        Ok(Ok(n))
    }

    /// A phrase in a text with no pointer: a SEEK in each word's list, the POSITIONS of each, MATCH (today's rule).
    fn phrase(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, d: DocId, m: &mut Meter) -> tantivy::Result<Go<bool>> {
        for u in 0..self.part.uniq.len() {
            match self.has(nw, seg, which, u, 0, d, m)? {
                Ok(true) => {}
                Ok(false) => return Ok(Ok(false)),
                Err(s) => return Ok(Err(s)),
            }
        }
        for u in 0..self.part.uniq.len() {
            let c = self.own[u].as_mut().and_then(|c| c.as_mut()).expect("a cursor on the document");
            self.places[u].clear();
            if !self.fw.room(m, &mut self.places[u], c.term_freq() as usize) {
                return Ok(Err(stop_of(m)));
            }
            if c.positions(&mut self.places[u], &mut m.tank).is_none() {
                return Ok(Err(Stop::Fuel));
            }
            nw.reader().count(crate::fast::N_POSITIONS, 1);
        }
        let words = &self.reqs;
        let p_min = words.iter().map(|w| self.places[w.1].len()).min().unwrap_or(0);
        let p_max = self.places.iter().map(Vec::len).max().unwrap_or(0);
        let charge = prim::matching(p_min, words.len(), p_max);
        if !m.pay(Prim::Match, charge) {
            return Ok(Err(Stop::Fuel));
        }
        self.starts.clear();
        if !self.fw.room(m, &mut self.starts, p_min) {
            return Ok(Err(stop_of(m)));
        }
        let from = m.done;
        prim::match_places(&self.reqs, &self.places, &mut self.starts, &mut m.done);
        m.within(charge, from);
        Ok(Ok(!self.starts.is_empty()))
    }

    /// The anchor of a phrase for `holds`: the requirement whose word has the fewest documents in the segment, own
    /// text and W (a LOOK each, once, from the table).
    fn anchor(&mut self, nw: &NarrowWeight, seg: &SegmentReader, which: usize, m: &mut Meter) -> tantivy::Result<Go<usize>> {
        if let Some(a) = self.anchor {
            return Ok(Ok(a));
        }
        for u in 0..self.part.uniq.len() {
            if let Err(s) = self.freq(nw, seg, which, u, m)? {
                return Ok(Err(s));
            }
        }
        let infos = &*self.infos;
        let freq = |u: usize| (0..2).map(|list| infos[u][2 * which + list].clone().flatten().map_or(0, |t| t.doc_freq)).sum::<u32>();
        let a = (0..self.part.words.len()).min_by_key(|i| (freq(self.part.of[*i]), *i)).expect("a phrase has words");
        Ok(Ok(*self.anchor.insert(a)))
    }
}

impl Weight for NarrowWeight {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        match self.answer(seg, boost)? {
            None => self.whole.scorer(seg, boost),
            Some(s) => Ok(s),
        }
    }

    fn scorer_danger(&self, seg: &SegmentReader, target: DocId, boost: tantivy::Score) -> tantivy::Result<(SeekDangerResult, Box<dyn Scorer>)> {
        let Some(mut scorer) = self.answer(seg, boost)? else { return self.whole.scorer_danger(seg, target, boost) };
        let doc = scorer.doc();
        let found = match doc.cmp(&target) {
            std::cmp::Ordering::Less => scorer.seek_danger(target),
            std::cmp::Ordering::Equal => SeekDangerResult::Found,
            std::cmp::Ordering::Greater => SeekDangerResult::SeekLowerBound(doc),
        };
        Ok((found, scorer))
    }

    fn count(&self, seg: &SegmentReader) -> tantivy::Result<u32> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.whole.count(seg) };
        Ok(match seg.alive_bitset() {
            Some(alive) => scorer.count(alive),
            None => scorer.count_including_deleted(),
        })
    }

    fn for_each(&self, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score)) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.whole.for_each(seg, callback) };
        let mut doc = scorer.doc();
        while doc != TERMINATED {
            callback(doc, scorer.score());
            doc = scorer.advance();
        }
        Ok(())
    }

    fn for_each_no_score(&self, seg: &SegmentReader, callback: &mut dyn FnMut(&[DocId])) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.whole.for_each_no_score(seg, callback) };
        let mut docs = Vec::new();
        let mut doc = scorer.doc();
        while doc != TERMINATED {
            docs.push(doc);
            doc = scorer.advance();
        }
        docs.chunks(tantivy::COLLECT_BLOCK_BUFFER_LEN).for_each(|chunk| callback(chunk));
        Ok(())
    }

    fn for_each_pruning(&self, threshold: tantivy::Score, seg: &SegmentReader, callback: &mut dyn FnMut(DocId, tantivy::Score) -> tantivy::Score) -> tantivy::Result<()> {
        let Some(mut scorer) = self.answer(seg, 1.0)? else { return self.whole.for_each_pruning(threshold, seg, callback) };
        let mut threshold = threshold;
        let mut doc = scorer.doc();
        while doc != TERMINATED {
            let score = scorer.score();
            if score > threshold {
                threshold = callback(doc, score);
            }
            doc = scorer.advance();
        }
        Ok(())
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("the search inside a filter", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}
