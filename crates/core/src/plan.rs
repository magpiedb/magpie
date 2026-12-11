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
//!
//! Gate 6 (`budget.rs`, D-g6w-2 to D-g6w-6): every byte of a table, of the word cache and of the plan of a text is
//! charged to the writer's account W before it is made. The plan of a text runs in stages, and every stage that can
//! be refused comes before the first change of the table: the classification and its scratch; the words of a text
//! with a pointer (refused: its pointers become own pieces); what its document gets (refused: the text is whole);
//! the room of what the table learns (refused: the table stops learning, as at its entry limit). Then the changes
//! (numbers, entries, POINTED, GLUED), which cannot fail.

use std::collections::HashMap;
use std::sync::Arc;

use tantivy::tokenizer::{PreTokenizedString, Token};

use crate::cut::{PieceId, SLOT_POSITIONS};
use crate::piece_memory::{self as pm, Account, BMap, Lease, Phase, Refused, Why};
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::tokenizer;

pub(crate) mod budget;

pub(crate) use budget::{BatchWords, Budget};
use budget::STITCH;

/// A run holds its first number in 56 bits (`cut::runs`): when the numbers would pass this, the writer makes no
/// piece any more, and the counter in the commit moves to this value (3.5, step 1).
pub(crate) const MAX_PIECE: u64 = 1 << 56;
/// The entries of the tables of one trace (3.4): at this many the table stops learning.
pub(crate) const TABLE_LIMIT: usize = 65_536;
/// The copy rule (F59, D89): a run of repeats of fewer bytes, in a text with other pieces, stays own text.
pub(crate) const COPY_UNDER: usize = 512;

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
    /// The hash of the text (`PieceHasher::text`: the identities of its pieces in order and its end bytes): a text of
    /// an `upsert` with the hash of the text of its old version keeps its part (3.6).
    pub hash: u128,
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

/// The table of one trace and hour. Each map pays for itself (gate 6: `piece_memory::BMap`, charged to W).
#[derive(Debug)]
pub(crate) struct Table {
    by_id: BMap<PieceId, u64>,
    entries: BMap<u64, Entry>,
    /// Each text that the table learned whole (an entry for every own piece): the first number of its own run ->
    /// the hash of the text (3.6). It goes with the run (`lose`) and with the hour (`make_plain`).
    texts: BMap<u64, u128>,
}

impl Table {
    /// An empty table (no allocation) whose maps are charged to `account` when they grow.
    fn new(account: &Arc<Account>) -> Table {
        Table { by_id: BMap::new(account), entries: BMap::new(account), texts: BMap::new(account) }
    }
    fn charged(&self) -> usize {
        self.by_id.bytes() + self.entries.bytes() + self.texts.bytes()
    }
}

/// The state of an hour of a trace that shares: it has a table, or it is PLAIN (it was rebuilt, or it is dirty and
/// will be): its texts are written whole.
#[derive(Debug)]
pub(crate) enum Hour {
    Table(Table),
    Plain,
}

/// The bytes of the table of an hour with room for `entries` entries and `texts` texts (`Tables::of_load`): what its
/// three maps are charged (`piece_memory::map_bytes`). ONE rule for the size of a table (D351): the projection of a
/// load (D249) and the charge of its maps in W are this number, so the lease a load hands over is exactly what its
/// tables are charged.
pub(crate) fn hour_bytes(entries: usize, texts: usize) -> usize {
    pm::map_bytes::<PieceId, u64>(entries) + pm::map_bytes::<u64, Entry>(entries) + pm::map_bytes::<u64, u128>(texts)
}

/// The bytes of the map of the hours of the tables of a load with `hours` hours (as `hour_bytes`).
pub(crate) fn hours_bytes(hours: usize) -> usize {
    pm::map_bytes::<i64, Hour>(hours)
}

/// The tables of a trace that shares (3.4).
#[derive(Debug)]
pub(crate) struct Tables {
    hours: BMap<i64, Hour>,
    /// Entries in all hours: at `limit` the table stops learning.
    entries: usize,
    /// The number of the first own piece that the table did not learn. An own number at or above it has no
    /// entry, and no pointer was made to it.
    stop: Option<u64>,
    limit: usize,
}

impl Tables {
    /// `limit`: `TABLE_LIMIT`, or what a test set (`testing::TABLE_LIMIT`). Its maps are charged to `w` (the writer's
    /// account W) when they grow; it holds nothing yet.
    pub fn new(limit: usize, w: &Arc<Account>) -> Tables {
        Tables { hours: BMap::new(w), entries: 0, stop: None, limit }
    }

    /// The entries of all hours (an eighth of a span each in the count of the cache).
    pub fn entries(&self) -> usize {
        self.entries
    }

    /// The hour is dirty, or rebuilt: no table, its texts are written whole from now on. Its table is freed and its
    /// bytes go back. Never refused (a new hour grows the map past W, counted as `forced`: only the test hook of the
    /// dirty mark marks an hour that has no table yet).
    pub fn make_plain(&mut self, hour: i64) {
        if let Some(Hour::Table(t)) = self.hours.insert_forced(hour, Hour::Plain) {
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
        t.texts.remove(&first);
        true
    }

    /// Gate 3d (D247, load.rs): an hour that has a live document gets a table (empty when its texts are whole). Never
    /// PLAIN: the load does not make an hour PLAIN (D280). False: no room for the hour (a load made room for each of
    /// its hours: only an hour that the first pass did not count asks for more).
    pub fn hour(&mut self, hour: i64) -> bool {
        if self.hours.contains_key(&hour) {
            return true;
        }
        let t = Table::new(self.hours.account());
        self.hours.insert(hour, Hour::Table(t), Why::Load).is_ok()
    }

    /// Gate 3d, gate 6 (D348): the bytes of the tables of a load whose hours have these (entries, texts): the map
    /// of the hours and the three maps of each (`hours_bytes`, `hour_bytes`).
    pub fn load_bytes(hours: impl ExactSizeIterator<Item = (usize, usize)>) -> usize {
        hours_bytes(hours.len()) + hours.map(|(e, t)| hour_bytes(e, t)).sum::<usize>()
    }

    /// Gate 3d, gate 6 (D348): the tables of a load, with room for exactly the hours, entries and texts that its
    /// first pass counted, so no table grows while the load learns. Every hour with a live document gets a table
    /// (D280). `own`: a lease of exactly `load_bytes` of these hours, on the account that holds the tables (W, or
    /// the account of a test): each map takes its part BEFORE it is made, and pays for itself from then on, as the
    /// tables a writer makes. Call it in the writer's phase: the blocks are W's.
    pub fn of_load(limit: usize, counts: impl ExactSizeIterator<Item = (i64, usize, usize)>, mut own: Lease) -> Tables {
        let mut hours = BMap::with_room_paid(counts.len(), own.split(hours_bytes(counts.len())));
        for (hour, entries, texts) in counts {
            let t = Table {
                by_id: BMap::with_room_paid(entries, own.split(pm::map_bytes::<PieceId, u64>(entries))),
                entries: BMap::with_room_paid(entries, own.split(pm::map_bytes::<u64, Entry>(entries))),
                texts: BMap::with_room_paid(texts, own.split(pm::map_bytes::<u64, u128>(texts))),
            };
            hours.insert_forced(hour, Hour::Table(t)); // into room made above: no growth, nothing forced
        }
        debug_assert_eq!(own.bytes(), 0, "the lease of the tables of a load is exactly their bytes");
        Tables { hours, entries: 0, stop: None, limit }
    }

    /// The bytes charged for these tables (their leases): every map, by the room it was made with.
    pub fn charged(&self) -> usize {
        self.hours.bytes() + self.hours.values().map(|h| if let Hour::Table(t) = h { t.charged() } else { 0 }).sum::<usize>()
    }

    /// The bytes it holds, an upper bound (D249): what its maps are charged (one rule, `hour_bytes`).
    pub fn bytes(&self) -> usize {
        self.charged()
    }

    /// Gate 3d: the entry of an own piece of a committed document, learned from the index (`at` none: the hash is
    /// trusted, 3.3). `by_id` keeps the lowest live own number of an identity. False: the number has an entry already
    /// (two live owners: a doubt).
    pub fn learn(&mut self, hour: i64, number: u64, id: PieceId, glued: bool) -> bool {
        if !self.hour(hour) {
            return false;
        }
        let Some(Hour::Table(t)) = self.hours.get_mut(&hour) else { return false }; // a PLAIN hour: never in a load
        if t.entries.contains_key(&number) {
            return false;
        }
        // Room for both maps before either changes. A load made the room (`of_load`): nothing is asked here. An
        // entry that the first pass did not count asks W; refused: a doubt, like every count that does not agree.
        if t.entries.room(1, Why::Load).is_err() || (!t.by_id.contains_key(&id) && t.by_id.room(1, Why::Load).is_err()) {
            return false;
        }
        t.entries.insert(number, Entry { id, pointed: false, glued, at: None }, Why::Load).expect("room was made");
        match t.by_id.get_mut(&id) {
            Some(n) => *n = (*n).min(number),
            None => {
                t.by_id.insert(id, number, Why::Load).expect("room was made");
            }
        }
        self.entries += 1;
        true
    }

    /// Gate 3d: the identity of the entry `number` of `hour`, when it has one.
    pub fn id(&self, hour: i64, number: u64) -> Option<PieceId> {
        match self.hours.get(&hour) {
            Some(Hour::Table(t)) => t.entries.get(&number).map(|e| e.id),
            _ => None,
        }
    }

    /// Gate 3d: another document points to the entry `number` of `hour` (POINTED). False: no such entry.
    pub fn point(&mut self, hour: i64, number: u64) -> bool {
        match self.hours.get_mut(&hour) {
            Some(Hour::Table(t)) => t.entries.get_mut(&number).map(|e| e.pointed = true).is_some(),
            _ => false,
        }
    }

    /// Gate 3d: the hash of a text with own pieces (3.6), by its first own number. False: no room for it (a text
    /// that the first pass of the load did not count, and W has no room: a doubt).
    pub fn learn_text(&mut self, hour: i64, first: u64, hash: u128) -> bool {
        match self.hours.get_mut(&hour) {
            Some(Hour::Table(t)) => t.texts.insert(first, hash, Why::Load).is_ok(),
            _ => true,
        }
    }

    /// The hash of the text whose own run starts at `first` in `hour`, when the table learned it whole (3.6).
    pub fn text(&self, hour: i64, first: u64) -> Option<u128> {
        match self.hours.get(&hour) {
            Some(Hour::Table(t)) => t.texts.get(&first).copied(),
            _ => None,
        }
    }
}

/// The lease of a `Planned` (gate 6): the bytes of what the document of the span gets, given back when the plan is
/// dropped. Not part of a compare: a clone has none, and every one prints the same.
#[derive(Default)]
pub(crate) struct Held(#[allow(dead_code)] Option<Lease>); // held for its drop

impl Clone for Held {
    fn clone(&self) -> Held {
        Held(None)
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Held")
    }
}

/// A text as the plan has it: what the document of the span gets for it.
#[derive(Debug, Default, Clone)]
pub(crate) struct Planned {
    /// The byte ranges of the own pieces in order; `None`: a gap (an empty value between two runs of own pieces).
    pub values: Vec<Option<(usize, usize)>>,
    /// The first own number and the count of own pieces.
    pub own: (u64, u32),
    /// The numbers of all pieces in order: only for a text with a pointer (2.2).
    pub recipe: Option<Vec<u64>>,
    /// The pointer pieces (also a piece of the span's own a second time), each once, in order: the terms of
    /// `r_piece`.
    pub pointers: Vec<u64>,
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
    /// The bytes of all of the above, charged to W (the last field: it is given back after they are freed).
    pub lease: Held,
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
    /// Own, in a text that keeps its part (3.6): its entry has this number of the old own run.
    Kept(u64),
    /// A pointer to the piece with this number (of another span, or of this one in another text).
    Pointer(u64),
    /// The same piece as piece `j` of this text.
    Again(usize),
}

fn own(x: Is) -> bool {
    matches!(x, Is::New | Is::Alone | Is::Kept(_))
}

/// Where the plan of one text is: the batch in work and the texts of its items (for the compare of bytes), the
/// item and the text, and the counter of piece numbers.
pub(crate) struct Here<'a> {
    pub batch: u64,
    pub item: u32,
    pub which: u8,
    pub texts: &'a [[Option<String>; 2]],
}

/// The scratch of the plan of a text of `n` pieces, an upper bound: the classification (`is`, the map of the
/// earlier new pieces by identity and its chain), the numbers, the seams.
fn scratch_bytes(n: usize) -> usize {
    [pm::vec_bytes::<Is>(n), pm::map_bytes::<PieceId, (u32, u32)>(n), pm::vec_bytes::<u32>(n), pm::vec_bytes::<u64>(n), pm::vec_bytes::<bool>(n)]
        .into_iter()
        .fold(0usize, usize::saturating_add)
}

/// What the document of a text gets, without its words part: the values (the own pieces and the gaps between their
/// runs), their ends, and for a text with a pointer its recipe and its pointer pieces.
fn output_bytes(is: &[Is]) -> usize {
    let owned = is.iter().filter(|x| own(**x)).count();
    let gaps = (1..is.len()).filter(|&i| own(is[i]) && !own(is[i - 1]) && is[..i - 1].iter().any(|x| own(*x))).count();
    let others = is.len() - owned;
    let mut b = pm::vec_bytes::<Option<(usize, usize)>>(owned + gaps).saturating_add(pm::vec_bytes::<u64>(owned));
    if others > 0 {
        b = b.saturating_add(pm::vec_bytes::<u64>(is.len())).saturating_add(pm::vec_bytes::<u64>(others));
    }
    b
}

/// The words part of a text with a pointer, made before the table changes: W (made now), the preview (made now),
/// and an upper bound of the stitches (made by `finish` once the seams are known), all charged to the lease of the
/// text.
struct Words {
    w: Option<String>,
    preview: Option<String>,
}

/// The positions before piece `i` of a cut text.
fn first_pos(cut: &CutText, i: usize) -> u32 {
    if i == 0 { 0 } else { cut.pieces[i - 1].1 }
}

fn start(cut: &CutText, i: usize) -> usize {
    if i == 0 { 0 } else { cut.pieces[i - 1].0 }
}

/// The window of the stitch of a seam before piece `i` (D89): the positions of the 8 before it and the 8 after it,
/// inside the two pieces of the seam.
fn window(cut: &CutText, i: usize) -> (u32, u32) {
    let n = cut.pieces.len();
    let p = first_pos(cut, i);
    (p.saturating_sub(STITCH).max(first_pos(cut, i - 1)), (p + STITCH).min(if i + 1 < n { first_pos(cut, i + 1) } else { u32::MAX }))
}

/// The tokens of the stitch of the seam before piece `i` and their text bytes, from the cached edges of its two
/// pieces (`f`: each (position in the stitch, word)).
fn stitch(bw: &BatchWords, cut: &CutText, number: &[u64], i: usize, mut f: impl FnMut(u32, u32)) {
    let (lo, hi) = window(cut, i);
    let p = first_pos(cut, i);
    let slot = (cut.pieces.len() - 1 - i) as u32 * SLOT_POSITIONS + SLOT_POSITIONS / 2;
    for k in [i - 1, i] {
        for &(at, id) in bw.of(number[k]).edges.iter() {
            let at = first_pos(cut, k) + at;
            if at >= lo && at < hi {
                f(slot + at - p, id);
            }
        }
    }
}

/// The words of a text with a pointer (D170): each piece's words through the cache (every byte charged before it
/// is made), W (the words of the pointer pieces that no own piece has, each once, in the order they first come; one
/// mark for this text), the stored preview (a pointer piece starts inside the first 200 characters), and the room of
/// the stitches of every pair that can be a seam. Refused: nothing of the table changed; the cache may hold records
/// of this text's numbers, which the caller empties when the numbers are not taken.
fn words(bw: &mut BatchWords, cut: &CutText, is: &[Is], number: &[u64], lease: &mut Lease) -> Result<Words, Refused> {
    let n = cut.pieces.len();
    for i in 0..n {
        bw.piece(number[i], &cut.text[start(cut, i)..cut.pieces[i].0], cut.pieces[i].1 - first_pos(cut, i))?;
    }
    // W, two passes over the records: its length, then its words (the same marks, the same order).
    let mut w = (0usize, 0usize); // words, bytes
    for pass in 0..2 {
        let mark = bw.next_stamp();
        for i in (0..n).filter(|i| own(is[*i])) {
            for k in 0..bw.of(number[i]).words.len() {
                let id = bw.of(number[i]).words[k];
                bw.mark(id, mark);
            }
        }
        let mut out = String::new();
        if pass == 1 && w.0 > 0 {
            lease.grow(pm::block(w.1 + w.0 - 1), Why::Plan)?;
            out = String::with_capacity(w.1 + w.0 - 1);
        }
        for i in (0..n).filter(|i| !own(is[*i])) {
            for k in 0..bw.of(number[i]).words.len() {
                let id = bw.of(number[i]).words[k];
                if bw.mark(id, mark) {
                    if pass == 0 {
                        w = (w.0 + 1, w.1 + bw.word(id).len());
                    } else {
                        if !out.is_empty() {
                            out.push(' ');
                        }
                        out.push_str(bw.word(id));
                    }
                }
            }
        }
        if pass == 1 {
            let preview = preview(cut, is, lease)?;
            // The stitches: every pair of pieces that are not both own can be a seam.
            let (mut tokens, mut bytes) = (0usize, 0usize);
            for i in (1..n).filter(|i| !(own(is[*i - 1]) && own(is[*i]))) {
                stitch(bw, cut, number, i, |_, id| (tokens, bytes) = (tokens + 1, bytes.saturating_add(pm::block(bw.word(id).len()))));
            }
            lease.grow(pm::vec_bytes::<Token>(tokens).saturating_add(bytes), Why::Plan)?;
            return Ok(Words { w: (w.0 > 0).then_some(out), preview });
        }
    }
    unreachable!("two passes")
}

/// The stored preview of a text with a pointer: its first 200 characters when a pointer piece starts inside them.
fn preview(cut: &CutText, is: &[Is], lease: &mut Lease) -> Result<Option<String>, Refused> {
    let text = cut.text.as_str();
    let Some(i) = (0..is.len()).find(|i| !own(is[*i])) else { return Ok(None) };
    if text[..start(cut, i)].chars().nth(KEPT_PREVIEW_CHARS - 1).is_some() {
        return Ok(None);
    }
    let end = text.char_indices().nth(KEPT_PREVIEW_CHARS).map_or(text.len(), |(b, _)| b);
    lease.grow(pm::block(end), Why::Plan)?;
    let mut p = String::with_capacity(end);
    p.push_str(&text[..end]);
    Ok(Some(p))
}

/// Steps 5 to 8 of 3.5 for one cut text of a span in `hour` of a trace that shares. None: the text is written whole
/// (the hour is PLAIN; or, gate 6, no room in W for a new hour or for the plan: counted in `bw.budget()`). `next`:
/// the counter of piece numbers.
pub(crate) fn plan(tables: &mut Tables, hour: i64, cut: &CutText, here: &Here, next: &mut u64, bw: &mut BatchWords) -> Option<Planned> {
    let _in = pm::enter(Phase::Writer);
    let limit = tables.limit;
    match tables.hours.get(&hour) {
        Some(Hour::Plain) => return None,
        Some(Hour::Table(_)) => {}
        None => {
            // A new hour: room in the map of the hours first (its table holds nothing yet).
            let t = Table::new(tables.hours.lease_mut().account());
            if tables.hours.insert(hour, Hour::Table(t), Why::Hours).is_err() {
                bw.budget().count(1, 1);
                return None;
            }
        }
    }
    let n = cut.pieces.len();
    // The scratch (declared first: it is given back after the buffers it pays for are freed).
    let Ok(_scratch) = bw.budget().w().lease(scratch_bytes(n), Why::Plan) else {
        bw.budget().count(0, 1);
        return None;
    };
    let Some(Hour::Table(table)) = tables.hours.get(&hour) else { unreachable!("made above") };
    let mut out = Planned { end: cut.end, ..Default::default() };
    let mut is = classify(table, cut, here, None, &mut out.counts).expect("a text with no old run is always planned");
    let mut to = *next;
    let mut number = numbers(&is, &mut to);
    let mut lease = bw.budget().w().empty();
    let mut prep = None;
    if is.iter().any(|x| !own(*x)) {
        // The words: refused, the cache is emptied (a text boundary) and asked again once when it held earlier
        // texts; refused again, the pointers of this text become own pieces (decided before anything of the table
        // changes).
        let had = bw.held();
        let mut got = words(bw, cut, &is, &number, &mut lease);
        if got.is_err() && had {
            bw.empty();
            bw.budget().count(4, 1);
            lease.set(0, Why::Plan).expect("a lease gives back");
            got = words(bw, cut, &is, &number, &mut lease);
        }
        match got {
            Ok(w) => prep = Some(w),
            Err(_) => {
                bw.empty();
                bw.budget().count(2, 1);
                lease.set(0, Why::Plan).expect("a lease gives back");
                is.iter_mut().filter(|x| !own(**x)).for_each(|x| *x = Is::Alone);
                to = *next;
                number = numbers(&is, &mut to);
            }
        }
    }
    // What the document gets: no room, the text is whole (and the numbers of this text are not taken: the cache
    // forgets what it took for them).
    if lease.grow(output_bytes(&is), Why::Plan).is_err() {
        if prep.is_some() {
            bw.empty();
        }
        bw.budget().count(0, 1);
        return None;
    }
    // 7. The room of what the table learns, all or nothing for the text: no room, it stops learning here.
    let own_count = is.iter().filter(|x| matches!(x, Is::New | Is::Alone)).count();
    let learnable = if tables.stop.is_some() { 0 } else { own_count.min(limit.saturating_sub(tables.entries)) };
    if learnable > 0 {
        let new_ids = is.iter().filter(|x| matches!(x, Is::New | Is::Alone)).take(learnable).filter(|x| **x == Is::New).count();
        let texts = (learnable == own_count) as usize;
        let room = {
            let Some(Hour::Table(t)) = tables.hours.get_mut(&hour) else { unreachable!("made above") };
            t.entries.room(learnable, Why::Table).and_then(|_| t.by_id.room(new_ids, Why::Table)).and_then(|_| t.texts.room(texts, Why::Table))
        };
        if let Err(refused) = room {
            let first_own = (0..n).find(|i| matches!(is[*i], Is::New | Is::Alone)).map(|i| number[i]);
            tables.stop = tables.stop.or(first_own);
            bw.budget().table_stopped(tables.charged(), refused.asked);
        }
    }
    // The tables of this trace with the room made above (the largest of one trace: the ledger of the window).
    bw.budget().tables_of_a_trace(tables.charged());
    // The changes, which cannot fail from here on.
    let first = *next;
    *next = to;
    out.own = (first, (*next - first) as u32);
    let Some(Hour::Table(table)) = tables.hours.get_mut(&hour) else { unreachable!("made above") };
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
        let at = Some((here.batch, here.item, here.which, start(cut, i) as u32, cut.pieces[i].0 as u32));
        // An own piece that is never the target of a pointer (a copy, a hit with other bytes) has its entry, and is
        // not in `by_id`: row 1 of 3.7 can prove that nothing points to it.
        table.entries.insert(number[i], Entry { id: cut.ids[i], pointed: false, glued: false, at }, Why::Table).expect("room was made");
        if is[i] == Is::New {
            table.by_id.insert(cut.ids[i], number[i], Why::Table).expect("room was made");
        }
        tables.entries += 1;
    }
    // A text with own pieces that the table learned whole: a later `upsert` with the same text can keep its part.
    if out.own.1 > 0 && out.counts.not_learned == 0 {
        table.texts.insert(first, cut.hash, Why::Table).expect("room was made");
    }
    out.counts.new = (0..n).filter(|i| is[*i] == Is::New).count() as u64;
    let mut seam = vec![false; n];
    mark(table, here, &is, &number, Some(&mut seam), &mut out.counts);
    Some(finish(bw, cut, &is, &number, &seam, prep, out, lease))
}

/// Steps 5 and 6 of 3.5: what each piece of the text is. `old`: the own run of the old version of a text that may
/// keep its part (3.6): a piece whose entry has a number of it is own (`Kept`), and an entry of it with other bytes
/// (its owner's bytes are in memory) is None: the text is not kept. Nothing in the table changes. Its scratch is
/// charged by the caller (`scratch_bytes`).
fn classify(table: &Table, cut: &CutText, here: &Here, old: Option<&std::ops::Range<u64>>, counts: &mut PlanCounts) -> Option<Vec<Is>> {
    let text = cut.text.as_str();
    let n = cut.pieces.len();
    let bytes = |i: usize| &text[start(cut, i)..cut.pieces[i].0];
    // 5. Each piece by its identity. The earlier NEW pieces of this text by identity: the first of them with the
    // same bytes makes this one the same piece again (a map to the first and the last of a chain, in their order: a
    // text of a long history has hundreds of pieces).
    let mut is: Vec<Is> = Vec::with_capacity(n);
    let mut new_here: HashMap<PieceId, (u32, u32)> = HashMap::with_capacity(n);
    let mut chain: Vec<u32> = vec![u32::MAX; n];
    for i in 0..n {
        let id = cut.ids[i];
        let first = new_here.get(&id).and_then(|&(head, _)| {
            let mut j = head;
            loop {
                if bytes(j as usize) == bytes(i) {
                    break Some(j as usize);
                }
                j = chain[j as usize];
                if j == u32::MAX {
                    break None;
                }
            }
        });
        let x = match (table.by_id.get(&id).copied(), first) {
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
                let kept = old.is_some_and(|r| r.contains(&number));
                if same && kept {
                    Is::Kept(number)
                } else if same {
                    Is::Pointer(number)
                } else if kept {
                    return None; // a piece of the old own text with other bytes: the text is not the same
                } else {
                    counts.other_bytes += 1;
                    Is::Alone
                }
            }
            (None, None) => Is::New,
        };
        if matches!(x, Is::New | Is::Kept(_)) {
            match new_here.get_mut(&id) {
                Some((_, tail)) => {
                    chain[*tail as usize] = i as u32;
                    *tail = i as u32;
                }
                None => {
                    new_here.insert(id, (i as u32, i as u32));
                }
            }
        }
        is.push(x);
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
            counts.copies += (i - a) as u64;
        }
    }
    Some(is)
}

/// Step 7 of 3.5, the numbers: the own pieces get numbers that follow each other from `next` on; a pointer its
/// piece; the same piece again the number of its first time.
fn numbers(is: &[Is], next: &mut u64) -> Vec<u64> {
    let mut number = vec![0u64; is.len()];
    for i in 0..is.len() {
        number[i] = match is[i] {
            Is::New | Is::Alone | Is::Kept(_) => {
                let x = *next;
                *next += 1;
                x
            }
            Is::Pointer(x) => x,
            Is::Again(j) => number[j],
        };
    }
    number
}

/// The trial of 3.6 (point 3) for a text of an `upsert` whose one old version, in this hour of a trace that shares,
/// had the own run `old`: steps 5 to 7 of 3.5 on a list of their own, with "a piece whose entry has a number of the
/// old own run is own". Some: the text keeps its part; `keep` puts it into the table. None: it does not (the hour
/// has no table, the table did not learn the old text whole or has another hash for it (point 2), the old text is in
/// memory with other bytes, or the trial does not give the old own run again: the same count, each own piece with an
/// entry, a piece with an entry of the old run at its number). Nothing in the table changes, and no number is taken.
///
/// Gate 6: the trial also makes what the document gets (its words through the cache, W, the stitches, the preview),
/// charged to W, so that `keep` cannot fail after `adopt`. No room (after one emptied cache): None, counted; the
/// text is then a changed text (row 1, or a dirty hour).
pub(crate) fn trial(tables: &Tables, hour: i64, cut: &CutText, here: &Here, old: (u64, u32), bw: &mut BatchWords) -> Option<Trial> {
    let _in = pm::enter(Phase::Writer);
    let Some(Hour::Table(table)) = tables.hours.get(&hour) else { return None };
    if old.1 == 0 || table.texts.get(&old.0) != Some(&cut.hash) {
        return None;
    }
    // The old text is of a span of this batch: its bytes are in memory, and they are compared (3.3).
    if let Some((batch, item, which, ..)) = table.entries.get(&old.0).and_then(|e| e.at) {
        if batch == here.batch && here.texts.get(item as usize).and_then(|t| t[which as usize].as_deref()) != Some(cut.text.as_str()) {
            return None;
        }
    }
    let n = cut.pieces.len();
    let Ok(_scratch) = bw.budget().w().lease(scratch_bytes(n), Why::Keep) else {
        bw.budget().count(5, 1);
        return None;
    };
    let run = old.0..old.0 + old.1 as u64;
    let mut out = Planned { end: cut.end, own: old, ..Default::default() };
    let is = classify(table, cut, here, Some(&run), &mut out.counts)?;
    let mut next = old.0;
    let number = numbers(&is, &mut next);
    let same = next == run.end
        && (0..is.len()).all(|i| match is[i] {
            Is::Kept(m) => number[i] == m,
            Is::New | Is::Alone => table.entries.contains_key(&number[i]),
            Is::Pointer(_) | Is::Again(_) => true,
        });
    if !same {
        return None;
    }
    let mut lease = bw.budget().w().empty();
    let mut prep = None;
    if is.iter().any(|x| !own(*x)) {
        let had = bw.held();
        let mut got = words(bw, cut, &is, &number, &mut lease);
        if got.is_err() && had {
            bw.empty();
            bw.budget().count(4, 1);
            lease.set(0, Why::Keep).expect("a lease gives back");
            got = words(bw, cut, &is, &number, &mut lease);
        }
        match got {
            Ok(w) => prep = Some(w),
            Err(_) => {
                bw.budget().count(5, 1);
                return None;
            }
        }
    }
    if lease.grow(output_bytes(&is), Why::Keep).is_err() {
        bw.budget().count(5, 1);
        return None;
    }
    // The seams as `keep` finds them: own pairs are glued, and a pair of pointers by the GLUED of the first, which
    // `adopt` and `keep` do not change (the own pairs of an old run are glued since its plan or its load).
    let mut seam = vec![false; n];
    for i in 1..n {
        let glued = (own(is[i - 1]) && own(is[i]))
            || (!own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued));
        seam[i] = !glued;
    }
    out.counts.seams = seam.iter().filter(|s| **s).count() as u64;
    let planned = finish(bw, cut, &is, &number, &seam, prep, out, lease);
    Some(Trial { is, number, planned })
}

/// A text that keeps its part (3.6), as the trial found it, with what its document gets.
pub(crate) struct Trial {
    is: Vec<Is>,
    number: Vec<u64>,
    planned: Planned,
}

/// 3.6: the entries of the own pieces of a kept text say that their bytes are this span's (`at`: this batch, item
/// and text). For EVERY kept text of a span before any of them is finished (`keep`): a pointer of one kept text into
/// the other is then a pointer to the span itself, which sets no POINTED (D159; the review of gate 3c found a
/// POINTED that the version before left, and a needless rebuild).
pub(crate) fn adopt(tables: &mut Tables, hour: i64, cut: &CutText, here: &Here, t: &Trial) {
    let Some(Hour::Table(table)) = tables.hours.get_mut(&hour) else { panic!("a kept text has the table of its hour") };
    for i in (0..t.is.len()).filter(|i| own(t.is[*i])) {
        let e = table.entries.get_mut(&t.number[i]).expect("a kept own piece has its entry");
        e.at = Some((here.batch, here.item, here.which, start(cut, i) as u32, cut.pieces[i].0 as u32));
    }
}

/// 3.6: a trial put into the table (after `adopt`): POINTED and GLUED as a plan sets them; no entry is made and no
/// number is taken. The document's part was made by the trial from the text that came (the values, the end bytes,
/// W, the stitches, the preview): nothing here can fail.
pub(crate) fn keep(tables: &mut Tables, hour: i64, _cut: &CutText, here: &Here, t: Trial) -> Planned {
    let _in = pm::enter(Phase::Writer);
    let Some(Hour::Table(table)) = tables.hours.get_mut(&hour) else { panic!("a kept text has the table of its hour") };
    let Trial { is, number, mut planned } = t;
    let seams = planned.counts.seams;
    mark(table, here, &is, &number, None, &mut planned.counts);
    debug_assert_eq!(planned.counts.seams, seams);
    planned.counts.seams = seams;
    planned
}

/// Steps 7 and 8 of 3.5, the changes of the table: POINTED for a pointer of another span, GLUED for two own pieces
/// next to each other; and (`seam`) the seams, a pair that is not glued.
fn mark(table: &mut Table, here: &Here, is: &[Is], number: &[u64], seam: Option<&mut Vec<bool>>, counts: &mut PlanCounts) {
    let n = is.len();
    // POINTED: for a pointer of another span. A pointer to a piece of this same span (made in this plan or in its
    // other text) is not: when the span goes, all its texts go with it.
    for i in 0..n {
        if let Is::Pointer(x) = is[i] {
            counts.pointers += 1;
            let e = table.entries.get_mut(&x).expect("a pointer has its entry");
            if !e.at.is_some_and(|(b, item, ..)| b == here.batch && item == here.item) {
                e.pointed = true;
            }
        }
    }
    // 8. Glued pairs and seams.
    let mut seams = 0;
    let mut out = seam;
    for i in 1..n {
        let glued = if own(is[i - 1]) && own(is[i]) {
            if let Some(e) = table.entries.get_mut(&number[i - 1]) {
                e.glued = true;
            }
            true
        } else {
            !own(is[i - 1]) && !own(is[i]) && number[i] == number[i - 1] + 1 && table.entries.get(&number[i - 1]).is_some_and(|e| e.glued)
        };
        if let Some(s) = out.as_deref_mut() {
            s[i] = !glued;
        }
        seams += !glued as u64;
    }
    counts.seams = seams;
}

/// What the document of the text gets: the values, the end positions; for a text with a pointer the recipe, the
/// pointer pieces, W and the preview (`prep`), and the stitches, made here within the room `words` charged. The
/// lease then holds exactly what the plan holds.
#[allow(clippy::too_many_arguments)]
fn finish(bw: &BatchWords, cut: &CutText, is: &[Is], number: &[u64], seam: &[bool], prep: Option<Words>, mut out: Planned, mut lease: Lease) -> Planned {
    let n = cut.pieces.len();
    let pointed = is.iter().any(|x| !own(*x));
    // The values: the own pieces in order, a gap between two runs of own pieces; the end positions.
    let owned = is.iter().filter(|x| own(**x)).count();
    let gaps = (1..n).filter(|&i| own(is[i]) && !own(is[i - 1]) && is[..i - 1].iter().any(|x| own(*x))).count();
    out.values = Vec::with_capacity(owned + gaps);
    out.o = Vec::with_capacity(owned);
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
        let positions = (cut.pieces[i].1 - first_pos(cut, i)) as u64;
        base += positions;
        out.values.push(Some((start(cut, i), cut.pieces[i].0)));
        out.o.push(base << 1);
        last_own = Some(i);
    }
    let mut held = pm::vec_bytes::<Option<(usize, usize)>>(owned + gaps) + pm::vec_bytes::<u64>(owned);
    if pointed {
        out.recipe = Some(number.to_vec());
        let mut pointers: Vec<u64> = Vec::with_capacity(n - owned);
        pointers.extend((0..n).filter(|i| !own(is[*i])).map(|i| number[i]));
        pointers.sort_unstable();
        pointers.dedup();
        out.pointers = pointers;
        held += pm::vec_bytes::<u64>(n) + pm::vec_bytes::<u64>(n - owned);
        let prep = prep.expect("a text with a pointer has its words");
        held += prep.w.as_ref().map_or(0, |w| pm::block(w.capacity())) + prep.preview.as_ref().map_or(0, |p| pm::block(p.capacity()));
        (out.words, out.preview) = (prep.w, prep.preview);
        // A stitch at every seam: the words of the 8 positions before it and the 8 after it, inside the two pieces of
        // the seam; the first position after the seam at the middle of slot `n - 1 - i`. Made from the last seam to
        // the first: the positions come in order (the slots go down as `i` goes up), as a stable sort gave them.
        let mut count = 0;
        for i in (1..n).filter(|i| seam[*i]) {
            stitch(bw, cut, number, i, |_, _| count += 1);
        }
        if count > 0 {
            let mut tokens = Vec::with_capacity(count);
            for i in (1..n).rev().filter(|i| seam[*i]) {
                let before = tokens.len();
                stitch(bw, cut, number, i, |position, id| {
                    tokens.push(Token { offset_from: 0, offset_to: 0, position: position as usize, text: String::from(bw.word(id)), position_length: 1 })
                });
                out.counts.stitches += (tokens.len() > before) as u64;
            }
            held += pm::vec_bytes::<Token>(count) + tokens.iter().map(|t| pm::block(t.text.capacity())).sum::<usize>();
            out.stitches = Some(PreTokenizedString { text: String::new(), tokens });
        }
    }
    // What the plan holds is at most what it charged before; more is charged now and counted (`Account::late`):
    // never in a correct build (the tests assert 0).
    match held.checked_sub(lease.bytes()) {
        Some(more) if more > 0 => lease.late(more),
        _ => lease.set(held, Why::Plan).expect("a lease gives back"),
    }
    out.lease = Held(Some(lease));
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A word cache of a writer with the default limits (W, the words inside it).
    fn bw() -> BatchWords {
        BatchWords::new(Budget::new(budget::RELOAD_BYTES))
    }

    /// D249 quotes these sizes. A load counts its tables by `size_of` (`hour_bytes`, `Tables::bytes`), so a change of
    /// them is counted; this keeps the numbers of the doc true, and `table_bytes` an upper bound of a table that
    /// `of_load` makes (the counting allocator of `store::tests` checks it on whole loads).
    #[test]
    fn the_layout_of_a_table() {
        let sizes = [size_of::<PieceId>(), size_of::<Entry>(), size_of::<(u64, Entry)>(), size_of::<(PieceId, u64)>(), size_of::<(u64, u128)>()];
        assert_eq!(sizes, [32, 80, 96, 48, 32], "PieceId, Entry, the pairs of entries, by_id, texts: update D249");
        for n in [0, 1, 3, 7, 8, 14, 15, 16, 28, 29, 1_000, 65_536] {
            let m: HashMap<u64, Entry> = HashMap::with_capacity(n);
            assert!(m.capacity() >= n && pm::table_bytes(m.capacity(), size_of::<(u64, Entry)>()) == pm::table_bytes(n, size_of::<(u64, Entry)>()), "{n}: room {}", m.capacity());
        }
    }

    /// The plan as change 3b-2 wrote it (before the profile of D167, F69): a set of words in a `BTreeSet` with a
    /// `String` for each word of the text, the stitches by a filter of every word for each seam, the first own
    /// piece with the same identity by a walk of the pieces before. The plan of now must give the same, for every
    /// text (`the_plan_is_the_reference`).
    #[allow(clippy::all)]
    fn plan_reference(tables: &mut Tables, hour: i64, cut: &CutText, here: &Here, next: &mut u64) -> Option<Planned> {
        let limit = tables.limit;
        if !tables.hours.contains_key(&hour) {
            let t = Table::new(pm::unmetered());
            tables.hours.insert(hour, Hour::Table(t), Why::Test).unwrap();
        }
        let table = match tables.hours.get_mut(&hour).unwrap() {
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
                Is::Kept(_) => unreachable!("the plan of 3b-2 keeps no text"),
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
            table.entries.insert(number[i], Entry { id: cut.ids[i], pointed: false, glued: false, at }, Why::Test).unwrap();
            if is[i] == Is::New {
                table.by_id.insert(cut.ids[i], number[i], Why::Test).unwrap();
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
        out.pointers = (0..n).filter(|i| !own(is[*i])).map(|i| number[i]).collect::<BTreeSet<u64>>().into_iter().collect();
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
    use crate::cut::{Cutter, PieceHasher, TARGET};

    fn cut_text(text: &str, hour: i64, h: &PieceHasher) -> CutText {
        let c = Cutter::new(TARGET).cut(text);
        let mut from = 0;
        let ids: Vec<_> = c
            .pieces
            .iter()
            .map(|&(to, _)| {
                let id = h.piece(hour, &text.as_bytes()[from..to]);
                from = to;
                id
            })
            .collect();
        let hash = h.text(&ids, &text.as_bytes()[c.end..]);
        CutText { text: text.to_string(), pieces: c.pieces, end: c.end, ids, hash }
    }

    /// What a table holds, in a fixed order (for a compare of two tables).
    fn state(t: &Tables) -> String {
        let mut hours: Vec<String> = t
            .hours
            .iter()
            .map(|(h, x)| match x {
                Hour::Plain => format!("{h}: PLAIN"),
                Hour::Table(t) => {
                    let mut e: Vec<_> = t.entries.iter().map(|(n, e)| format!("{n}:{:?}", e)).collect();
                    let mut b: Vec<_> = t.by_id.iter().map(|(id, n)| format!("{id:?}>{n}")).collect();
                    e.sort();
                    b.sort();
                    format!("{h}: {e:?} {b:?}")
                }
            })
            .collect();
        hours.sort();
        format!("{hours:?} entries {} stop {:?}", t.entries, t.stop)
    }

    /// A small random source (xorshift).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// A text of `words` words of many kinds: made-up words, Han, escapes, a word too long to index, signs.
    fn words(r: &mut Rng, words: usize) -> String {
        let mut s = String::new();
        for _ in 0..words {
            match r.below(30) {
                0 => s.push_str(&"q".repeat(300)),
                1 => s.push_str("漢字かな"),
                2 => s.push_str("\\n\\u00e9 \"quoted\""),
                3 => s.push_str("... --- !!!"),
                4..=9 => s.push_str(["the", "and", "of", "Error", "TIMEOUT", "fn"][r.below(6) as usize]),
                _ => s.push_str(&format!("w{}", r.below(4000))),
            }
            s.push_str([" ", "\n", ", ", "\t"][r.below(4) as usize]);
        }
        s
    }

    /// A text cut by hand into pieces of 50 words of 6 bytes (300 bytes each), whose identities collide on purpose:
    /// piece k has the hash `k % 3` (and the length 300), so pieces with other bytes have one identity. Only inside
    /// one batch (the batch is in the hash): there a hit is compared byte for byte. Over two batches the identity
    /// is trusted (3.3): a forced collision there is no case of the rules (D171).
    fn colliding(r: &mut Rng, pieces: usize, batch: u64) -> CutText {
        let text: String = (0..pieces * 50).map(|_| format!("w{:04} ", r.below(3) * 1000 + r.below(4))).collect();
        CutText {
            pieces: (0..pieces).map(|k| (300 * (k + 1), 50 * (k + 1) as u32)).collect(),
            end: text.len(),
            ids: (0..pieces).map(|k| PieceId { hash: (batch as u128) << 8 | (k % 3) as u128, len: 300 }).collect(),
            hash: batch as u128, // not asked by a plan
            text,
        }
    }

    /// The plan of now against the plan of change 3b-2 (`plan_reference`), text for text, on two tables that get
    /// the same texts in the same order: every `Planned` and the tables after each text are the same. The texts are
    /// the shapes of 12.1: a history sent again with more after it, a block twice in one text, an input that is an
    /// output, the same piece again in one text, owners in the same batch (the compare of bytes) and in earlier
    /// batches, two hours, a small table limit (the stop place), and (with the hook of the hash) pieces of one
    /// length that have one hash and other bytes.
    #[test]
    fn the_plan_is_the_reference() {
        // What the plans made: [texts with a pointer, pointer pieces, seams, stitches, hits with other bytes, copies,
        // not learned, texts with W, the same piece again in one text, the cache emptied for room].
        let mut seen = [0u64; 10];
        for seed in 1..=40u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let h = PieceHasher::default();
            let limit = if seed % 4 == 0 { 9 } else { TABLE_LIMIT };
            let (mut new, mut old) = (Tables::new(limit, pm::unmetered()), Tables::new(limit, pm::unmetered()));
            let (mut next_new, mut next_old) = (0u64, 0u64);
            let mut history = String::new();
            let mut made: Vec<String> = Vec::new();
            for batch in 1..=6u64 {
                // The texts of this batch, [input, output] of each item, made before the plans (as the writer has
                // them in memory).
                let mut items: Vec<[String; 2]> = Vec::new();
                for _ in 0..1 + r.below(4) {
                    let mut text = match r.below(6) {
                        0 | 1 => { let n = 50 + r.below(300) as usize; format!("{history}{}", words(&mut r, n)) },
                        2 if !made.is_empty() => made[r.below(made.len() as u64) as usize].clone(),
                        3 => {
                            let n = 150 + r.below(200) as usize;
                            let block = words(&mut r, n);
                            format!("{block} {block}")
                        }
                        _ => {
                            let n = 60 + r.below(500) as usize;
                            words(&mut r, n)
                        }
                    };
                    if r.below(3) == 0 {
                        text.push_str(&words(&mut r, 5));
                    }
                    history = text.clone();
                    made.push(text.clone());
                    let n = r.below(80) as usize;
                    items.push([text, words(&mut r, n)]);
                }
                // Texts cut by hand with colliding identities (hits with other bytes, in a batch and in one text).
                let hand: Vec<CutText> = (0..2).map(|_| { let k = 2 + r.below(6) as usize; colliding(&mut r, k, batch) }).collect();
                for c in &hand {
                    items.push([c.text.clone(), String::new()]);
                }
                let texts: Vec<[Option<String>; 2]> = items.iter().map(|[a, b]| [Some(a.clone()), Some(b.clone())]).collect();
                // The words of the batch (dropped with it, as the writer does); a small cache in one seed in four
                // (gate 6: a byte limit of 1 MiB; every text fits an empty one. `a_full_cache_is_emptied` has the
                // shapes that surely empty it).
                pm::set_test_limit("words", (seed % 4 == 1).then_some(1 << 20));
                let mut words = bw();
                pm::set_test_limit("words", None);
                for (k, item) in items.iter().enumerate() {
                    let hour = (batch as i64 / 4) * 3_600_000;
                    for which in 0..2 {
                        if item[which].len() < crate::cut::CUT_FROM {
                            continue;
                        }
                        let by_hand = k + hand.len() >= items.len();
                        let cut = if by_hand && which == 0 {
                            let c = &hand[k + hand.len() - items.len()];
                            CutText { text: c.text.clone(), pieces: c.pieces.clone(), end: c.end, ids: c.ids.clone(), hash: c.hash }
                        } else {
                            cut_text(&item[which], hour.div_euclid(3_600_000), &h)
                        };
                        let here = Here { batch, item: k as u32, which: which as u8, texts: &texts };
                        let a = plan(&mut new, hour, &cut, &here, &mut next_new, &mut words);
                        seen[9] += words.budget().counts()[4];
                        assert_eq!(words.budget().counts()[..4], [0, 0, 0, 0], "seed {seed}: no text is whole, own or stopped for room");
                        let b = plan_reference(&mut old, hour, &cut, &here, &mut next_old);
                        if let Some(p) = &a {
                            let c = p.counts;
                            for (i, n) in [p.recipe.is_some() as u64, c.pointers, c.seams, c.stitches, c.other_bytes, c.copies, c.not_learned, p.words.is_some() as u64].into_iter().enumerate() {
                                seen[i] += n;
                            }
                            seen[8] += p.recipe.as_ref().is_some_and(|r| (1..r.len()).any(|i| r[..i].contains(&r[i]) && p.pointers.contains(&r[i]))) as u64;
                        }
                        // W as a set of words (its order is no part of the index: `IndexRecordOption::Basic`).
                        let set = |p: &Option<Planned>| p.as_ref().and_then(|p| p.words.as_ref()).map(|w| w.split(' ').map(str::to_string).collect::<BTreeSet<String>>());
                        assert_eq!(set(&a), set(&b), "seed {seed}, batch {batch}, item {k}, text {which}: W differs");
                        let rest = |p: &Option<Planned>| p.as_ref().map(|p| format!("{:?}", Planned { words: None, ..p.clone() }));
                        assert_eq!(rest(&a), rest(&b), "seed {seed}, batch {batch}, item {k}, text {which}: the plans differ");
                        assert_eq!(state(&new), state(&old), "seed {seed}, batch {batch}, item {k}: the tables differ");
                        assert_eq!(next_new, next_old);
                    }
                }
                if batch == 3 {
                    // A dirty hour: both PLAIN, and an old version lost in the other.
                    new.make_plain(0);
                    old.make_plain(0);
                }
            }
        }
        eprintln!("the_plan_is_the_reference saw {seen:?}");
        assert!(seen[..9].iter().all(|n| *n >= 3), "a shape is missing: {seen:?}");
    }

    /// Gate 6 (D-g6w-4): a word cache of 160 KiB that holds one of these texts but not three: each text has 1,500
    /// words of its own and points to itself (its second half is its first). The cache is emptied at a text boundary
    /// (no text becomes own text), every plan is the plan of 3b-2, and the cache never passed its limit.
    #[test]
    fn a_full_cache_is_emptied() {
        let h = PieceHasher::default();
        pm::set_test_limit("words", Some(160 << 10));
        let mut words = bw();
        pm::set_test_limit("words", None);
        let (mut new, mut old) = (Tables::new(TABLE_LIMIT, pm::unmetered()), Tables::new(TABLE_LIMIT, pm::unmetered()));
        let (mut a, mut b) = (0u64, 0u64);
        let texts: Vec<String> = (0..6).map(|t| { let half: String = (0..1500).map(|i| format!("t{t}x{i} ")).collect(); format!("{half}{half}") }).collect();
        let items: Vec<[Option<String>; 2]> = texts.iter().map(|t| [Some(t.clone()), None]).collect();
        for (k, t) in texts.iter().enumerate() {
            let cut = cut_text(t, 0, &h);
            let here = Here { batch: 1, item: k as u32, which: 0, texts: &items };
            let p = plan(&mut new, 0, &cut, &here, &mut a, &mut words).unwrap();
            let r = plan_reference(&mut old, 0, &cut, &here, &mut b).unwrap();
            assert!(p.recipe.is_some(), "text {k} points to itself");
            assert_eq!(format!("{:?}", Planned { words: None, ..p.clone() }), format!("{:?}", Planned { words: None, ..r.clone() }), "text {k}");
            let set = |p: &Planned| p.words.as_ref().map(|w| w.split(' ').map(str::to_string).collect::<BTreeSet<String>>());
            assert_eq!(set(&p), set(&r), "text {k}: W");
        }
        let c = words.budget().counts();
        assert!(c[4] >= 2 && c[2] == 0 && c[0] == 0, "emptied, never own, never whole: {c:?}");
    }

    /// 3.6 (gate 3c, 12.2 `failed_keep_has_no_side_effects`): a trial changes nothing in the table and takes no
    /// number, whether it fails or not; `keep` puts in only where the bytes are (and POINTED, GLUED as a plan sets
    /// them). A keep that fails at the last piece (one more piece than the old run, with the old text's hash given by
    /// hand); a text in another hour, a PLAIN hour, another hash, the old text in memory with other bytes: no trial.
    #[test]
    fn failed_keep_has_no_side_effects() {
        let h = PieceHasher::default();
        let (text, other): (String, String) = ((0..1500).map(|i| format!("w{} ", i * 7919 % 10007)).collect(), (0..400).map(|i| format!("o{i} ")).collect());
        let (cut, more) = (cut_text(&text, 0, &h), cut_text(&format!("{text}{other}"), 0, &h));
        assert!(cut.pieces.len() >= 3 && more.pieces.len() > cut.pieces.len());
        let texts = vec![[Some(text.clone()), None], [Some(other.clone()), None]];
        let mut tables = Tables::new(TABLE_LIMIT, pm::unmetered());
        let mut next = 0;
        let mut words = bw();
        let planned = plan(&mut tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut next, &mut words).unwrap();
        let (old, before, at) = (planned.own, state(&tables), next);
        // Another batch: the hash of the text is trusted.
        let here = Here { batch: 2, item: 0, which: 0, texts: &texts };
        // At the last piece: the pieces of the old text and one more, under the old text's hash.
        let last = CutText { hash: cut.hash, pieces: more.pieces[..cut.pieces.len() + 1].to_vec(), ids: more.ids[..cut.pieces.len() + 1].to_vec(), end: more.pieces[cut.pieces.len()].0, text: more.text.clone() };
        assert!(last.ids[..cut.pieces.len() - 1] == cut.ids[..cut.pieces.len() - 1], "the same pieces but the last ones");
        assert!(trial(&tables, 0, &last, &here, old, &mut words).is_none(), "the trial fails at the last piece");
        assert!(trial(&tables, 1, &cut, &here, old, &mut words).is_none(), "another hour: no table there");
        assert!(trial(&tables, 0, &CutText { hash: cut.hash ^ 1, ..cut_text(&text, 0, &h) }, &here, old, &mut words).is_none(), "another hash of the text");
        assert!(trial(&tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &[[Some(text.replacen("w0 ", "w9 ", 1)), None]] }, old, &mut words).is_none(), "the old text in memory with other bytes");
        let t = trial(&tables, 0, &cut, &here, old, &mut words).expect("the same text: the trial gives the old run again");
        assert_eq!((state(&tables), next), (before.clone(), at), "a trial, failed or not, leaves the table and the counter as they were");
        let there = Here { batch: 2, item: 5, which: 0, texts: &texts };
        adopt(&mut tables, 0, &cut, &there, &t);
        let kept = keep(&mut tables, 0, &cut, &there, t);
        assert_eq!(format!("{:?}", Planned { counts: PlanCounts::default(), ..kept }), format!("{:?}", Planned { counts: PlanCounts::default(), ..planned }), "the same part of the document");
        let moved = state(&tables);
        assert!(moved != before && moved.replace("Some((2, 5, 0,", "Some((1, 0, 0,") == before, "only where the bytes are changed: {moved}");
        tables.make_plain(0);
        assert!(trial(&tables, 0, &cut, &here, old, &mut words).is_none(), "a PLAIN hour: no trial");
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
        let mut tables = Tables::new(TABLE_LIMIT, pm::unmetered());
        let mut next = 0;
        let planned = plan(&mut tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut next, &mut bw()).expect("an hour with a table");
        let (first, count) = planned.own;
        assert_eq!((first, count as usize), (0, cut.pieces.len()));
        // All entries there, none POINTED: proved, and they go.
        let mut t2 = Tables::new(TABLE_LIMIT, pm::unmetered());
        plan(&mut t2, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut 0, &mut bw()).unwrap();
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
