//! Gate 6, step 2 (D-g6w-2 to D-g6w-6; the design of gate 6, 2.1 and 2.2): the byte budget of the writer's pieces,
//! account W. What it pays for, each by a lease that moves with its buffer (`piece_memory`):
//!
//! - the tables of every trace that shares (`plan::Tables`): each list and its index, made again before it grows;
//! - the places of the own pieces of the batch in work (`Places`);
//! - the word cache of a batch (`BatchWords`), a sublimit of `WORD_BYTES` inside W;
//! - the plan of one text: its scratch while it is planned, and what its document gets (`plan::Planned`) until the
//!   document is made;
//! - in a load the room of the texts whose words are made later (`plan::Room`), until they are made: at most 48 MiB and one
//!   word cache, and 16 MiB stay free for the tables;
//! - a load (gate 3d): everything it holds while it runs, in the reload sublimit of `RELOAD_BYTES` inside W, by a
//!   lease that grows as the load needs it (`load::load_in`); the tables it makes are W's own from their birth
//!   (`load::Stage::give`, `Tables::of_load`).
//!
//! Under pressure nothing that is accepted fails (design 2.2): a text with no room for its plan is written whole; a
//! text with a pointer whose words do not fit, even in an empty cache, becomes own text (its pointers are own pieces,
//! decided before anything of the table changes; in a load a text that finds no room to wait gets its words at once);
//! a table with no room for what it would learn stops learning (its stop place, as at `TABLE_LIMIT`); a trial (3.6) with no room fails, and the text follows the rules of a changed
//! text (row 1, or a dirty hour and its rebuild). Between two operations the store evicts the tables of committed traces
//! (the facts stay in the cache, D677), and asks for a commit when the pending tables alone hold W (`Budget::pressed`).
//!
//! What W does NOT hold (design 2.1, D-g6w-3 and D349): the facts of the cache (`trace_cache_spans` bounds them,
//! the same with pieces on and off; the facts a load makes are in its lease only until they are published), the
//! pending facts, the caller's prepared spans and their cut texts, the documents and Tantivy's indexing.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;

use crate::piece_memory::{self as pm, Account, BMap, BString, BTable, BVec, Lease, Numbers, Phase, Refused, Why};
use crate::tokenizer;

/// W: what the pieces of one writer may hold at once (design 2.1: a proposed starting value, not a measured safe
/// default). Not a bound of the process: see the module doc.
pub(crate) const WRITER_BYTES: usize = 128 << 20;
/// The word cache of a batch, inside W.
pub(crate) const WORD_BYTES: usize = 16 << 20;
/// The reload sublimit (gate 3d), inside W: the most a load holds at once, the byte limit of D248
/// (`load::LOAD_BYTES`). A limit, never a take: a load reserves what it needs (D350).
pub(crate) const RELOAD_BYTES: usize = crate::load::LOAD_BYTES as usize;
const _: () = assert!(WORD_BYTES + RELOAD_BYTES < WRITER_BYTES);

/// The buffers for the words that are not ASCII (`tokenizer::each_word`), besides their bytes (the allocator's rounding).
const TOOL_BASE: usize = 4096;
/// These two buffers hold at most a word each, folded (at most 1.5 times its bytes), in a `String` that grows by
/// doubling: at most 6 times the bytes of the largest piece, charged before.
const TOOL_PER_BYTE: usize = 6;

/// The positions on each side of a seam that its stitch holds (D89).
pub(super) const STITCH: u32 = 8;

/// The counts of the budget, on the account W (`Account::notes`, by these numbers; the store adds 6 to 9).
#[allow(dead_code)] // the names, for a reader of `Account::notes` (the tests read the numbers)
pub const COUNT_NAMES: [&str; 11] = [
    "texts whole: no room for the plan",
    "texts whole: no room for a new hour",
    "texts own: no room for their words",
    "tables stopped: no room for what they learn",
    "word cache emptied: no room",
    "trials failed: no room",
    "loads refused: no room in W or its reload sublimit",
    "cached traces evicted for room",
    "bytes of the tables evicted",
    "commits asked for room",
    // Gate 6, row F4 of the window (G6-D26): of the tables stopped (3), those whose trace ALONE did not fit in
    // W: its own tables and the growth it was refused are more than W, so no eviction of other traces could have
    // made the room. (The others stopped because many traces held W together.)
    "tables stopped: the trace alone did not fit in W (its tables and the growth it was refused)",
];

/// Gate 6, row F4: two notes of W that are highest values, not counts (`Account::note_max`): the largest tables of
/// one trace after a text it planned or a load it published, and the largest tables of a trace when they stopped.
pub const LARGEST_TABLES: usize = 11;
pub const LARGEST_TABLES_AT_A_STOP: usize = 12;

/// Notes of W: the texts with a pointer by who made their words. The writer thread before the table changed (all of them
/// outside a load); in a load after it (`plan::finish_all`) the writer thread, or a thread next to it; and a text that had
/// no room then (0 in a correct build).
pub const WORDS_NOW: usize = 13;
pub const WORDS_LATER: usize = 14;
pub const WORDS_OF_A_HELPER: usize = 15;
pub const WORDS_WITH_NO_ROOM: usize = 16;
/// Note of W: the most documents of a batch that waited at once (in a load, for the words of a text with a pointer).
pub const MOST_WAITING: usize = 17;

/// The accounts of one writer: W, and inside it the word cache and the reload sublimit (of the phase `Load`: its
/// blocks are a load's own, `piece_memory::Account::sub_as`). The counts are on W (`COUNT_NAMES`).
#[derive(Clone)]
pub(crate) struct Budget {
    w: Arc<Account>,
    words: Arc<Account>,
    reload: Arc<Account>,
}

impl Budget {
    /// `reload`: the limit of the reload sublimit (`RELOAD_BYTES`, or what a test set: `testing::LOAD_LIMITS`). Test
    /// hooks (`piece_memory::set_test_limit`, `set_test_refusal`): the names `writer`, `words` and `reload`.
    pub fn new(reload: usize) -> Budget {
        Budget::make(WRITER_BYTES, WORD_BYTES, reload)
    }
    /// The accounts of a writer with a W of `writer` bytes (the hidden hook `testing::WRITER_BYTES` of the gate 6
    /// window, rows F3 and F4: a writer cache too small for the working set, a trace that grows over it). The
    /// sublimits keep the shape of the constants: the word cache an eighth of W and the reload sublimit a quarter
    /// (at most their constants, and the reload sublimit at most `reload`). With `WRITER_BYTES` this is `new`.
    pub fn of(writer: usize, reload: usize) -> Budget {
        Budget::make(writer, WORD_BYTES.min(writer / 8), reload.min(writer / 4))
    }
    fn make(writer: usize, words: usize, reload: usize) -> Budget {
        let w = Account::new("writer", Phase::Writer, writer);
        let words = w.sub("words", words);
        let reload = w.sub_as("reload", Phase::Load, reload);
        Budget { w, words, reload }
    }
    /// With no limit and no phase: for what must not fail (`plan::finish_all`).
    pub fn unmetered() -> Budget {
        let a = pm::unmetered();
        Budget { w: a.clone(), words: a.clone(), reload: a.clone() }
    }
    /// The word cache's sublimit (for the ledger of a store: `testing::ledger`).
    pub fn words(&self) -> &Arc<Account> {
        &self.words
    }
    pub fn w(&self) -> &Arc<Account> {
        &self.w
    }
    /// The reload sublimit: a load reserves in it (`load::load_in`).
    pub fn reload(&self) -> &Arc<Account> {
        &self.reload
    }
    pub fn count(&self, i: usize, n: u64) {
        self.w.note(i, n);
    }
    /// The tables of one trace hold `bytes` now (the largest of one trace: `LARGEST_TABLES`).
    pub fn tables_of_a_trace(&self, bytes: usize) {
        self.w.note_max(LARGEST_TABLES, bytes as u64);
    }
    /// A table stopped learning (count 3): its trace's tables held `own` bytes and the growth refused asked for
    /// `asked`. When the two are more than W, the trace alone did not fit (count 10).
    pub fn table_stopped(&self, own: usize, asked: usize) {
        self.count(3, 1);
        self.w.note_max(LARGEST_TABLES_AT_A_STOP, own as u64);
        if own.saturating_add(asked) > self.w.limit() {
            self.count(10, 1);
        }
    }
    #[cfg(test)]
    pub fn counts(&self) -> Vec<u64> {
        self.w.notes()[..COUNT_NAMES.len()].to_vec()
    }
    /// W holds three quarters of its limit or more: between two operations the store evicts committed tables and,
    /// when that is not enough, commits.
    pub fn pressed(&self) -> bool {
        self.w.reserved() >= self.w.limit() / 4 * 3
    }
    /// The bytes to free to come down to half of W.
    pub fn over_half(&self) -> usize {
        self.w.reserved().saturating_sub(self.w.limit() / 2)
    }
}

/// The eviction of the cache under pressure, with no allocation (design 2.2: no list of every trace to sort): from
/// (last use, bytes) of each trace that may go, the last use below which they go, so that at least `free` bytes go
/// (or all of them). Two passes: the range of the uses, then their bytes in 64 equal ranges of it; the oldest ranges
/// first. Approximate least-recently-used, to 1/64 of the range.
pub(crate) fn evict_below(items: impl Iterator<Item = (u64, usize)> + Clone, free: usize) -> u64 {
    let (lo, hi) = items.clone().fold((u64::MAX, 0), |(lo, hi), (u, _)| (lo.min(u), hi.max(u)));
    if lo > hi {
        return 0;
    }
    let width = (hi - lo) / 64 + 1;
    let mut bytes = [0usize; 64];
    for (u, b) in items {
        bytes[((u - lo) / width) as usize] += b;
    }
    let mut sum = 0;
    for (k, b) in bytes.iter().enumerate() {
        sum += b;
        if sum >= free {
            return lo + (k as u64 + 1) * width;
        }
    }
    u64::MAX
}

/// The words of one piece (`BatchWords`): its words, each once, in the order they first come, and (position in the
/// piece, word) of each word of its first and of its last `STITCH` positions. Exact boxes.
pub(super) struct PieceWords {
    pub words: Box<[u32]>,
    pub edges: Box<[(u32, u32)]>,
}

/// Where the bytes of an own piece are, when its span is in the batch in work: the item, the text, the first byte and the
/// end byte.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub item: u32,
    pub which: u8,
    pub from: u32,
    pub to: u32,
}
pub(super) type Places = BMap<u64, Place, Numbers>;

/// The words of the pieces of the batch in work (D170, F69): for each piece number that a text of the batch has
/// (own, or pointed to), its words once, as ids, and its edges (`PieceWords`). A piece is tokenized once in a batch,
/// not once for each text that sends it again. It is a cache: what is not in it is made from the text in work. A
/// piece number keeps the words of the first text of the batch that has it, not of its owner (D171).
///
/// Gate 6 (D-g6w-4): it is a budget of BYTES (`WORD_BYTES` inside W), no longer a count of words. Every byte is
/// charged before it is made: each word once (one copy of its bytes in `arena`, its place, its mark, its id in the
/// table), each record by its exact boxes, the scratch of a piece, the analyzer. When a piece does not fit, the
/// piece is refused and the cache keeps only whole records; the plan of the text empties it at a text boundary and
/// tries again, and a text whose words do not fit an empty cache is planned with no pointer (`plan`), or its trial
/// fails (`trial`). Emptied with the batch (`empty`), also after an error inside `apply` (the store).
pub(crate) struct BatchWords {
    budget: Budget,
    /// The bytes of every word, once, one after the other.
    arena: BString,
    /// For each id: where its word is in `arena` (start, length).
    at: BVec<(u32, u32)>,
    /// Each id, by the hash of its word (std's keyed SipHash: the words come from clients, D172).
    find: BTable<u32>,
    hasher: RandomState,
    /// For each id: the stamp of the last text or piece that met it.
    mark: BVec<u64>,
    stamp: u64,
    pieces: BMap<u64, PieceWords, Numbers>,
    /// The bytes of the boxes of every record in `pieces`.
    boxes: Lease,
    /// The scratch of the piece in work (`words` also: of the text in work, `chosen`).
    words: BVec<u32>,
    edges: BVec<(u32, u32)>,
    /// The buffers of `tokenizer::each_word`, under `tool`; let go by `empty`.
    buffers: [String; 2],
    tool: Lease,
    /// The places of the own pieces of the batch `in_work`, by their number: a hit on one of them compares bytes (3.3), and a
    /// pointer of a span to itself sets no POINTED (D159). Not a part of a table: it is needed for a moment, and a table
    /// is there for hours. No room for a place: then the hash is trusted, as for every earlier batch.
    places: Places,
    in_work: u64,
}

/// The hash of a word. (`hash_one` writes the length of the bytes first: a second write for each word. One write is enough
/// here: SipHash has the length of all bytes in its last block.)
fn hash(hasher: &RandomState, word: &[u8]) -> u64 {
    let mut h = hasher.build_hasher();
    h.write(word);
    h.finish()
}

impl BatchWords {
    pub fn new(budget: Budget) -> BatchWords {
        let a = budget.words.clone();
        BatchWords {
            arena: BString::new(&a),
            at: BVec::new(&a),
            find: BTable::new(&a),
            hasher: RandomState::new(),
            mark: BVec::new(&a),
            stamp: 0,
            pieces: BMap::new(&a),
            boxes: a.empty(),
            words: BVec::new(&a),
            edges: BVec::new(&a),
            buffers: Default::default(),
            tool: a.empty(),
            places: BMap::new(budget.w()),
            in_work: 0,
            budget,
        }
    }

    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    /// The cache holds something.
    pub fn held(&self) -> bool {
        !self.pieces.is_empty() || !self.find.is_empty()
    }

    /// Frees everything and gives every byte back (the stamp goes on: a mark of before is never taken as now).
    pub fn empty(&mut self) {
        self.pieces.free();
        self.boxes.shrink(self.boxes.bytes());
        self.find.free();
        self.at.free();
        self.mark.free();
        self.arena.free();
        self.words.free();
        self.edges.free();
        self.buffers = Default::default();
        self.tool.shrink(self.tool.bytes());
    }

    /// The batch is done, or it failed: nothing of it stays.
    pub fn done(&mut self) {
        self.empty();
        self.places.free();
    }

    /// The batch in work is `batch`: the places of another one go.
    pub(super) fn batch(&mut self, batch: u64) {
        if self.in_work != batch {
            self.places.free();
            self.in_work = batch;
        }
    }
    pub(super) fn places(&self) -> &Places {
        &self.places
    }
    pub(super) fn put(&mut self, number: u64, place: Place) {
        let _ = self.places.insert(number, place, Why::Table);
    }

    /// The word of an id.
    pub fn word(&self, id: u32) -> &str {
        let (from, len) = self.at[id as usize];
        &self.arena[from as usize..(from + len) as usize]
    }

    /// The record of piece `number` (made by `piece`).
    pub(super) fn of(&self, number: u64) -> &PieceWords {
        &self.pieces[&number]
    }

    /// A new stamp (a mark for one text).
    pub(super) fn next_stamp(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    /// The words of the pieces `pointed` that no piece in `own` has, each once, in the order they first come (each piece
    /// was made by `piece`): `chosen` has them, until the next call of `piece` or `choose`. The room of the list is
    /// charged before it grows. Gives how many they are, and their bytes.
    pub(super) fn choose(&mut self, own: impl Iterator<Item = u64>, pointed: impl Iterator<Item = u64>) -> Result<(usize, usize), Refused> {
        let stamp = self.next_stamp();
        let BatchWords { at, mark, pieces, words, .. } = self;
        let mark = mark.as_mut_slice();
        for number in own {
            for &id in pieces[&number].words.iter() {
                mark[id as usize] = stamp;
            }
        }
        words.clear();
        let mut bytes = 0;
        for number in pointed {
            let of = &pieces[&number].words;
            words.room(of.len(), Why::Words)?;
            for &id in of.iter() {
                if std::mem::replace(&mut mark[id as usize], stamp) != stamp {
                    words.push(id);
                    bytes += at[id as usize].1 as usize;
                }
            }
        }
        Ok((words.len(), bytes))
    }

    /// The words of the last `choose`.
    pub(super) fn chosen(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(|id| self.word(*id))
    }

    /// The words of piece `number`, which is `bytes` with `positions` positions: in the cache already, or made now,
    /// every byte charged before it is made. Refused: the cache keeps what it had and the words met so far, never a
    /// part of a record.
    pub(super) fn piece(&mut self, number: u64, bytes: &str, positions: u32) -> Result<(), Refused> {
        if self.pieces.contains_key(&number) {
            return Ok(());
        }
        self.pieces.room(1, Why::Words)?;
        let tool = TOOL_BASE.saturating_add(bytes.len().saturating_mul(TOOL_PER_BYTE));
        if self.tool.bytes() < tool {
            self.tool.set(tool, Why::Words)?;
        }
        self.stamp += 1;
        self.words.clear();
        self.edges.clear();
        let BatchWords { arena, at, find, hasher, mark, stamp, words, edges, buffers, .. } = self;
        tokenizer::each_word(bytes, buffers, |position, text| {
            let h = hash(hasher, text);
            let word = |arena: &BString, at: &BVec<(u32, u32)>, id: u32| {
                let (from, len) = at[id as usize];
                &arena.as_bytes()[from as usize..(from + len) as usize] == text
            };
            let id = match find.find(h, |&id| word(arena, at, id)) {
                Some(&id) => id,
                None => {
                    // A new word: room for its bytes, its place, its mark and its id, all before any is made.
                    let full = Refused { account: "words", why: Why::Words, asked: text.len(), room: 0 };
                    let from = u32::try_from(arena.len()).ok().filter(|f| (*f as usize) + text.len() <= u32::MAX as usize).ok_or(full)?;
                    let id = u32::try_from(at.len()).map_err(|_| full)?;
                    arena.room(text.len(), Why::Words)?;
                    at.room(1, Why::Words)?;
                    mark.room(1, Why::Words)?;
                    find.room(1, Why::Words, |&x| {
                        let (f, l) = at[x as usize];
                        hash(hasher, &arena.as_bytes()[f as usize..(f + l) as usize])
                    })?;
                    arena.push_str(std::str::from_utf8(text).expect("a word is UTF-8"));
                    at.push((from, text.len() as u32));
                    mark.push(0);
                    find.insert(h, id);
                    id
                }
            };
            let m = &mut mark.as_mut_slice()[id as usize];
            if *m != *stamp {
                *m = *stamp;
                words.room(1, Why::Words)?;
                words.push(id);
            }
            let pos = position as u32;
            if pos < STITCH || pos + STITCH >= positions {
                edges.room(1, Why::Words)?;
                edges.push((pos, id));
            }
            Ok(())
        })?;
        self.boxes.grow(pm::vec_bytes::<u32>(self.words.len()) + pm::vec_bytes::<(u32, u32)>(self.edges.len()), Why::Words)?;
        let record = PieceWords { words: self.words.as_slice().into(), edges: self.edges.as_slice().into() };
        self.pieces.insert(number, record, Why::Words).expect("room was made");
        Ok(())
    }
}
