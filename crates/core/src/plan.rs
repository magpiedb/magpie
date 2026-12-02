//! The pointer writer (ANU-72 build step 3, change 3b-2; docs/DESIGN-PIECES.md 3.4, 3.5, 5.3): the table of a trace
//! that shares, and the plan of one cut text on the writer thread. The caller's thread cut the text and made the
//! identity of each piece (`prepare_spans`, `CutText`); here, in the order of the queue:
//!
//! 5. each piece by its identity: not in the table of its trace and hour: NEW; in it: a POINTER (the entry gets
//!    POINTED). A hit whose owner's bytes are in memory (a span of the same batch) is compared byte for byte: other
//!    bytes are not a hit (the piece is own, with a fresh number, and is not a target of a pointer).
//! 6. the copy rule (F59, D89): a run of repeats under `COPY_UNDER` bytes, in a text that has other pieces too, stays
//!    own text (copies). A second time of one piece in one text is a pointer to the span itself.
//! 7. the own pieces (new ones and copies) get numbers that follow each other; new pieces go into the table, until
//!    the table of the trace holds `TABLE_LIMIT` entries: then it stops learning (the stop place).
//! 8. glued pairs and seams: two own pieces next to each other are glued (the first gets GLUED); two pointers whose
//!    numbers follow each other are glued when the table says GLUED for the first; every other pair is a seam, and
//!    each seam gets its stitch in this document (`x_in`, `x_out`). For a text with a pointer: one tokenizer pass
//!    for the words field (W: the words of the pointer pieces that the own pieces do not have), the stitches, and
//!    the stored preview (`pv_in`, `pv_out`: when a pointer starts inside the first 200 characters).
//!
//! The table is in memory only (D92). What is in it is exact: an entry is made when its piece is made, a flag when
//! its fact happens. An entry is also kept for an own piece that can never be the target of a pointer (a copy, a
//! piece whose hash hit other bytes: `alone`), so that row 1 of 3.7 can prove that nothing points to it (D158).

use std::collections::{BTreeSet, HashMap};

use tantivy::tokenizer::{PreTokenizedString, Token};

use crate::cut::{PieceId, SLOT_POSITIONS};
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::tokenizer;

/// A run holds its first number in 56 bits (`cut::runs`): when the numbers would pass this, the writer makes no
/// piece any more, and the counter in the commit moves to this value (3.5, step 1).
pub(crate) const MAX_PIECE: u64 = 1 << 56;
/// The entries of the tables of one trace (3.4): at this many the table stops learning.
pub(crate) const TABLE_LIMIT: usize = 65_536;
/// The copy rule (F59, D89): a run of repeats of fewer bytes, in a text with other pieces, stays own text.
pub(crate) const COPY_UNDER: usize = 512;
/// The positions on each side of a seam that its stitch holds (D89).
const STITCH: u32 = 8;

/// A text of 256 bytes or more that the caller's thread cut (`Fields::to_doc` with a cutter): the pieces of
/// `cut::Cutter`, and the identity of each (`cut::PieceHasher`, with the hour of the span).
#[derive(Debug)]
pub(crate) struct CutText {
    pub text: String,
    /// For each piece, in order: the byte where it ends and the position after its last word.
    pub pieces: Vec<(usize, u32)>,
    /// Where the end bytes start.
    pub end: usize,
    pub ids: Vec<PieceId>,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    id: PieceId,
    /// A pointer of another span was made to it. Never cleared: it only ever says "dirty".
    pointed: bool,
    /// It and the next number are a glued pair: next to each other in the own text of one span.
    glued: bool,
    /// Its bytes are in memory: (batch, item of the batch, text, first byte, end byte).
    at: Option<(u64, u32, u8, u32, u32)>,
}

/// The table of one trace and hour.
#[derive(Default, Debug)]
pub(crate) struct Table {
    by_id: HashMap<PieceId, u64>,
    entries: HashMap<u64, Entry>,
}

/// The state of an hour of a trace that shares: it has a table, or it is PLAIN (it was rebuilt, or it is dirty and
/// will be): its texts are written whole.
#[derive(Debug)]
pub(crate) enum Hour {
    Table(Table),
    Plain,
}

/// The tables of a trace that shares (3.4).
#[derive(Debug)]
pub(crate) struct Tables {
    hours: HashMap<i64, Hour>,
    /// Entries in all hours: at `limit` the table stops learning.
    entries: usize,
    /// The number of the first own piece that the table did not learn. An own number at or above it has no
    /// entry, and no pointer was made to it.
    stop: Option<u64>,
    limit: usize,
}

impl Tables {
    /// `limit`: `TABLE_LIMIT`, or what a test set (`testing::TABLE_LIMIT`).
    pub fn new(limit: usize) -> Tables {
        Tables { hours: HashMap::new(), entries: 0, stop: None, limit }
    }

    /// The entries of all hours (an eighth of a span each in the count of the cache).
    pub fn entries(&self) -> usize {
        self.entries
    }

    /// The hour is dirty, or rebuilt: no table, its texts are written whole from now on.
    pub fn make_plain(&mut self, hour: i64) {
        if let Some(Hour::Table(t)) = self.hours.insert(hour, Hour::Plain) {
            self.entries -= t.entries.len();
        }
    }

    /// Row 1 of 3.7: the own pieces `first .. first + count` of a text in `hour` are lost (the span is replaced).
    /// True: proved that nothing points to them (every one has an entry that is not POINTED, or is at or above the
    /// stop place); their entries are taken out. False: not proved (a POINTED entry, a missing entry below the stop
    /// place, an hour with no table): a hard case, and nothing is taken out.
    pub fn lose(&mut self, hour: i64, first: u64, count: u32) -> bool {
        if count == 0 {
            return true;
        }
        let t = match self.hours.get_mut(&hour) {
            Some(Hour::Plain) => return true, // a rebuilt hour has no piece: an old fact of it holds none either
            Some(Hour::Table(t)) => t,
            None => return false,
        };
        let below = |n: u64| self.stop.is_none_or(|s| n < s);
        for n in first..first + count as u64 {
            match t.entries.get(&n) {
                Some(e) if e.pointed => return false,
                Some(_) => {}
                None if below(n) => return false,
                None => {}
            }
        }
        for n in first..first + count as u64 {
            if let Some(e) = t.entries.remove(&n) {
                self.entries -= 1;
                if t.by_id.get(&e.id) == Some(&n) {
                    t.by_id.remove(&e.id);
                }
            }
        }
        true
    }
}

/// A text as the plan has it: what the document of the span gets for it.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    /// The byte ranges of the own pieces in order; `None`: a gap (an empty value between two runs of own pieces).
    pub values: Vec<Option<(usize, usize)>>,
    /// The first own number and the count of own pieces.
    pub own: (u64, u32),
    /// The numbers of all pieces in order: only for a text with a pointer (2.2).
    pub recipe: Option<Vec<u64>>,
    /// The pointer pieces (also a piece of the span's own a second time), each once: the terms of `r_piece`.
    pub pointers: BTreeSet<u64>,
    /// For each own piece: the position after its last word in the index of the own text `<< 1 | gap`.
    pub o: Vec<u64>,
    /// W, as one value of the words field.
    pub words: Option<String>,
    pub stitches: Option<PreTokenizedString>,
    pub preview: Option<String>,
    /// Where the end bytes start.
    pub end: usize,
    /// Counts: new pieces, copies, pointer pieces, hits with other bytes, seams, stitches, entries the table did
    /// not learn (it stopped).
    pub counts: PlanCounts,
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PlanCounts {
    pub new: u64,
    pub copies: u64,
    pub pointers: u64,
    pub other_bytes: u64,
    pub seams: u64,
    pub stitches: u64,
    pub not_learned: u64,
}

/// What a piece of a text is, in the plan.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Is {
    /// Own, new: it goes into the table.
    New,
    /// Own, not a target of a pointer: a copy (step 6), or a hit with other bytes.
    Alone,
    /// A pointer to the piece with this number (of another span, or of this one in another text).
    Pointer(u64),
    /// The same piece as piece `j` of this text.
    Again(usize),
}

/// Where the plan of one text is: the batch in work and the texts of its items (for the compare of bytes), the
/// item and the text, and the counter of piece numbers.
pub(crate) struct Here<'a> {
    pub batch: u64,
    pub item: u32,
    pub which: u8,
    pub texts: &'a [[Option<String>; 2]],
}

/// Steps 5 to 8 of 3.5 for one cut text of a span in `hour` of a trace that shares. None: the hour is PLAIN (the
/// text is written whole). `next`: the counter of piece numbers.
pub(crate) fn plan(tables: &mut Tables, hour: i64, cut: &CutText, here: &Here, next: &mut u64) -> Option<Planned> {
    let limit = tables.limit;
    let table = match tables.hours.entry(hour).or_insert_with(|| Hour::Table(Table::default())) {
        Hour::Plain => return None,
        Hour::Table(t) => t,
    };
    let text = cut.text.as_str();
    let n = cut.pieces.len();
    let start = |i: usize| if i == 0 { 0 } else { cut.pieces[i - 1].0 };
    let bytes = |i: usize| &text[start(i)..cut.pieces[i].0];
    let mut out = Planned { end: cut.end, ..Default::default() };
    // 5. Each piece by its identity.
    let mut is: Vec<Is> = Vec::with_capacity(n);
    for i in 0..n {
        let id = cut.ids[i];
        let first = (0..i).find(|&j| cut.ids[j] == id && is[j] == Is::New && bytes(j) == bytes(i));
        is.push(match (table.by_id.get(&id).copied(), first) {
            (_, Some(j)) => Is::Again(j),
            (Some(number), None) => {
                let e = table.entries[&number];
                let same = match e.at {
                    // The owner is a span of this batch (or this span): its bytes are in memory.
                    Some((batch, item, which, from, to)) if batch == here.batch => {
                        here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()).is_some_and(|t| &t[from as usize..to as usize] == bytes(i))
                    }
                    _ => true, // the hash is trusted (3.3)
                };
                if same {
                    Is::Pointer(number)
                } else {
                    out.counts.other_bytes += 1;
                    Is::Alone
                }
            }
            (None, None) => Is::New,
        });
    }
    // 6. The copy rule: a run of repeats under `COPY_UNDER` bytes, in a text that has other pieces too.
    let repeat = |x: Is| matches!(x, Is::Pointer(_) | Is::Again(_));
    let mut i = 0;
    while i < n {
        let a = i;
        while i < n && repeat(is[i]) == repeat(is[a]) {
            i += 1;
        }
        let run: usize = (a..i).map(|k| bytes(k).len()).sum();
        if repeat(is[a]) && i - a < n && run < COPY_UNDER {
            is[a..i].iter_mut().for_each(|x| *x = Is::Alone);
            out.counts.copies += (i - a) as u64;
        }
    }
    // 7. The numbers of the own pieces, one after the other; the new ones go into the table while it learns.
    let first = *next;
    let mut number = vec![0u64; n];
    for i in 0..n {
        number[i] = match is[i] {
            Is::New | Is::Alone => {
                let x = *next;
                *next += 1;
                x
            }
            Is::Pointer(x) => x,
            Is::Again(j) => number[j],
        };
    }
    out.own = (first, (*next - first) as u32);
    for i in 0..n {
        if !matches!(is[i], Is::New | Is::Alone) {
            continue;
        }
        if tables.stop.is_some() || tables.entries >= limit {
            // The table stops learning: this number and every later one has no entry (known: no pointer to it).
            tables.stop.get_or_insert(number[i]);
            out.counts.not_learned += 1;
            continue;
        }
        let at = Some((here.batch, here.item, here.which, start(i) as u32, cut.pieces[i].0 as u32));
        // An own piece that is never the target of a pointer (a copy, a hit with other bytes) has its entry, and is
        // not in `by_id`: row 1 of 3.7 can prove that nothing points to it.
        table.entries.insert(number[i], Entry { id: cut.ids[i], pointed: false, glued: false, at });
        if is[i] == Is::New {
            table.by_id.insert(cut.ids[i], number[i]);
        }
        tables.entries += 1;
    }
    out.counts.new = (0..n).filter(|i| is[*i] == Is::New).count() as u64;
    // POINTED: for a pointer of another span. A pointer to a piece of this same span (made in this plan or in its
    // other text) is not: when the span goes, all its texts go with it.
    for i in 0..n {
        if let Is::Pointer(x) = is[i] {
            out.counts.pointers += 1;
            let e = table.entries.get_mut(&x).expect("a pointer has its entry");
            if !e.at.is_some_and(|(b, item, ..)| b == here.batch && item == here.item) {
                e.pointed = true;
            }
        }
    }
    // 8. Glued pairs and seams.
    let own = |x: Is| matches!(x, Is::New | Is::Alone);
    let mut seam = vec![false; n];
    for i in 1..n {
        let glued = if own(is[i - 1]) && own(is[i]) {
            if let Some(e) = table.entries.get_mut(&number[i - 1]) {
                e.glued = true;
            }
            true
        } else {
            !own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued)
        };
        seam[i] = !glued;
    }
    out.counts.seams = seam.iter().filter(|s| **s).count() as u64;
    let pointed = is.iter().any(|x| !own(*x));
    // The values: the own pieces in order, a gap between two runs of own pieces; the end positions.
    let (mut base, mut last_own) = (0u64, None::<usize>);
    for i in 0..n {
        if !own(is[i]) {
            continue;
        }
        if last_own.is_some_and(|l| l + 1 != i) {
            out.values.push(None);
            *out.o.last_mut().expect("an own piece before the gap") |= 1;
            base += tokenizer::GAP as u64;
        }
        let positions = (cut.pieces[i].1 - if i == 0 { 0 } else { cut.pieces[i - 1].1 }) as u64;
        base += positions;
        out.values.push(Some((start(i), cut.pieces[i].0)));
        out.o.push(base << 1);
        last_own = Some(i);
    }
    if !pointed {
        return Some(out);
    }
    out.recipe = Some(number.clone());
    out.pointers = (0..n).filter(|i| !own(is[*i])).map(|i| number[i]).collect();
    // One tokenizer pass: W, the stitches.
    let mut a = tokenizer::analyzer();
    let mut s = a.token_stream(text);
    let mut words: Vec<(usize, usize, u32, String)> = Vec::new();
    while s.advance() {
        let t = s.token();
        words.push((t.offset_from, t.offset_to, t.position as u32, t.text.clone()));
    }
    let piece_of = |at: usize| cut.pieces.partition_point(|p| p.0 <= at);
    let (mut own_words, mut pointer_words) = (BTreeSet::new(), BTreeSet::new());
    for w in &words {
        match piece_of(w.0) {
            i if i < n && own(is[i]) => drop(own_words.insert(w.3.as_str())),
            i if i < n => drop(pointer_words.insert(w.3.as_str())),
            _ => {} // the end bytes hold no word
        }
    }
    let w: Vec<&str> = pointer_words.difference(&own_words).copied().collect();
    if !w.is_empty() {
        out.words = Some(w.join(" "));
    }
    // A stitch at every seam: the words of the 8 positions before it and the 8 after it, inside the two pieces of
    // the seam; the first position after the seam at the middle of slot `n - 1 - i`.
    let first_pos = |i: usize| if i == 0 { 0 } else { cut.pieces[i - 1].1 };
    let mut tokens = Vec::new();
    for i in (1..n).filter(|i| seam[*i]) {
        let p = first_pos(i);
        let (lo, hi) = (p.saturating_sub(STITCH).max(first_pos(i - 1)), (p + STITCH).min(if i + 1 < n { first_pos(i + 1) } else { u32::MAX }));
        let slot = (n - 1 - i) as u32 * SLOT_POSITIONS + SLOT_POSITIONS / 2;
        let before = tokens.len();
        for w in words.iter().filter(|w| w.2 >= lo && w.2 < hi) {
            tokens.push(Token { offset_from: 0, offset_to: 0, position: (slot + w.2 - p) as usize, text: w.3.clone(), position_length: 1 });
        }
        out.counts.stitches += (tokens.len() > before) as u64;
    }
    if !tokens.is_empty() {
        tokens.sort_by_key(|t| t.position);
        out.stitches = Some(PreTokenizedString { text: String::new(), tokens });
    }
    // The stored preview: a pointer piece starts inside the first 200 characters (characters, not bytes).
    if let Some(i) = (0..n).find(|i| !own(is[*i])) {
        if text[..start(i)].chars().nth(KEPT_PREVIEW_CHARS - 1).is_none() {
            out.preview = Some(text.chars().take(KEPT_PREVIEW_CHARS).collect());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::{Cutter, PieceHasher, TARGET};

    fn cut_text(text: &str, hour: i64, h: &PieceHasher) -> CutText {
        let c = Cutter::new(TARGET).cut(text);
        let mut from = 0;
        let ids = c
            .pieces
            .iter()
            .map(|&(to, _)| {
                let id = h.piece(hour, &text.as_bytes()[from..to]);
                from = to;
                id
            })
            .collect();
        CutText { text: text.to_string(), pieces: c.pieces, end: c.end, ids }
    }

    /// Row 1 of 3.7 (planted bug 8 of change 3b-2): an own number below the stop place with no entry is a doubt
    /// (`lose` proves nothing and takes nothing out), as is a POINTED entry; numbers at or above the stop place have
    /// no entry and no pointer. No path of change 3b-2 takes an entry out below the stop place but `lose` itself (it
    /// proves first): the guard is for what takes entries out later (gate 3c). So this test takes one out by hand.
    #[test]
    fn a_missing_entry_below_the_stop_place_is_a_doubt() {
        let h = PieceHasher::default();
        let text: String = (0..1500).map(|i| format!("w{} ", i * 7919 % 10007)).collect();
        let cut = cut_text(&text, 0, &h);
        assert!(cut.pieces.len() >= 4, "a text of several pieces");
        let texts = vec![[Some(text.clone()), None]];
        let mut tables = Tables::new(TABLE_LIMIT);
        let mut next = 0;
        let planned = plan(&mut tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut next).expect("an hour with a table");
        let (first, count) = planned.own;
        assert_eq!((first, count as usize), (0, cut.pieces.len()));
        // All entries there, none POINTED: proved, and they go.
        let mut t2 = Tables::new(TABLE_LIMIT);
        plan(&mut t2, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut 0).unwrap();
        assert!(t2.lose(0, first, count));
        assert_eq!(t2.entries(), 0);
        // One entry missing below the stop place (there is none: the table learned all): a doubt, nothing goes.
        let Some(Hour::Table(t)) = tables.hours.get_mut(&0) else { panic!("hour 0 has a table") };
        t.entries.remove(&(first + 1));
        tables.entries -= 1;
        let before = tables.entries();
        assert!(!tables.lose(0, first, count), "a missing entry below the stop place was taken as no pointer");
        assert_eq!(tables.entries(), before, "a lose that proves nothing takes nothing out");
        // At or above the stop place: no entry, and known to have no pointer.
        tables.stop = Some(first + 1);
        assert!(tables.lose(0, first, count));
    }
}
