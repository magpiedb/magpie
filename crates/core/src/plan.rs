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
//! The table (`table.rs`) is in memory only (D92). What is in it is exact: an entry is made when its piece is made, a flag when
//! its fact happens. An entry is also kept for an own piece that can never be the target of a pointer (a copy, a
//! piece whose hash hit other bytes: `alone`), so that row 1 of 3.7 can prove that nothing points to it (D158).
//!
//! Gate 6 (`budget.rs`, D-g6w-2 to D-g6w-6): every byte of a table, of the word cache and of the plan of a text is
//! charged to the writer's account W before it is made. The plan of a text runs in stages, and every stage that can
//! be refused comes before the first change of the table: the classification and its scratch; the words of a text
//! with a pointer (refused: its pointers become own pieces); what its document gets (refused: the text is whole);
//! the room of what the table learns (refused: the table stops learning, as at its entry limit). Then the changes
//! (numbers, entries, POINTED, GLUED), which cannot fail.
//!
//! In a load (D736, F210) the words of a text with a pointer come AFTER the changes of the table (`Planned::todo`): they
//! were most of the work of the writer thread, and they need nothing of the table but what the plan already knows. Their room
//! is taken before the changes (`Room`), so they cannot be refused later. `finish_all` makes the words of many texts side by
//! side, a trace on one thread. The order of the decisions, the numbers and the documents is the same as with no load.

use std::collections::HashMap;
use std::sync::Mutex;

use tantivy::tokenizer::PackedTokens;

use crate::cut::{PieceId, SLOT_POSITIONS};
use crate::piece_memory::{self as pm, Lease, Numbers, Phase, Refused, Why};
use crate::trace::KEPT_PREVIEW_CHARS;
use crate::tokenizer;

pub(crate) mod budget;
mod table;

pub(crate) use budget::{BatchWords, Budget};
use budget::{Place, Places, STITCH, WORDS_LATER, WORDS_NOW, WORDS_OF_A_HELPER, WORDS_WITH_NO_ROOM};
pub(crate) use table::{hour_bytes, hours_bytes, Tables};
use table::Table;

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

impl CutText {
    /// What it holds next to its text: itself, its pieces and their identities.
    pub fn side_bytes(&self) -> usize {
        size_of::<CutText>() + self.pieces.capacity() * size_of::<(usize, u32)>() + self.ids.capacity() * size_of::<PieceId>()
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
    /// The words around the seams, as the document holds them.
    pub stitches: Option<PackedTokens>,
    pub preview: Option<String>,
    /// Where the end bytes start.
    pub end: usize,
    /// Counts: new pieces, copies, pointer pieces, hits with other bytes, seams, stitches, entries the table did
    /// not learn (it stopped).
    pub counts: PlanCounts,
    /// A text of a load whose words are made later (`Room`): until `finish_all` only `own`, `end` and `counts` are there.
    pub todo: Option<Box<Todo>>,
    /// The bytes of all of the above, charged to W (the last field: it is given back after they are freed).
    pub lease: Held,
}

/// What the rest of a plan needs, once the table has changed: what each piece is, its number, the seams.
#[derive(Debug, Clone)]
pub(crate) struct Todo {
    is: Vec<Is>,
    number: Vec<u64>,
    seam: Vec<bool>,
    _lease: Held,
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
/// is made), W (the words of the pointer pieces that no own piece has, each once, in the order they first come), the
/// stored preview (a pointer piece starts inside the first 200 characters), and the room of
/// the stitches of every pair that can be a seam (`seam`: when they are known). Refused: nothing of the table changed;
/// the cache may hold records of this text's numbers, which the caller empties when the numbers are not taken.
fn words_in(bw: &mut BatchWords, cut: &CutText, is: &[Is], number: &[u64], seam: Option<&[bool]>, lease: &mut Lease) -> Result<Words, Refused> {
    let n = cut.pieces.len();
    for i in 0..n {
        bw.piece(number[i], &cut.text[start(cut, i)..cut.pieces[i].0], cut.pieces[i].1 - first_pos(cut, i))?;
    }
    let (count, bytes) = bw.choose((0..n).filter(|i| own(is[*i])).map(|i| number[i]), (0..n).filter(|i| !own(is[*i])).map(|i| number[i]))?;
    let mut w = None;
    if count > 0 {
        let len = bytes + count - 1;
        lease.grow(pm::block(len), Why::Plan)?;
        let mut out = String::with_capacity(len);
        for word in bw.chosen() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
        w = Some(out);
    }
    let preview = preview(cut, is, lease)?;
    // The stitches: every pair of pieces that are not both own can be a seam.
    let (mut tokens, mut bytes) = (0usize, 0usize);
    for i in (1..n).filter(|i| seam.map_or(!(own(is[*i - 1]) && own(is[*i])), |s| s[*i])) {
        stitch(bw, cut, number, i, |at, id| (tokens, bytes) = (tokens + 1, bytes + PackedTokens::word_bytes(at as usize, bw.word(id))));
    }
    if tokens > 0 {
        lease.grow(pm::block(PackedTokens::bytes_for(tokens, bytes)), Why::Plan)?;
    }
    Ok(Words { w, preview })
}

/// `words_in`; refused, the cache is emptied (a text boundary) and asked again once when it held earlier texts.
fn words(bw: &mut BatchWords, cut: &CutText, is: &[Is], number: &[u64], seam: Option<&[bool]>, lease: &mut Lease) -> Result<Words, Refused> {
    let had = bw.held();
    words_in(bw, cut, is, number, seam, lease).or_else(|refused| {
        lease.shrink(lease.bytes());
        if !had {
            return Err(refused);
        }
        bw.empty();
        bw.budget().count(4, 1);
        words_in(bw, cut, is, number, seam, lease).inspect_err(|_| lease.shrink(lease.bytes()))
    })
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
/// the counter of piece numbers. `room`: in a load, the words of a text with a pointer can be made later (`Planned::todo`).
pub(crate) fn plan(tables: &mut Tables, hour: i64, cut: &CutText, here: &Here, next: &mut u64, bw: &mut BatchWords, room: Option<&mut Room>) -> Option<Planned> {
    let _in = pm::enter(Phase::Writer);
    bw.batch(here.batch);
    if tables.plain(hour) {
        return None;
    }
    if tables.make(hour, Why::Hours).is_err() {
        bw.budget().count(1, 1);
        return None;
    }
    let n = cut.pieces.len();
    // The scratch (declared first: it is given back after the buffers it pays for are freed).
    let Ok(scratch) = bw.budget().w().lease(scratch_bytes(n), Why::Plan) else {
        bw.budget().count(0, 1);
        return None;
    };
    let table = tables.table(hour).expect("made above");
    let mut out = Planned { end: cut.end, ..Default::default() };
    let mut is = classify(table, bw.places(), cut, here, None, &mut out.counts).expect("a text with no old run is always planned");
    let mut to = *next;
    let mut number = numbers(&is, &mut to);
    let mut lease = bw.budget().w().empty();
    let (mut prep, mut later) = (None, false);
    if is.iter().any(|x| !own(*x)) {
        // The words: later, when they have their room now. Else now: refused, the pointers of this text become own pieces
        // (decided before anything of the table changes).
        later = room.is_some_and(|r| r.make(cut, &is, &number, table));
        if !later {
            bw.budget().count(WORDS_NOW, 1);
        }
        match (!later).then(|| words(bw, cut, &is, &number, None, &mut lease)) {
            None => {}
            Some(Ok(w)) => prep = Some(w),
            Some(Err(_)) => {
                bw.empty();
                bw.budget().count(2, 1);
                is.iter_mut().filter(|x| !own(**x)).for_each(|x| *x = Is::Alone);
                to = *next;
                number = numbers(&is, &mut to);
            }
        }
    }
    // What the document gets: no room, the text is whole (and the numbers of this text are not taken: the cache
    // forgets what it took for them).
    if !later && lease.grow(output_bytes(&is), Why::Plan).is_err() {
        if prep.is_some() {
            bw.empty();
        }
        bw.budget().count(0, 1);
        return None;
    }
    // 7. The room of what the table learns, all or nothing for the text: no room, it stops learning here.
    let own_count = is.iter().filter(|x| matches!(x, Is::New | Is::Alone)).count();
    let learnable = own_count.min(tables.room_left());
    let whole = own_count > 0 && learnable == own_count;
    if learnable > 0 {
        let new = is.iter().filter(|x| matches!(x, Is::New | Is::Alone)).take(learnable).filter(|x| **x == Is::New).count();
        if let Err(refused) = tables.table_mut(hour).expect("made above").room(learnable, new, whole) {
            tables.stop_at(*next); // the first own number of this text
            bw.budget().table_stopped(tables.charged(), refused.asked);
        }
    }
    // The tables of this trace with the room made above (the largest of one trace: the ledger of the window).
    bw.budget().tables_of_a_trace(tables.charged());
    // The changes, which cannot fail from here on.
    let first = *next;
    *next = to;
    out.own = (first, (*next - first) as u32);
    // A text with own pieces that the table learns whole: a later `upsert` with the same text can keep its part.
    if whole && !tables.stopped() {
        tables.table_mut(hour).expect("made above").add_text(first, cut.hash);
    }
    for i in 0..n {
        if !matches!(is[i], Is::New | Is::Alone) {
            continue;
        }
        if tables.room_left() == 0 {
            // The table stops learning: this number and every later one has no entry (known: no pointer to it).
            tables.stop_at(number[i]);
            out.counts.not_learned += 1;
            continue;
        }
        // An own piece that is never the target of a pointer (a copy, a hit with other bytes) has its entry, and is
        // not found by its identity: row 1 of 3.7 can prove that nothing points to it.
        tables.add(hour, &cut.ids[i], number[i], is[i] == Is::New);
        bw.put(number[i], place(cut, here, i));
    }
    out.counts.new = (0..n).filter(|i| is[*i] == Is::New).count() as u64;
    let mut seam = vec![false; n];
    mark(tables.table_mut(hour).expect("made above"), bw.places(), here, &is, &number, Some(&mut seam), &mut out.counts);
    if later {
        let mut scratch = scratch;
        let lists = pm::vec_bytes::<Is>(n) + pm::vec_bytes::<u64>(n) + pm::vec_bytes::<bool>(n);
        scratch.set((lists + pm::block(size_of::<Todo>())).min(scratch.bytes()), Why::Plan).expect("a lease gives back");
        out.todo = Some(Box::new(Todo { is, number, seam, _lease: Held(Some(scratch)) }));
        return Some(out);
    }
    Some(finish(bw, cut, &is, &number, &seam, prep, out, lease))
}

/// The room of the texts of a load whose words are made later, side by side (`finish_all`): what they need at most, held
/// by one lease of W from before the table changes until they are made. So nothing can be refused after the change.
/// (Words were 24 to 66% of the time of the one writer thread of a load with pieces: F210.)
pub(crate) struct Room {
    lease: Lease,
    /// The limit of the word cache.
    cache: usize,
}

/// What the rests of the plans of one step of `finish_all` may need, in W, next to the word cache.
const LATER_BYTES: usize = 48 << 20;
/// What `Room` leaves free in W: for the tables of the batch in work. A table with no room would stop learning.
const LEFT_FOR_TABLES: usize = 16 << 20;

impl Room {
    pub fn new(budget: &Budget) -> Room {
        Room { lease: budget.w().empty(), cache: budget.words().limit() }
    }

    /// Gives the room back: every text that has a part of it is finished, or is finished next.
    pub fn free(&mut self) {
        self.lease.shrink(self.lease.bytes());
    }

    /// Does a text wait for its words?
    pub fn taken(&self) -> bool {
        self.lease.bytes() > 0
    }

    /// Do these texts need the room that the waiting ones hold? Then those are finished first. (A guess: `make` counts.)
    pub fn full<'a>(&self, cuts: impl Iterator<Item = &'a CutText> + Clone) -> bool {
        let more = cuts.clone().map(|c| 3 * c.text.len() + (64 << 10)).sum::<usize>();
        self.taken()
            && (self.lease.bytes() + more > self.cache + LATER_BYTES || self.lease.account().room() < more + LEFT_FOR_TABLES || cuts.clone().any(|c| !self.fits(c)))
    }

    /// Do the words of the text surely fit an empty word cache? In lower case a text has at most one and a half times its
    /// bytes, and a position has at most two words (`tokenizer::Words::variant`). A word takes 31 bytes of the lists and of
    /// the index of the cache, each of them holds its old buffer while it grows, and 4 bytes in the record of each piece.
    fn fits(&self, cut: &CutText) -> bool {
        let (bytes, tokens) = most(cut);
        (3 * bytes).saturating_add(70 * tokens).saturating_add(512 * cut.pieces.len() + (64 << 10)) <= self.cache
    }

    /// Makes room for the rest of the plan of one text (`words`, `output_bytes`), and once for a full word cache. False: the
    /// words do not surely fit an empty cache, or W has no room. Then they are made now.
    fn make(&mut self, cut: &CutText, is: &[Is], number: &[u64], table: &Table) -> bool {
        let (bytes, tokens) = most(cut);
        let seams = (1..is.len()).filter(|&i| !glued(is, number, table, i)).count();
        let stitched = (4 * STITCH as usize * seams).min(2 * tokens);
        let need = pm::block(bytes + tokens)
            .saturating_add(pm::block(4 * KEPT_PREVIEW_CHARS))
            // The stitches: a word has at most 10 bytes of numbers and 384 of text, and is in two of them at most.
            .saturating_add(pm::block(PackedTokens::bytes_for(stitched, 10 * stitched + (384 * stitched).min(2 * bytes))))
            .saturating_add(output_bytes(is))
            .saturating_add(if self.taken() { 0 } else { self.cache });
        self.fits(cut) && self.lease.account().room() >= need.saturating_add(LEFT_FOR_TABLES) && self.lease.grow(need, Why::Plan).is_ok()
    }
}

/// The most bytes in lower case, and the most words, that a cut text has.
fn most(cut: &CutText) -> (usize, usize) {
    (cut.text.len() + cut.text.len() / 2, 2 * cut.pieces.last().map_or(0, |p| p.1 as usize))
}

/// One text whose plan `finish_all` finishes: the number of its trace, and the text.
pub(crate) type Rest<'a> = (u64, &'a CutText, &'a mut Planned);

/// Finishes the plans of these texts (`Planned::todo`) on up to `threads` threads, this one is one of them. The texts of
/// a trace stay together and in their order: they have the same pieces, and a thread reads the words of a piece once.
/// The room that `Room` made for them is free now. What a text gets does not depend on the thread or on the others.
pub(crate) fn finish_all(budget: &Budget, threads: usize, mut rests: Vec<Rest>) {
    rests.sort_by_key(|r| r.0);
    let mut traces: Vec<&mut [Rest]> = rests.chunk_by_mut(|a, b| a.0 == b.0).collect();
    // The largest first: the last thread to end then ends soon after the others.
    traces.sort_by_key(|t| std::cmp::Reverse(t.iter().map(|r| r.1.text.len()).sum::<usize>()));
    let threads = threads.min(traces.len());
    let (queue, left) = (Mutex::new(traces.into_iter()), Mutex::new(Vec::new()));
    let work = |note: usize| {
        let mut bw = BatchWords::new(budget.clone());
        loop {
            let Some(trace) = queue.lock().unwrap().next() else { return };
            for rest in trace {
                match finish_one(&mut bw, rest.1, rest.2) {
                    Ok(()) => budget.count(note, 1),
                    // The other threads have the room of the cache now.
                    Err(_) => left.lock().unwrap().push(rest),
                }
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            // No thread left in the system: the others do the work.
            let _ = std::thread::Builder::new().name("magpie-words".into()).spawn_scoped(s, || work(WORDS_OF_A_HELPER));
        }
        work(WORDS_LATER);
    });
    for (_, cut, plan) in left.into_inner().unwrap() {
        // Alone, with an empty cache, a text has its room (`Room::make`). A refusal here is a wrong count of ours: the table
        // has the pieces already, so the text is finished with no limit, and it is counted.
        match finish_one(&mut BatchWords::new(budget.clone()), cut, plan) {
            Ok(()) => budget.count(WORDS_LATER, 1),
            Err(_) => {
                budget.count(WORDS_WITH_NO_ROOM, 1);
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| eprintln!("magpiedb: a load made the words of a text of {} bytes with memory that its limit does not count. No data is wrong or lost. Please report this line.", cut.text.len()));
                rest_of(&mut BatchWords::new(Budget::unmetered()), cut, plan).expect("an account with no limit");
            }
        }
    }
}

/// The rest of one plan (`rest_of`), in the phase of the writer: its bytes are of W.
fn finish_one(bw: &mut BatchWords, cut: &CutText, plan: &mut Planned) -> Result<(), Refused> {
    let _in = pm::enter(Phase::Writer);
    rest_of(bw, cut, plan)
}

/// The rest of one plan: its words and what the document gets. Refused: nothing changed.
fn rest_of(bw: &mut BatchWords, cut: &CutText, plan: &mut Planned) -> Result<(), Refused> {
    let Some(todo) = &plan.todo else { return Ok(()) };
    let mut lease = bw.budget().w().empty();
    let prep = words(bw, cut, &todo.is, &todo.number, Some(&todo.seam), &mut lease)?;
    lease.grow(output_bytes(&todo.is), Why::Plan)?;
    let mut out = std::mem::take(plan);
    let todo = out.todo.take().expect("looked at above");
    *plan = finish(bw, cut, &todo.is, &todo.number, &todo.seam, Some(prep), out, lease);
    Ok(())
}

/// Step 8 of 3.5: is piece `i` glued to the one before it? Two own pieces, or two pointers whose numbers follow each other
/// when the table says it of the first.
fn glued(is: &[Is], number: &[u64], table: &Table, i: usize) -> bool {
    match (own(is[i - 1]), own(is[i])) {
        (true, true) => true,
        (false, false) => number[i] == number[i - 1] + 1 && table.glued(number[i - 1]),
        _ => false,
    }
}

/// Where the bytes of piece `i` of a text of the batch in work are.
fn place(cut: &CutText, here: &Here, i: usize) -> Place {
    Place { item: here.item, which: here.which, from: start(cut, i) as u32, to: cut.pieces[i].0 as u32 }
}

/// Steps 5 and 6 of 3.5: what each piece of the text is. `old`: the own run of the old version of a text that may
/// keep its part (3.6): a piece whose entry has a number of it is own (`Kept`), and an entry of it with other bytes
/// (its owner's bytes are in memory) is None: the text is not kept. Nothing in the table changes. Its scratch is
/// charged by the caller (`scratch_bytes`).
fn classify(table: &Table, places: &Places, cut: &CutText, here: &Here, old: Option<&std::ops::Range<u64>>, counts: &mut PlanCounts) -> Option<Vec<Is>> {
    let text = cut.text.as_str();
    let n = cut.pieces.len();
    let bytes = |i: usize| &text[start(cut, i)..cut.pieces[i].0];
    // 5. Each piece by its identity. The earlier NEW pieces of this text by identity: the first of them with the
    // same bytes makes this one the same piece again (a map to the first and the last of a chain, in their order: a
    // text of a long history has hundreds of pieces).
    let mut is: Vec<Is> = Vec::with_capacity(n);
    let mut new_here: HashMap<PieceId, (u32, u32), Numbers> = HashMap::with_capacity_and_hasher(n, Numbers::default());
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
        let x = match (table.find(&id), first) {
            (_, Some(j)) => Is::Again(j),
            (Some(number), None) => {
                // The owner is a span of this batch (or this span): its bytes are in memory. Else the hash is trusted (3.3).
                let same = places.get(&number).is_none_or(|p| {
                    here.texts.get(p.item as usize).and_then(|t| t[p.which as usize].as_deref()).is_some_and(|t| &t[p.from as usize..p.to as usize] == bytes(i))
                });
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
    bw.batch(here.batch);
    let table = tables.table(hour)?;
    if old.1 == 0 || table.text(old.0) != Some(cut.hash) {
        return None;
    }
    // The old text is of a span of this batch: its bytes are in memory, and they are compared (3.3).
    if bw.places().get(&old.0).is_some_and(|p| here.texts.get(p.item as usize).and_then(|t| t[p.which as usize].as_deref()) != Some(cut.text.as_str())) {
        return None;
    }
    let n = cut.pieces.len();
    let Ok(scratch) = bw.budget().w().lease(scratch_bytes(n), Why::Keep) else {
        bw.budget().count(5, 1);
        return None;
    };
    let run = old.0..old.0 + old.1 as u64;
    let mut out = Planned { end: cut.end, own: old, ..Default::default() };
    let is = classify(table, bw.places(), cut, here, Some(&run), &mut out.counts)?;
    let mut next = old.0;
    let number = numbers(&is, &mut next);
    let same = next == run.end
        && (0..is.len()).all(|i| match is[i] {
            Is::Kept(m) => number[i] == m,
            Is::New | Is::Alone => table.contains(number[i]),
            Is::Pointer(_) | Is::Again(_) => true,
        });
    if !same {
        return None;
    }
    let mut lease = bw.budget().w().empty();
    let mut prep = None;
    if is.iter().any(|x| !own(*x)) {
        match words(bw, cut, &is, &number, None, &mut lease) {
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
        seam[i] = !glued(&is, &number, table, i);
    }
    out.counts.seams = seam.iter().filter(|s| **s).count() as u64;
    let planned = finish(bw, cut, &is, &number, &seam, prep, out, lease);
    Some(Trial { is, number, planned, _scratch: scratch })
}

/// A text that keeps its part (3.6), as the trial found it, with what its document gets.
pub(crate) struct Trial {
    is: Vec<Is>,
    number: Vec<u64>,
    planned: Planned,
    _scratch: Lease,
}

/// 3.6: the entries of the own pieces of a kept text say that their bytes are this span's (`at`: this batch, item
/// and text). For EVERY kept text of a span before any of them is finished (`keep`): a pointer of one kept text into
/// the other is then a pointer to the span itself, which sets no POINTED (D159; the review of gate 3c found a
/// POINTED that the version before left, and a needless rebuild).
pub(crate) fn adopt(cut: &CutText, here: &Here, t: &Trial, bw: &mut BatchWords) {
    let _in = pm::enter(Phase::Writer);
    bw.batch(here.batch);
    for i in (0..t.is.len()).filter(|i| own(t.is[*i])) {
        bw.put(t.number[i], place(cut, here, i));
    }
}

/// 3.6: a trial put into the table (after `adopt`): POINTED and GLUED as a plan sets them; no entry is made and no
/// number is taken. The document's part was made by the trial from the text that came (the values, the end bytes,
/// W, the stitches, the preview): nothing here can fail.
pub(crate) fn keep(tables: &mut Tables, hour: i64, here: &Here, t: Trial, bw: &BatchWords) -> Planned {
    let _in = pm::enter(Phase::Writer);
    let table = tables.table_mut(hour).expect("a kept text has the table of its hour");
    let Trial { _scratch, is, number, mut planned } = t;
    let seams = planned.counts.seams;
    mark(table, bw.places(), here, &is, &number, None, &mut planned.counts);
    debug_assert_eq!(planned.counts.seams, seams);
    planned.counts.seams = seams;
    planned
}

/// Steps 7 and 8 of 3.5, the changes of the table: POINTED for a pointer of another span, GLUED for two own pieces
/// next to each other; and (`seam`) the seams, a pair that is not glued.
fn mark(table: &mut Table, places: &Places, here: &Here, is: &[Is], number: &[u64], seam: Option<&mut Vec<bool>>, counts: &mut PlanCounts) {
    let n = is.len();
    // POINTED: for a pointer of another span. A pointer to a piece of this same span (made in this plan or in its
    // other text) is not: when the span goes, all its texts go with it.
    for i in 0..n {
        if let Is::Pointer(x) = is[i] {
            counts.pointers += 1;
            if places.get(&x).is_none_or(|p| p.item != here.item) {
                assert!(table.point(x), "a pointer has its entry");
            }
        }
    }
    // 8. Glued pairs and seams.
    let mut seams = 0;
    let mut out = seam;
    for i in 1..n {
        if own(is[i - 1]) && own(is[i]) {
            table.glue(number[i - 1]);
        }
        let glued = glued(is, number, table, i);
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
        let (mut count, mut bytes) = (0, 0);
        for i in (1..n).filter(|i| seam[*i]) {
            let before = count;
            stitch(bw, cut, number, i, |at, id| (count, bytes) = (count + 1, bytes + PackedTokens::word_bytes(at as usize, bw.word(id))));
            out.counts.stitches += (count > before) as u64;
        }
        if count > 0 {
            let mut packed = PackedTokens::new(count, PackedTokens::bytes_for(count, bytes));
            for i in (1..n).rev().filter(|i| seam[*i]) {
                stitch(bw, cut, number, i, |at, id| packed.push(at as usize, bw.word(id)));
            }
            held += pm::block(packed.capacity());
            out.stitches = Some(packed);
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

    /// The table as change 3b-2 had it: two maps, each entry with the place of its bytes.
    #[derive(Debug)]
    struct Entry {
        id: PieceId,
        pointed: bool,
        glued: bool,
        at: Option<(u64, u32, u8, u32, u32)>,
    }
    #[derive(Default)]
    struct OldTable {
        entries: HashMap<u64, Entry>,
        by_id: HashMap<PieceId, u64>,
    }
    struct OldTables {
        /// `None`: PLAIN.
        hours: HashMap<i64, Option<OldTable>>,
        entries: usize,
        limit: usize,
        stop: Option<u64>,
    }
    impl OldTables {
        fn new(limit: usize) -> OldTables {
            OldTables { hours: HashMap::new(), entries: 0, limit, stop: None }
        }
        fn make_plain(&mut self, hour: i64) {
            self.entries -= self.hours.insert(hour, None).flatten().map_or(0, |t| t.entries.len());
        }
    }

    /// The plan as change 3b-2 wrote it (before the profile of D167, F69): a set of words in a `BTreeSet` with a
    /// `String` for each word of the text, the stitches by a filter of every word for each seam, the first own
    /// piece with the same identity by a walk of the pieces before. The plan of now must give the same, for every
    /// text (`the_plan_is_the_reference`).
    #[allow(clippy::all)]
    fn plan_reference(tables: &mut OldTables, hour: i64, cut: &CutText, here: &Here, next: &mut u64) -> Option<Planned> {
        let limit = tables.limit;
        let table = tables.hours.entry(hour).or_insert_with(|| Some(OldTable::default())).as_mut()?;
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
                    let e = &table.entries[&number];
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
            out.stitches = Some(packed(PreTokenizedString { text: String::new(), tokens }));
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
    use tantivy::tokenizer::{PreTokenizedString, Token};

    /// The stitches as a list of tokens (as they were made before D758), packed: a document gets the same from both.
    fn packed(x: PreTokenizedString) -> PackedTokens {
        let words = x.tokens.iter().map(|t| PackedTokens::word_bytes(t.position, &t.text)).sum();
        let mut p = PackedTokens::new(x.tokens.len(), PackedTokens::bytes_for(x.tokens.len(), words));
        x.tokens.iter().for_each(|t| p.push(t.position, &t.text));
        assert_eq!(p.capacity(), x.packed_bytes(), "the room of the stitches");
        let field = tantivy::schema::Field::from_field_id(3);
        let (mut a, mut b) = (tantivy::TantivyDocument::new(), tantivy::TantivyDocument::new());
        a.add_packed_tokens(field, &p);
        b.add_pre_tokenized_text(field, x);
        (a.shrink_to_fit(), b.shrink_to_fit());
        assert!(a == b && a.held_bytes() == b.held_bytes(), "the document of the stitches");
        p
    }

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

    /// What a table holds, in a fixed order (for a compare with the old table): each piece with its number, its identity,
    /// POINTED, GLUED, and: it is found by its identity.
    fn state(t: &Tables) -> String {
        let hours: Vec<String> = t.in_order().into_iter().map(|(h, x)| format!("{h}: {:?}", x.map(|t| t.pieces().collect::<Vec<_>>()))).collect();
        format!("{hours:?} entries {} stopped {}", t.entries(), t.stopped())
    }
    fn old_state(t: &OldTables) -> String {
        let mut hours: Vec<_> = t.hours.iter().collect();
        hours.sort_by_key(|(h, _)| **h);
        let pieces = |t: &OldTable| {
            let mut v: Vec<_> = t.entries.iter().map(|(n, e)| (*n, e.id, e.pointed, e.glued, t.by_id.get(&e.id) == Some(n))).collect();
            v.sort_by_key(|x| x.0);
            v
        };
        let hours: Vec<String> = hours.into_iter().map(|(h, x)| format!("{h}: {:?}", x.as_ref().map(pieces))).collect();
        format!("{hours:?} entries {} stopped {}", t.entries, t.stop.is_some())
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
    ///
    /// And the plan of a load, whose words are made later on three threads (`finish_all`): the same plan, W word for word.
    /// In one seed of five the word cache has no room at all by then: the texts are finished all the same.
    #[test]
    fn the_plan_is_the_reference() {
        let mut side = [0u64; 4];
        // What the plans made: [texts with a pointer, pointer pieces, seams, stitches, hits with other bytes, copies,
        // not learned, texts with W, the same piece again in one text, the cache emptied for room].
        let mut seen = [0u64; 10];
        for seed in 1..=40u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let h = PieceHasher::default();
            let limit = if seed % 4 == 0 { 9 } else { TABLE_LIMIT };
            let (mut new, mut old) = (Tables::new(limit, pm::unmetered()), OldTables::new(limit));
            let (mut next_new, mut next_old) = (0u64, 0u64);
            let (mut load, mut next_load) = (Tables::new(limit, pm::unmetered()), 0u64);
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
                let mut words_load = bw();
                pm::set_test_limit("words", None);
                let mut room = Room::new(words_load.budget());
                let mut later: Vec<(u64, CutText, Planned, String)> = Vec::new();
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
                        let a = plan(&mut new, hour, &cut, &here, &mut next_new, &mut words, None);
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
                        assert_eq!(state(&new), old_state(&old), "seed {seed}, batch {batch}, item {k}: the tables differ");
                        assert_eq!(next_new, next_old);
                        let c = plan(&mut load, hour, &cut, &here, &mut next_load, &mut words_load, Some(&mut room));
                        assert_eq!((state(&load), next_load, c.is_some()), (state(&new), next_new, a.is_some()), "seed {seed}, batch {batch}, item {k}: the load");
                        if let (Some(a), Some(c)) = (a, c) {
                            later.push((k as u64 % 5, cut, c, format!("{a:?}")));
                        }
                    }
                }
                words_load.empty();
                room.free();
                if seed % 5 == 0 {
                    words_load.budget().words().refuse_from_now(1, 0);
                }
                finish_all(words_load.budget(), 3, later.iter_mut().map(|(trace, cut, plan, _)| (*trace, &*cut, plan)).collect());
                for (_, _, plan, want) in &later {
                    assert_eq!(&format!("{plan:?}"), want, "seed {seed}, batch {batch}: a plan that is finished later");
                }
                (0..4).for_each(|i| side[i] += words_load.budget().w().notes()[WORDS_NOW + i]);
                drop(later);
                assert_eq!(words_load.budget().w().reserved(), words_load.places().bytes(), "every byte is given back");
                if batch == 3 {
                    // A dirty hour: both PLAIN, and an old version lost in the other.
                    new.make_plain(0);
                    old.make_plain(0);
                    load.make_plain(0);
                }
            }
        }
        eprintln!("the_plan_is_the_reference saw {seen:?}, words made {side:?}");
        assert!(side[0] == 0 && side[1..].iter().all(|n| *n >= 3), "[now, later, by a helper, with no room]: {side:?}");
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
        let (mut new, mut old) = (Tables::new(TABLE_LIMIT, pm::unmetered()), OldTables::new(TABLE_LIMIT));
        let (mut a, mut b) = (0u64, 0u64);
        let texts: Vec<String> = (0..6).map(|t| { let half: String = (0..1500).map(|i| format!("t{t}x{i} ")).collect(); format!("{half}{half}") }).collect();
        let items: Vec<[Option<String>; 2]> = texts.iter().map(|t| [Some(t.clone()), None]).collect();
        for (k, t) in texts.iter().enumerate() {
            let cut = cut_text(t, 0, &h);
            let here = Here { batch: 1, item: k as u32, which: 0, texts: &items };
            let p = plan(&mut new, 0, &cut, &here, &mut a, &mut words, None).unwrap();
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
        let planned = plan(&mut tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut next, &mut words, None).unwrap();
        let (old, before, at) = (planned.own, state(&tables), next);
        assert!(trial(&tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &[[Some(text.replacen("w0 ", "w9 ", 1)), None]] }, old, &mut words).is_none(), "the old text in memory with other bytes");
        // Another batch: the hash of the text is trusted.
        let here = Here { batch: 2, item: 0, which: 0, texts: &texts };
        // At the last piece: the pieces of the old text and one more, under the old text's hash.
        let last = CutText { hash: cut.hash, pieces: more.pieces[..cut.pieces.len() + 1].to_vec(), ids: more.ids[..cut.pieces.len() + 1].to_vec(), end: more.pieces[cut.pieces.len()].0, text: more.text.clone() };
        assert!(last.ids[..cut.pieces.len() - 1] == cut.ids[..cut.pieces.len() - 1], "the same pieces but the last ones");
        assert!(trial(&tables, 0, &last, &here, old, &mut words).is_none(), "the trial fails at the last piece");
        assert!(trial(&tables, 1, &cut, &here, old, &mut words).is_none(), "another hour: no table there");
        assert!(trial(&tables, 0, &CutText { hash: cut.hash ^ 1, ..cut_text(&text, 0, &h) }, &here, old, &mut words).is_none(), "another hash of the text");
        let t = trial(&tables, 0, &cut, &here, old, &mut words).expect("the same text: the trial gives the old run again");
        assert_eq!((state(&tables), next), (before.clone(), at), "a trial, failed or not, leaves the table and the counter as they were");
        let there = Here { batch: 2, item: 5, which: 0, texts: &texts };
        adopt(&cut, &there, &t, &mut words);
        let kept = keep(&mut tables, 0, &there, t, &words);
        assert_eq!(format!("{:?}", Planned { counts: PlanCounts::default(), ..kept }), format!("{:?}", Planned { counts: PlanCounts::default(), ..planned }), "the same part of the document");
        assert_eq!(state(&tables), before, "only where the bytes are changed");
        assert!((old.0..old.0 + old.1 as u64).all(|n| words.places().get(&n).is_some_and(|p| p.item == 5)), "the bytes of the own pieces are the ones of this span");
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
        let planned = plan(&mut tables, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut next, &mut bw(), None).expect("an hour with a table");
        let (first, count) = planned.own;
        assert_eq!((first, count as usize), (0, cut.pieces.len()));
        // All entries there, none POINTED: proved, and they go.
        let mut t2 = Tables::new(TABLE_LIMIT, pm::unmetered());
        plan(&mut t2, 0, &cut, &Here { batch: 1, item: 0, which: 0, texts: &texts }, &mut 0, &mut bw(), None).unwrap();
        assert!(t2.lose(0, first, count));
        assert_eq!(t2.entries(), 0);
        // One entry missing below the stop place (there is none: the table learned all): a doubt, nothing goes.
        assert!(tables.lose(0, first + 1, 1));
        let before = tables.entries();
        assert!(!tables.lose(0, first, count), "a missing entry below the stop place was taken as no pointer");
        assert_eq!(tables.entries(), before, "a lose that proves nothing takes nothing out");
        // At or above the stop place: no entry, and known to have no pointer.
        tables.stop_at(first + 1);
        assert!(tables.lose(0, first, count));
    }
}
