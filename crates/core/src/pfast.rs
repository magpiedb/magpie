//! Gate 5 steps 2 and 3 (D325, D449 to D453): the fast search of a `contains` or `prefix` of several pieces
//! of at most 9 positions, for the segments and text fields with a recipe.
//!
//! The rule of a match is Tantivy's phrase with a group of words at each requirement (`expand::matches`). The answer
//! of a segment X and text field is gate 4's for a phrase (D185, DESIGN-PIECES 6.3), with groups for words:
//! - A: the matches in X's own text (deleted documents too, D320);
//! - C: the matches in X's stitches (`x_in` / `x_out`: 8 positions on each side of each seam of a text with a
//!   pointer, a slot of 32 positions each), live spans; a match must lie in one slot;
//! - B: for each segment Y whose spans own pieces that X points to, and each of Y's text fields: the matches in
//!   Y's own text of its live spans, as runs of own pieces `lo ..= hi`; a live span of X whose recipe has `lo` and
//!   names `lo ..= hi` one after the other holds the match.
//!
//! A match of at most 9 positions in a text with a pointer lies in its own runs (A), in pieces of one owner that
//! follow each other there and in the text (B), or over a seam, where the stitch holds 8 positions on each side (C):
//! gate 4's proof, where a word of a group is one word (the choice of a word changes no position).
//!
//! THE CELL (step 3; F81's plan "step 2b"). The work of one segment and text field is done ONCE in a call, whoever
//! asks first: the count of the word limit (`expand::walk`: one walk of the own word list, which keeps its words),
//! then ONE match pass over the own text with the kept words. That pass gives A of the field, and for each match in
//! own pieces of a live span it PUSHES B at once: every live span of every segment whose recipe names the pieces of
//! the match gets its bit in the HITS of its segment and field (one bit set for each target field, shared by the
//! cells of the call). So no list of matches is kept (a broad text has millions), an owner's text is matched once
//! and not once for each target, and no word is looked up in another segment's list: a match in an owner's own
//! pieces that a target names is made of words of the target's whole text, so the owner's own words are enough, and
//! a word the target lacks can make no hit. C is one walk of the stitches' word list with each pattern (its words
//! are words of the field's texts: never over the limit) and one match pass there.
//!
//! The answer of X's field: the cell of X (A and C), then every cell of an owner field Y (made now if no one made
//! it), then the hits of X. A cell that cannot be made (no room in the search budget of the call; an owner field
//! whose own words are over the word limit) leaves the field to the scan. Every buffer that grows with the data is
//! reserved in the call's search budget first.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};

use tantivy::index::SegmentId;
use tantivy::postings::TermInfo;
use tantivy::schema::IndexRecordOption;
use tantivy::{BitSet, DocId, DocSet, Searcher, SegmentReader, TERMINATED};

use crate::contains::TANTIVY_LIMIT;
use crate::cut;
use crate::expand::{Budget, Pattern, Walks};
use crate::fast::{Ask, Lease, ReaderState};
use crate::span::Fields;

/// The most positions of a text that this search answers (C: a stitch holds 8 positions on each side of a seam).
pub(crate) const MOST: u32 = 9;

/// The context of one call's search of one text part.
pub(crate) struct Ctx<'a> {
    pub(crate) fs: &'a Fields,
    /// None: a query with no searcher (a delete): cells have A only.
    pub(crate) searcher: Option<&'a Searcher>,
    pub(crate) state: &'a ReaderState,
    pub(crate) ask: &'a Ask,
    pub(crate) walks: &'a Walks,
    /// The test switch of the scan: every field is counted, and a cell has A only (the scan is the reference: it
    /// takes nothing of B and C).
    pub(crate) every: bool,
}

impl Ctx<'_> {
    fn budget(&self) -> Budget<'_> {
        Budget { state: self.state, ask: self.ask }
    }
}

/// What the count of the word limit said about one segment and text field.
pub(crate) enum Verdict {
    /// A requirement takes no word: no span of the field matches.
    Empty,
    Legal,
    /// Over the limit: Tantivy's error text (`contains::limit_error` gives the public message).
    Refused(String),
}

/// The work of one segment and text field in one call.
pub(crate) struct Cell {
    pub(crate) verdict: Verdict,
    /// A: the documents with a match in the own text of the field, deleted ones too; with C when `full`. None: the
    /// kept words or the match pass had no room (today's query answers the own text).
    pub(crate) docs: Option<BitSet>,
    /// A, B (pushed to the hits of every target) and C are all done: the field and its targets can be answered
    /// with no scan.
    full: bool,
    _lease: Lease,
}

/// The spans of one target segment and text field that B found: one bit a document.
struct Hits {
    bits: Vec<AtomicU64>,
    _lease: Lease,
}

enum Slot {
    Making,
    Ready(Arc<Cell>),
}

/// The cells of one text part of one call (both text fields share them), and the hits of its targets.
#[derive(Default)]
pub(crate) struct Cells {
    map: Mutex<HashMap<(SegmentId, u8), Slot>>,
    made: Condvar,
    hits: Mutex<HashMap<(SegmentId, u8), Arc<Hits>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes the slot of a cell out when the thread that makes it fails or panics (the waiters then make it themselves).
struct Making<'a> {
    cells: &'a Cells,
    key: (SegmentId, u8),
    done: bool,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        if !self.done {
            lock(&self.cells.map).remove(&self.key);
        }
        self.cells.made.notify_all();
    }
}

/// A segment whose spans point to pieces that the owner field of a cell may own: what B needs of it.
struct Target<'a> {
    seg: &'a SegmentReader,
    pointed: (u64, u64),
    bits: Arc<crate::fast::Bits>,
    cols: Arc<crate::fast::Cols>,
    pieces: Arc<tantivy::InvertedIndexReader>,
    hits: [Option<Arc<Hits>>; 2],
}

impl Cells {
    /// The cell of text field `which` of `seg`: made by the first that asks, the others wait for it.
    pub(crate) fn cell(&self, c: &Ctx<'_>, p: &Pattern, seg: &SegmentReader, which: usize) -> tantivy::Result<Arc<Cell>> {
        let key = (seg.segment_id(), which as u8);
        let mut m = lock(&self.map);
        loop {
            match m.get(&key) {
                Some(Slot::Ready(c)) => return Ok(c.clone()),
                Some(Slot::Making) => m = self.made.wait(m).unwrap_or_else(|e| e.into_inner()),
                None => break,
            }
        }
        m.insert(key, Slot::Making);
        drop(m);
        let mut making = Making { cells: self, key, done: false };
        let cell = Arc::new(self.make(c, p, seg, which)?);
        lock(&self.map).insert(key, Slot::Ready(cell.clone()));
        making.done = true;
        c.walks.add(crate::expand::CELLS, 1);
        Ok(cell)
    }

    /// The hits of a target field, made at its first hit. None: no room.
    fn hits_of(&self, c: &Ctx<'_>, seg: &SegmentReader, which: usize) -> Option<Arc<Hits>> {
        let mut m = lock(&self.hits);
        if let Some(h) = m.get(&(seg.segment_id(), which as u8)) {
            return Some(h.clone());
        }
        let budget = c.budget();
        let mut lease = budget.lease();
        let words = (seg.max_doc() as usize).div_ceil(64);
        // The bits and their place in the map (a few words for each target field of the call).
        if !budget.grow(&mut lease, words * 8 + 64) {
            return None;
        }
        let mut bits = Vec::new();
        bits.reserve_exact(words);
        bits.resize_with(words, AtomicU64::default);
        let h = Arc::new(Hits { bits, _lease: lease });
        m.insert((seg.segment_id(), which as u8), h.clone());
        Some(h)
    }

    /// The segments of the searcher whose spans point into `own` (the numbers that the spans of an owner segment
    /// own), with what B reads of each. Ok(None): no room for a part of the reader state.
    fn targets<'a>(&self, c: &Ctx<'a>, own: (u64, u64)) -> tantivy::Result<Option<Vec<Target<'a>>>> {
        let Some(searcher) = c.searcher else { return Ok(Some(Vec::new())) };
        let mut out = Vec::new();
        for seg in searcher.segment_readers() {
            let Some(info) = crate::fast::info_of(c.state, c.ask, seg, c.fs)? else { return Ok(None) };
            let Some(pointed) = info.pointed.filter(|p| own.0 <= p.1 && own.1 > p.0) else { continue };
            let Some(bits) = crate::fast::bits_of(c.state, seg, c.fs, pointed)? else { return Ok(None) };
            let Some(cols) = crate::fast::cols_whole(c.ask, c.state, seg)? else { return Ok(None) };
            out.push(Target { seg, pointed, bits, cols, pieces: seg.inverted_index(c.fs.r_piece)?, hits: [None, None] });
        }
        Ok(Some(out))
    }

    fn make(&self, c: &Ctx<'_>, p: &Pattern, seg: &SegmentReader, which: usize) -> tantivy::Result<Cell> {
        let budget = c.budget();
        let field = [c.fs.input, c.fs.output][which];
        let (inv, winv) = (seg.inverted_index(field)?, seg.inverted_index(c.fs.w[which])?);
        let mut lease = budget.lease();
        let not_made = |verdict, lease| Cell { verdict, docs: None, full: false, _lease: lease };
        // B and C are made only where the fast search can answer with them.
        let mut full = !c.every && p.len <= MOST && c.searcher.is_some();
        let info = match full {
            true => crate::fast::info_of(c.state, c.ask, seg, c.fs)?,
            false => None,
        };
        full &= info.is_some();
        // The count (D320, D321): the word limit on the whole text of the field, and the own words it keeps (D323).
        // A field over the limit (D320: the error of this field, where the query reaches it) is still an owner field
        // of B for the spans of other fields that point into it, and its limit is no error of theirs
        // (`the_limit_is_the_targets_alone`): its own words are taken below with no limit, for B alone (D456).
        // The count reads W from the kept list of the words that only W has (D712; with no room: a walk of W), and
        // looks its words up in the stitches' list for C (D713). The list is MADE (a stream of the whole of W) only
        // for a pattern that walks a whole word list anyway. A pattern whose pieces all have a start takes the list
        // when it is there; else it walks the words of W with each start, as before D712 (D717).
        let only = match winv.terms().num_terms() > 0 {
            true if p.any_start() => crate::fast::words_of(c.state, seg, c.fs, which)?,
            true => crate::fast::words_made(c.state, seg, which),
            false => None,
        };
        let xinv = match full && info.as_ref().is_some_and(|i| i.has_x[which]) {
            true => Some(seg.inverted_index(c.fs.x[which])?),
            false => None,
        };
        let mut seams = xinv.as_deref().map(|x| crate::expand::Seams::new(p, x, budget));
        let (plan, refused) = match crate::expand::walk(p, &inv, &winv, only.as_deref(), seams.as_mut(), Some(budget), c.walks) {
            Err(tantivy::TantivyError::InvalidArgument(m)) if m.starts_with(TANTIVY_LIMIT) => (None, Some(m)),
            Err(e) => return Err(e),
            Ok(crate::expand::Walk::Empty) => return Ok(Cell { verdict: Verdict::Empty, docs: None, full: true, _lease: lease }),
            Ok(crate::expand::Walk::Legal(None)) => return Ok(not_made(Verdict::Legal, lease)),
            Ok(crate::expand::Walk::Legal(Some(plan))) => (Some(plan), None),
        };
        drop(only);
        let verdict = || refused.clone().map_or(Verdict::Legal, Verdict::Refused);
        if !budget.grow(&mut lease, crate::expand::bitset_bytes(seg.max_doc())) {
            return Ok(not_made(verdict(), lease));
        }
        let mut docs = BitSet::with_max_value(seg.max_doc());
        let cols = match full {
            true => crate::fast::cols_whole(c.ask, c.state, seg)?,
            false => None,
        };
        full &= cols.is_some();
        // The targets of B: only when spans of this field own pieces.
        let owns = cols.as_ref().is_some_and(|c| c.p[which].values.num_vals() > 0);
        let mut targets = Vec::new();
        if let (true, true, Some(own)) = (full, owns, info.as_ref().and_then(|i| i.own)) {
            match self.targets(c, own)? {
                Some(t) => targets = t,
                None => full = false,
            }
        }
        let push = full && owns && !targets.is_empty();
        // The own words of a field over the limit: one walk of its own list for each group, every word kept (each
        // reserved first: the room of the call is the bound). Only when B needs them.
        let mut beyond: Vec<Vec<TermInfo>> = Vec::new();
        if refused.is_some() {
            if !push || !budget.room(&mut lease, &mut beyond, p.groups) {
                return Ok(not_made(verdict(), lease));
            }
            beyond.resize_with(p.groups, Vec::new);
            c.walks.add(crate::expand::BEYOND, 1);
            for g in 0..p.groups {
                let i = p.group.iter().position(|x| *x == g).expect("a group has a requirement");
                if !crate::expand::takes(p, i, &inv, budget, &mut lease, c.walks, &mut beyond[g])? {
                    return Ok(not_made(verdict(), lease));
                }
            }
        }
        let own_words: &[Vec<TermInfo>] = plan.as_ref().map_or(&beyond, |plan| &plan.own);
        let mut infos: Vec<&[TermInfo]> = Vec::new();
        if !budget.room(&mut lease, &mut infos, own_words.len()) {
            return Ok(not_made(verdict(), lease));
        }
        infos.extend(own_words.iter().map(Vec::as_slice));
        let last = p.len - 1;
        // The buffers of the pass's callback: the own runs and ends of a span, a recipe of a target.
        let mut mine = budget.lease();
        let (mut own, mut ends, mut recipe): (Vec<u64>, Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new(), Vec::new());
        let (mut fits, mut b_spans) = (true, 0u64);
        let all = crate::expand::matches(&inv, seg.max_doc(), &p.offsets, &p.group, &infos, budget, c.walks, |d, starts| {
            docs.insert(d);
            let Some(cols) = cols.as_ref().filter(|_| push && fits) else { return true };
            let (pcol, ocol) = (&cols.p[which], &cols.o[which]);
            if seg.is_deleted(d) || !pcol.index.has_value(d) {
                return true;
            }
            own.clear();
            ends.clear();
            if !budget.room(&mut mine, &mut own, pcol.index.value_row_ids(d).len()) || !budget.room(&mut mine, &mut ends, ocol.index.value_row_ids(d).len()) {
                fits = false;
                return true;
            }
            own.extend(pcol.values_for_doc(d));
            ends.extend(ocol.values_for_doc(d));
            let pieces = own.iter().map(|v| cut::run_of(*v).end - cut::run_of(*v).start).sum::<u64>() as usize;
            let mut before = None;
            for &s in starts {
                let piece = |x: u32| ends.partition_point(|e| (*e >> 1) <= x as u64);
                let (j0, j1) = (piece(s), piece(s + last));
                if j1 >= pieces || ends[j0..j1].iter().any(|e| e & 1 == 1) {
                    continue; // not reached: the guard of `Store::build` keeps a text off a gap
                }
                // The starts are sorted: the matches of one run of pieces follow each other.
                if before == Some((j0, j1)) {
                    continue;
                }
                before = Some((j0, j1));
                let (lo, hi) = (crate::fast::nth(&own, j0), crate::fast::nth(&own, j1));
                for t in targets.iter_mut() {
                    if lo < t.pointed.0 || lo > t.pointed.1 || !t.bits.has(lo) {
                        continue;
                    }
                    // A read that fails: the cell is not full, and the scan (which reads the same files) answers.
                    let mut list = match t.pieces.terms().get(lo.to_be_bytes()).map(|i| i.map(|i| t.pieces.read_postings_from_terminfo(&i, IndexRecordOption::Basic))) {
                        Ok(Some(Ok(list))) => list,
                        Ok(None) => continue,
                        _ => {
                            fits = false;
                            return true;
                        }
                    };
                    while list.doc() != TERMINATED {
                        let x = list.doc();
                        list.advance();
                        if t.seg.is_deleted(x) {
                            continue;
                        }
                        for xwhich in 0..2 {
                            let r = &t.cols.r[xwhich];
                            if r.values.num_vals() == 0 || !r.index.has_value(x) {
                                continue;
                            }
                            if t.hits[xwhich].as_ref().is_some_and(|h| h.bits[(x / 64) as usize].load(Relaxed) >> (x % 64) & 1 == 1) {
                                continue;
                            }
                            recipe.clear();
                            if !budget.room(&mut mine, &mut recipe, r.index.value_row_ids(x).len()) {
                                fits = false;
                                return true;
                            }
                            recipe.extend(r.values_for_doc(x));
                            if !crate::fast::names(&recipe, lo, hi) {
                                continue;
                            }
                            if t.hits[xwhich].is_none() {
                                t.hits[xwhich] = self.hits_of(c, t.seg, xwhich);
                            }
                            let Some(h) = &t.hits[xwhich] else {
                                fits = false;
                                return true;
                            };
                            h.bits[(x / 64) as usize].fetch_or(1 << (x % 64), Relaxed);
                            b_spans += 1;
                        }
                    }
                }
            }
            true
        })?;
        c.walks.add(crate::expand::B_SPANS, b_spans);
        drop(infos);
        drop((mine, plan, beyond));
        if !all {
            return Ok(not_made(verdict(), lease));
        }
        full &= fits;
        // A field over the limit has no answer of its own: the query that reaches it gets its error.
        if let Some(m) = refused {
            return Ok(Cell { verdict: Verdict::Refused(m), docs: None, full, _lease: lease });
        }
        // C: the stitches of the field, with the words that the count found there.
        if let (true, Some(xinv)) = (full, &xinv) {
            full = self.stitches(c, p, seg, xinv, seams.filter(|s| s.whole), &mut docs)?;
        }
        Ok(Cell { verdict: Verdict::Legal, docs: Some(docs), full, _lease: lease })
    }

    /// C: the live spans with a match in the stitches of the field, in one slot, added to `docs`. Ok(false): no room.
    /// `seams`: the words of each pattern in the stitches' list `xinv`, found by the count; None: one walk of the
    /// list for each pattern.
    fn stitches(&self, c: &Ctx<'_>, p: &Pattern, seg: &SegmentReader, xinv: &tantivy::InvertedIndexReader, seams: Option<crate::expand::Seams<'_>>, docs: &mut BitSet) -> tantivy::Result<bool> {
        let budget = c.budget();
        let (mut lists, mut lease) = match seams {
            Some(s) => (s.lists, s.lease),
            None => (Vec::new(), budget.lease()),
        };
        if lists.is_empty() {
            if !budget.room(&mut lease, &mut lists, p.groups) {
                return Ok(false);
            }
            lists.resize_with(p.groups, Vec::new);
            for g in 0..p.groups {
                let i = p.group.iter().position(|x| *x == g).expect("a group has a requirement");
                c.walks.add(crate::expand::X_WALKS, 1);
                if !crate::expand::takes(p, i, xinv, budget, &mut lease, c.walks, &mut lists[g])? {
                    return Ok(false);
                }
                if lists[g].is_empty() {
                    return Ok(true);
                }
            }
        }
        if lists.iter().any(Vec::is_empty) {
            return Ok(true);
        }
        let mut infos: Vec<&[TermInfo]> = Vec::new();
        if !budget.room(&mut lease, &mut infos, lists.len()) {
            return Ok(false);
        }
        infos.extend(lists.iter().map(Vec::as_slice));
        let (slot, last) = (cut::SLOT_POSITIONS, p.len - 1);
        let mut hits = 0;
        let all = crate::expand::matches(xinv, seg.max_doc(), &p.offsets, &p.group, &infos, budget, c.walks, |d, starts| {
            // In one slot: a stitch is 16 positions of a slot of 32, so a match of at most 9 never spans two; kept as
            // a check of the layout.
            if !seg.is_deleted(d) && !docs.contains(d) && starts.iter().any(|s| s / slot == (s + last) / slot) {
                docs.insert(d);
                hits += 1;
            }
            true
        })?;
        c.walks.add(crate::expand::C_SPANS, hits);
        Ok(all)
    }

    /// The answer of field `which` of X from its cell `own` (A and C) and B: the hits that the cells of the owner
    /// fields pushed. None: a cell is not full (no room, or an owner field over the word limit): the scan answers.
    pub(crate) fn answer(&self, c: &Ctx<'_>, p: &Pattern, seg: &SegmentReader, which: usize, own: &Cell) -> tantivy::Result<Option<(BitSet, Lease)>> {
        let (Some(docs), true, Some(searcher)) = (&own.docs, own.full, c.searcher) else { return Ok(None) };
        let budget = c.budget();
        let Some(info) = crate::fast::info_of(c.state, c.ask, seg, c.fs)? else { return Ok(None) };
        let mut lease = budget.lease();
        if !budget.grow(&mut lease, crate::expand::bitset_bytes(seg.max_doc())) {
            return Ok(None);
        }
        let mut found = docs.clone();
        let Some(pointed) = info.pointed else { return Ok(Some((found, lease))) };
        for yseg in searcher.segment_readers() {
            let Some(yinfo) = crate::fast::info_of(c.state, c.ask, yseg, c.fs)? else { return Ok(None) };
            if !yinfo.own.is_some_and(|(a, b)| a <= pointed.1 && b > pointed.0) {
                continue;
            }
            let Some(ycols) = crate::fast::cols_whole(c.ask, c.state, yseg)? else { return Ok(None) };
            for ywhich in 0..2 {
                // A field of Y in which no span owns a piece has no match for B.
                if ycols.p[ywhich].values.num_vals() == 0 {
                    continue;
                }
                if !self.cell(c, p, yseg, ywhich)?.full {
                    return Ok(None);
                }
            }
        }
        if let Some(h) = lock(&self.hits).get(&(seg.segment_id(), which as u8)).cloned() {
            for (i, w) in h.bits.iter().enumerate() {
                let mut bits = w.load(Relaxed);
                while bits != 0 {
                    found.insert(i as DocId * 64 + bits.trailing_zeros());
                    bits &= bits - 1;
                }
            }
        }
        Ok(Some((found, lease)))
    }
}
