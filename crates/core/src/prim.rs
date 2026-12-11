//! The primitives of the direct path of gate 4b, and what each is charged (docs/DESIGN-PIECES.md, "Gate 4b", point
//! 4; D190). A STEP is one value decoded, visited, compared or moved, one skip entry read, one byte of bit widths
//! summed, or one byte of a word followed in a word list. The direct path does its work only through these
//! primitives, and pays each one BEFORE it runs from the fuel of its call: a primitive that the fuel cannot pay does
//! not start. The charges follow the work of the pinned Tantivy 0.27 for what the direct path reads:
//!
//! - LOOK a word (`get_term_info`): the FST for the bytes of the word, one term info: the bytes + 64.
//! - WALK a list of `k` documents (the candidates): each block of 128 documents and frequencies decoded, each
//!   document visited with its alive bit: `⌈k / 128⌉ × 256 + 2k`.
//! - OPEN a cursor (`read_postings_from_terminfo`): the first block is decoded at the open
//!   (`block_segment_postings.rs`, `open`); while the targets go forward, each skip entry is read at most once
//!   (`skip.rs`, `seek`): `256 + ⌈df / 128⌉`, all the skip entries of the cursor's life, paid at the open. With
//!   positions, `+ 1 + B`: B the bitpacked blocks of the term's positions, whose bit widths are summed at most once
//!   while the offsets go forward (`positions/reader.rs`, `advance_num_blocks`). A target before the cursor needs a
//!   new cursor.
//! - SEEK forward: the decode of the block of the target (documents and frequencies) and a search in it: 384, or
//!   256 with no frequencies.
//! - POSITIONS of the cursor's document: the sum of the frequencies before it in its block, the `m <= ⌈tf / 128⌉ + 1`
//!   blocks of 128 positions it touches, each decoded, and for block `i` of the read the sum of the `i` bit widths
//!   before it (`load_block`), the copy: `128 + 128 m + m (m - 1) / 2 + tf`.
//! - VALUE of a column at a document: a block and a bit unpack, the rank in an optional index (a binary search of
//!   at most 17 steps in a sparse block): 64.
//! - VALUES of a multi-valued column: two offsets, then `n` values: `128 + n`.
//! - TEXT of an ordinal of a string column (`ord_to_str`): one block of its dictionary up to the ordinal; a block is
//!   closed after 4,000 bytes (tantivy-sstable `delta.rs`, `BLOCK_LEN`), so it is at most 4,000 bytes and one key:
//!   `64 + 4,000 + the longest key of the column` (`KEYS`).
//! - KEYS: the longest key of a string column, by one stream of its dictionary: its bytes + 64.
//! - MATCH, SORT, RUN, STEP, GROW: the compares and moves of this crate's own loops (counted by the code itself).
//! - COLUMN OPEN: the blockwise-linear codec reads a header of at least 3 bytes for each block of 512 values: the
//!   bytes of the column / 3 + 64.
//! - UNION of the four lists of a word (gate 4c, D300): for each entry of the result, at most four heads visited for
//!   the smallest, four compared to it, one move: `9 × (the entries of the four lists) + 64`.
//!
//! `tests::every_primitive_is_charged_its_work` drives each primitive on lists whose contents it knows and fails
//! when a charge is less than the work of the call.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use tantivy::postings::{Postings as _, SegmentPostings};
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, InvertedIndexReader, TERMINATED};
use tantivy::postings::TermInfo;

/// Documents (and positions) in a block of a word list (Tantivy's `COMPRESSION_BLOCK_SIZE`).
pub(crate) const BLOCK: u64 = 128;
/// The bytes after which tantivy-sstable 0.27 closes a block of a dictionary (`delta.rs`, `BLOCK_LEN`).
pub(crate) const DICT_BLOCK: u64 = 4_000;
/// The factor of the charge of a sort: the compares of `sort_unstable_by` stay under `SORT_K × n × (⌈log2(n + 1)⌉
/// + 1) + 64` (checked by the test on sorted, reversed, random and equal keys).
pub(crate) const SORT_K: u64 = 3;

/// The primitives, for the log of a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prim {
    Look,
    Walk,
    Open,
    Seek,
    Positions,
    Value,
    Values,
    Text,
    Match,
    Sort,
    Grow,
    Run,
    Step,
    ColumnOpen,
    Composite,
    /// The look-up of a column by its name in the columnar's directory (`dynamic_column_handles`).
    Directory,
    /// The two offsets of a multi-valued column at a document (`value_row_ids`).
    Offsets,
    /// The head of a term's positions range (a VInt: the count of its bitpacked blocks).
    Head,
    /// The walk of the block headers of a dictionary.
    Blocks,
    /// The merge of the four lists of a word into one (gate 4c, D300).
    Union,
    /// NOT a charge: a reservation of that many bytes, in the log only (`testing::fuel_log`), so that a test sees
    /// what was reserved before a buffer is made.
    Room,
    /// NOT a charge: the reservation of a cursor (`fast::CURSOR_BYTES`), in the log only; 0 bytes when a cursor is
    /// opened again in the slot of the one it replaces (that one's reservation serves). A test keeps the heap of
    /// a cursor apart from the other buffers (`tests/alloc_direct.rs`).
    RoomCursor,
}

/// `⌈log2(n + 1)⌉`: the most compares of a binary search in `n` entries, but one.
pub(crate) fn bits(n: u64) -> u64 {
    (u64::BITS - n.leading_zeros()) as u64
}

pub(crate) fn look(bytes: usize) -> u64 {
    bytes as u64 + 64
}

pub(crate) fn walk(k: u32) -> u64 {
    (k as u64).div_ceil(BLOCK) * 2 * BLOCK + 2 * k as u64
}

pub(crate) fn open(df: u32, pos_blocks: Option<u64>) -> u64 {
    2 * BLOCK + (df as u64).div_ceil(BLOCK) + pos_blocks.map_or(0, |b| 1 + b)
}

pub(crate) fn seek(freqs: bool) -> u64 {
    if freqs {
        3 * BLOCK
    } else {
        2 * BLOCK
    }
}

/// `m` blocks touched at most: each is decoded (128), and block `i` of one read sums the `i` bit widths before it
/// (`load_block`: `m (m - 1) / 2` in all).
pub(crate) fn positions(tf: u32) -> u64 {
    let m = (tf as u64).div_ceil(BLOCK) + 1;
    BLOCK + m * BLOCK + m * (m - 1) / 2 + tf as u64
}

pub(crate) const VALUE: u64 = 64;

pub(crate) fn values(n: usize) -> u64 {
    2 * 64 + n as u64
}

/// The two offsets of a multi-valued column at a document (`value_row_ids`: the rank in its optional index and two
/// start offsets, each a VALUE). `values_for_doc` reads them again: VALUES has them in its charge too.
pub(crate) const OFFSETS: u64 = 2 * VALUE;

/// The head of a term's positions range: a VInt of at most 10 bytes.
pub(crate) const HEAD: u64 = 16;

/// The look-up of a column by name in the columnar's directory (an sstable): the blocks that hold the name (at most
/// two), each decompressed (at most `DICT_BLOCK` and one entry: a header, the name, its address) and decoded.
pub(crate) fn directory(name: usize) -> u64 {
    64 + 4 * (DICT_BLOCK + 64 + 2 * name as u64)
}

/// The walk of the block headers of a dictionary of `bytes` (`dict_blocks`): a block is at least 6 bytes (a length,
/// a mode byte, data), and its header is at most 23 bytes read (the length, the mode, a zstd frame header).
pub(crate) fn blocks(bytes: u64) -> u64 {
    64 + 24 * bytes.div_ceil(6)
}

/// The walk of the block headers of a dictionary whose index counts `n` blocks (D302, the review of `cef2d4c`, M2):
/// at most 23 bytes read for each header (as `blocks`), and one more look at the end. The walk stops at `n`
/// (`dict_blocks_upto`), so the count bounds it whatever the bytes say.
pub(crate) fn blocks_counted(n: u64) -> u64 {
    64 + 24 * (n + 1)
}

/// TEXT: the text of one ordinal of a dictionary of `blocks` blocks whose largest block is `content` bytes once
/// decompressed (`dict_blocks`): the block found by a binary search of the index (`BlockAddrStore`: the store
/// blocks, then at most 128 addresses), decompressed, then decoded up to the ordinal (each header and suffix once).
pub(crate) fn text(content: u64, blocks: u64) -> u64 {
    64 + 8 * (bits(blocks) + 8) + 3 * content
}

/// The blocks of a dictionary (its `sstable_slice`), read from their headers only: (the largest block once
/// decompressed, the count of blocks). A block is a u32 length (the data and the mode byte), a mode byte (1: zstd)
/// and its data (tantivy-sstable 0.27 `block_reader.rs` `read_block`); a zstd block's size is the content size of its
/// frame header, or 1 MiB when the frame does not give it (the room that `read_block` reserves then).
pub(crate) fn dict_blocks(data: &[u8]) -> (u64, u64) {
    walk_blocks(data, u64::MAX).expect("no limit")
}

/// `dict_blocks` that reads at most `cap` headers: None when the data has another block after them (a dictionary
/// whose index does not count its blocks: the caller declines it; no store of this build has one).
pub(crate) fn dict_blocks_upto(data: &[u8], cap: u64) -> Option<(u64, u64)> {
    walk_blocks(data, cap)
}

fn walk_blocks(data: &[u8], cap: u64) -> Option<(u64, u64)> {
    let (mut at, mut largest, mut blocks) = (0usize, 0u64, 0u64);
    while at + 4 <= data.len() {
        let len = u32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes")) as usize;
        if len <= 1 || at + 4 + len > data.len() {
            break;
        }
        if blocks == cap {
            return None;
        }
        let body = &data[at + 5..at + 4 + len];
        let size = match data[at + 4] {
            1 => frame_content_size(body).unwrap_or(1 << 20),
            _ => body.len() as u64,
        };
        largest = largest.max(size);
        blocks += 1;
        at += 4 + len;
    }
    Some((largest, blocks))
}

/// The content size of a zstd frame from its header (RFC 8878, 3.1.1.1): None when the frame does not give it.
fn frame_content_size(b: &[u8]) -> Option<u64> {
    if b.len() < 5 || b[..4] != [0x28, 0xB5, 0x2F, 0xFD] {
        return None;
    }
    let fhd = b[4];
    let (fcs_flag, single) = (fhd >> 6, (fhd >> 5) & 1 == 1);
    let dict_len = [0, 1, 2, 4][(fhd & 3) as usize];
    let at = 5 + usize::from(!single) + dict_len;
    let len = match (fcs_flag, single) {
        (0, false) => return None,
        (0, true) => 1,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let f = b.get(at..at + len)?;
    let mut v = 0u64;
    for (i, x) in f.iter().enumerate() {
        v |= (*x as u64) << (8 * i);
    }
    Some(if len == 2 { v + 256 } else { v })
}

/// For each place of the requirement with the fewest places, a binary search in each other requirement's places.
pub(crate) fn matching(p_min: usize, reqs: usize, p_max: usize) -> u64 {
    p_min as u64 * (reqs.saturating_sub(1) as u64) * (bits(p_max as u64) + 1)
}

pub(crate) fn sort(n: usize) -> u64 {
    SORT_K * n as u64 * (bits(n as u64) + 1) + 64
}

pub(crate) fn grow(cap: usize) -> u64 {
    cap as u64
}

/// A binary search in `n` entries.
pub(crate) fn search(n: usize) -> u64 {
    bits(n as u64) + 1
}

/// UNION of lists of `n` entries in all (at most four lists).
pub(crate) fn union(n: usize) -> u64 {
    9 * n as u64 + 64
}

pub(crate) fn column_open(bytes: u64) -> u64 {
    bytes / 3 + 64
}

/// The footer of a composite file (one entry for each field of the schema).
pub(crate) fn composite(fields: usize) -> u64 {
    64 + 4 * fields as u64
}

/// The kinds of reads that `Tank::read` counts: a cursor opened, positions read, a column found in the directory,
/// the offsets of a multi-valued column at a document, the head of a term's positions range.
pub(crate) const READS: usize = 5;
pub(crate) const READ_DIRECTORY: usize = 2;
pub(crate) const READ_OFFSETS: usize = 3;
pub(crate) const READ_HEAD: usize = 4;

/// The fuel of one public call (`Ask`): steps, and what was spent.
pub(crate) struct Fuel {
    left: AtomicU64,
    spent: AtomicU64,
    /// The reads of Tantivy the call did, counted AT the read (cursors opened, positions read, a column found in
    /// the directory, the offsets of a multi-valued column, the head of a positions range): a read before its charge
    /// shows as more reads than paid charges (`testing::fuel_reads`).
    reads: [AtomicU64; READS],
    /// `testing::fuel_log`: every charge, in order.
    log: Option<Mutex<Vec<(Prim, u64)>>>,
}

impl Fuel {
    pub(crate) fn new(steps: u64, log: bool) -> Fuel {
        // A test's log has its room from the start (65,536 charges), and it is locked once here: on macOS the
        // standard Mutex makes its system lock (64 bytes) at its first lock. So the log does not allocate while the
        // direct path runs (tests/alloc_direct.rs counts what that path allocates).
        let log = log.then(|| {
            let l = Mutex::new(Vec::with_capacity(1 << 16));
            drop(l.lock());
            l
        });
        Fuel { left: AtomicU64::new(steps), spent: AtomicU64::new(0), reads: Default::default(), log }
    }

    pub(crate) fn spent(&self) -> u64 {
        self.spent.load(Relaxed)
    }

    /// The reads of the call, one count for each kind (`READ_*`).
    pub(crate) fn reads(&self) -> [u64; READS] {
        std::array::from_fn(|i| self.reads[i].load(Relaxed))
    }

    pub(crate) fn log(&self) -> Vec<(Prim, u64)> {
        self.log.as_ref().map(|l| l.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or_default()
    }
}

/// What one worker took from the fuel of its call and did not spend yet. It takes `max(64, the charge)` at a time,
/// and spends only what it took: the steps spent never pass the fuel.
pub(crate) struct Tank {
    /// None: free work (gate 4's whole answer), which is not metered.
    fuel: Option<Arc<Fuel>>,
    have: u64,
    /// A charge could not be paid.
    failed: bool,
}

impl Tank {
    pub(crate) fn new(fuel: Arc<Fuel>) -> Tank {
        Tank { fuel: Some(fuel), have: 0, failed: false }
    }

    /// A tank for work that is not metered: every charge is paid.
    pub(crate) fn free() -> Tank {
        Tank { fuel: None, have: 0, failed: false }
    }

    pub(crate) fn metered(&self) -> bool {
        self.fuel.is_some()
    }

    /// A read of Tantivy happened (`READ_*`): counted at the read.
    pub(crate) fn read(&self, i: usize) {
        if let Some(f) = &self.fuel {
            f.reads[i].fetch_add(1, Relaxed);
        }
    }

    /// A charge could not be paid (the stop of the direct path is for no fuel).
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Notes a reservation of `n` bytes (`Room` or `RoomCursor`) in the log of the fuel (when a test keeps one);
    /// spends nothing.
    pub(crate) fn note_room(&self, kind: Prim, n: usize) {
        if let Some(log) = self.fuel.as_ref().and_then(|f| f.log.as_ref()) {
            log.lock().unwrap_or_else(|e| e.into_inner()).push((kind, n as u64));
        }
    }

    /// Pays `n` steps of `p` before it runs. False: the fuel cannot pay, nothing is spent, and the primitive must
    /// not start.
    pub(crate) fn pay(&mut self, p: Prim, n: u64) -> bool {
        let Some(fuel) = &self.fuel else { return true };
        if self.have < n {
            let need = n - self.have;
            let mut left = fuel.left.load(Relaxed);
            loop {
                if left < need {
                    self.failed = true;
                    return false;
                }
                let take = need.max(64).min(left);
                match fuel.left.compare_exchange_weak(left, left - take, Relaxed, Relaxed) {
                    Ok(_) => {
                        self.have += take;
                        break;
                    }
                    Err(now) => left = now,
                }
            }
        }
        self.have -= n;
        fuel.spent.fetch_add(n, Relaxed);
        if let Some(log) = &fuel.log {
            log.lock().unwrap_or_else(|e| e.into_inner()).push((p, n));
        }
        true
    }
}

/// A cursor on a word list, paid as OPEN, SEEK and POSITIONS.
pub(crate) struct Cursor {
    list: SegmentPostings,
    /// The list as it was opened (`keep_start`): `rewind` starts again from it with no read of the files.
    start: Option<SegmentPostings>,
    freqs: bool,
}

impl Cursor {
    /// OPEN, paid first. `positions`: the bitpacked blocks of the term's positions (`pos_blocks`) when they are read.
    /// Ok(None): no fuel.
    pub(crate) fn open(inv: &InvertedIndexReader, info: &TermInfo, freqs: bool, positions: Option<u64>, t: &mut Tank) -> tantivy::Result<Option<Cursor>> {
        if !t.pay(Prim::Open, open(info.doc_freq, positions)) {
            return Ok(None);
        }
        let option = match (freqs, positions.is_some()) {
            (_, true) => IndexRecordOption::WithFreqsAndPositions,
            (true, false) => IndexRecordOption::WithFreqs,
            (false, false) => IndexRecordOption::Basic,
        };
        let list = opening(|| inv.read_postings_from_terminfo(info, option))?;
        t.read(0);
        Ok(Some(Cursor { list, start: None, freqs }))
    }

    /// Keeps a copy of the list as it is now, right after its open (P5-NEW-9: gate 4's D only; the caller reserves a
    /// second `CURSOR_BYTES` for it first).
    pub(crate) fn keep_start(&mut self) {
        self.start = Some(opening(|| self.list.clone()));
    }

    /// The cursor at its first document again, from the kept copy: the same state as a new open, and no read. False:
    /// no copy was kept.
    pub(crate) fn rewind(&mut self) -> bool {
        let Some(start) = &self.start else { return false };
        self.list = opening(|| start.clone());
        true
    }

    pub(crate) fn doc(&self) -> DocId {
        self.list.doc()
    }

    /// SEEK forward to `d`: the cursor on the first document at or after it. None: no fuel. A cursor already at or
    /// after `d` does no work.
    pub(crate) fn seek(&mut self, d: DocId, t: &mut Tank) -> Option<DocId> {
        if self.list.doc() >= d {
            return Some(self.list.doc());
        }
        if !t.pay(Prim::Seek, seek(self.freqs)) {
            return None;
        }
        Some(self.list.seek(d))
    }

    pub(crate) fn term_freq(&self) -> u32 {
        self.list.term_freq()
    }

    /// POSITIONS of the cursor's document into `out` (cleared first). None: no fuel.
    pub(crate) fn positions(&mut self, out: &mut Vec<u32>, t: &mut Tank) -> Option<()> {
        out.clear();
        if !t.pay(Prim::Positions, positions(self.list.term_freq())) {
            return None;
        }
        self.list.positions(out);
        t.read(1);
        Some(())
    }
}

/// The open of a list (`f`), marked for a test (`testing::IN_CURSOR`: what the open allocates is the heap of a
/// cursor, which its own reservation covers).
pub(crate) fn opening<T>(f: impl FnOnce() -> T) -> T {
    crate::store::testing::IN_CURSOR.with(|c| c.set(true));
    let out = f();
    crate::store::testing::IN_CURSOR.with(|c| c.set(false));
    out
}

/// WALK of a list: its live documents, in order. Paid first. Ok(None): no fuel.
pub(crate) fn walk_list(inv: &InvertedIndexReader, info: &TermInfo, alive: impl Fn(DocId) -> bool, out: &mut Vec<DocId>, t: &mut Tank) -> tantivy::Result<Option<()>> {
    if !t.pay(Prim::Walk, walk(info.doc_freq)) {
        return Ok(None);
    }
    let mut l = opening(|| inv.read_postings_from_terminfo(info, IndexRecordOption::Basic))?;
    while l.doc() != TERMINATED {
        if alive(l.doc()) {
            out.push(l.doc());
        }
        l.advance();
    }
    Ok(Some(()))
}

/// B: the bitpacked blocks of a term's positions, the VInt at the head of its positions range (`PositionReader::open`).
pub(crate) fn pos_blocks(field_positions: &tantivy::directory::FileSlice, info: &TermInfo) -> std::io::Result<u64> {
    let end = (info.positions_range.start + 10).min(info.positions_range.end);
    let head = field_positions.slice(info.positions_range.start..end).read_bytes()?;
    let (mut v, mut shift) = (0u64, 0u32);
    for b in head.as_slice() {
        v |= u64::from(b & 127) << shift;
        if *b >= 128 {
            return Ok(v);
        }
        shift += 7;
    }
    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the head of a positions range"))
}

/// Sorts by `key`, counting its compares into `work` (SORT is charged before: `sort(n)`).
pub(crate) fn sort_by_key<T, K: Ord>(v: &mut [T], work: &mut u64, key: impl Fn(&T) -> K) {
    v.sort_unstable_by(|a, b| {
        *work += 1;
        key(a).cmp(&key(b))
    });
}

/// A binary search counting its compares into `work` (charged before: `search(n)`).
pub(crate) fn binary_search_by<T>(v: &[T], work: &mut u64, f: impl Fn(&T) -> std::cmp::Ordering) -> Result<usize, usize> {
    v.binary_search_by(|x| {
        *work += 1;
        f(x)
    })
}

/// The partition point, counting its compares (charged before: `search(n)`).
pub(crate) fn partition_point<T>(v: &[T], work: &mut u64, f: impl Fn(&T) -> bool) -> usize {
    v.partition_point(|x| {
        *work += 1;
        f(x)
    })
}

/// UNION (gate 4c, D300): at most four sorted lists, each with no document twice, into one sorted list with no
/// document twice (`docs`), and for each document the bits of the lists that have it (`bit_of[i]` for list `i`).
/// Counts its visits, compares and moves into `work` (charged before: `union(the entries of the lists)`). `docs` and
/// `bits` must have room for every entry (reserved before: nothing here allocates).
pub(crate) fn union_lists(lists: &[Vec<DocId>], bit_of: &[u8], docs: &mut Vec<DocId>, bits: &mut Vec<u8>, work: &mut u64) {
    let mut at = [0usize; 4];
    assert!(lists.len() <= 4 && bit_of.len() >= lists.len(), "UNION takes at most four lists, each with its bit");
    loop {
        let mut min = TERMINATED;
        for (i, l) in lists.iter().enumerate() {
            if let Some(&d) = l.get(at[i]) {
                *work += 1;
                min = min.min(d);
            }
        }
        if min == TERMINATED {
            return;
        }
        let mut b = 0;
        for (i, l) in lists.iter().enumerate() {
            if l.get(at[i]) == Some(&min) {
                *work += 1;
                b |= bit_of[i];
                at[i] += 1;
            }
        }
        *work += 1;
        docs.push(min);
        bits.push(b);
    }
}

/// MATCH in one document: the starts of the phrase (each requirement `(offset, word)` at its offset) from the places
/// of its words (`places[u]`, sorted). Today's rule of a phrase (`matches_in`). Counts its compares into `work`
/// (charged before: `matching(p_min, requirements, p_max)`).
pub(crate) fn match_places(words: &[(u32, usize)], places: &[Vec<u32>], starts: &mut Vec<u32>, work: &mut u64) {
    starts.clear();
    let Some(first) = (0..words.len()).min_by_key(|i| places[words[*i].1].len()) else { return };
    let o0 = words[first].0;
    for q in &places[words[first].1] {
        let Some(s) = q.checked_sub(o0) else { continue };
        let mut all = true;
        for (i, (o, u)) in words.iter().enumerate() {
            if i == first {
                continue;
            }
            if binary_search_by(&places[*u], work, |x| x.cmp(&(s + o))).is_err() {
                all = false;
                break;
            }
        }
        if all {
            starts.push(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::schema::{Schema, TextFieldIndexing, TextOptions, FAST, STRING};
    use tantivy::{doc, Index, IndexWriter, Term};

    /// A little random number maker (the test must give the same lists every run).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    /// A word list whose contents the test knows: its documents, the frequency of each, the offset of each one's
    /// first position.
    struct Known {
        docs: Vec<DocId>,
        tf: Vec<u32>,
        off: Vec<u64>,
    }

    impl Known {
        fn new(docs: Vec<DocId>, tf: Vec<u32>) -> Known {
            let mut off = Vec::with_capacity(tf.len());
            let mut s = 0u64;
            for t in &tf {
                off.push(s);
                s += *t as u64;
            }
            Known { docs, tf, off }
        }
        fn ttf(&self) -> u64 {
            self.tf.iter().map(|t| *t as u64).sum()
        }
    }

    /// The work of Tantivy 0.27 for one cursor, from what the list holds (the pinned source: `skip.rs` `seek`,
    /// `block_segment_postings.rs` `open` and `load_block`, `segment_postings.rs` `seek`, `positions/reader.rs`
    /// `read`, `advance_num_blocks` and `load_block`).
    struct Model<'a> {
        k: &'a Known,
        freqs: bool,
        /// The index in the list of the cursor's document.
        at: usize,
        /// Work of the cursor's life that its OPEN pays: the first block, the skip entries, the bit widths summed
        /// to move the anchor of the positions.
        open_work: u64,
        /// The block of positions of the anchor (the reader's `anchor_offset / 128`).
        anchor: u64,
    }

    impl<'a> Model<'a> {
        fn open(k: &'a Known, freqs: bool, positions: bool) -> Model<'a> {
            let first = (k.docs.len() as u64).min(BLOCK) * if freqs { 2 } else { 1 };
            Model { k, freqs, at: 0, open_work: first + positions as u64, anchor: 0 }
        }
        /// The work of a SEEK to `t` (paid by the SEEK), and the skip entries (paid by the OPEN).
        fn seek(&mut self, t: DocId) -> u64 {
            if self.at < self.k.docs.len() && self.k.docs[self.at] >= t {
                return 0;
            }
            let to = self.k.docs.partition_point(|d| *d < t);
            let (b0, b1) = (self.at as u64 / BLOCK, (to.min(self.k.docs.len().saturating_sub(1))) as u64 / BLOCK);
            self.open_work += b1 - b0;
            self.at = to;
            let decode = if b1 != b0 { BLOCK * if self.freqs { 2 } else { 1 } } else { 0 };
            decode + BLOCK
        }
        /// The work of POSITIONS of the cursor's document (the bit widths that move the anchor: paid by the OPEN).
        fn positions(&mut self) -> u64 {
            let (off, tf) = (self.k.off[self.at], self.k.tf[self.at] as u64);
            let first = off / BLOCK;
            self.open_work += first.saturating_sub(self.anchor);
            self.anchor = first;
            let m = if tf == 0 { 0 } else { (off + tf - 1) / BLOCK - first + 1 };
            BLOCK + m * BLOCK + m * m.saturating_sub(1) / 2 + tf
        }
    }

    #[test]
    fn every_primitive_is_charged_its_work() {
        // Lists of many sizes and frequencies: skip entries, blocks of documents, blocks of positions (also a
        // document with thousands of places of one word) and short tails all occur.
        let mut b = Schema::builder();
        let text = b.add_text_field("t", TextOptions::default().set_indexing_options(TextFieldIndexing::default().set_tokenizer("default").set_index_option(IndexRecordOption::WithFreqsAndPositions)));
        let basic = b.add_text_field("b", STRING);
        let col = b.add_u64_field("c", FAST);
        let _ = col;
        let id = b.add_text_field("id", STRING | FAST);
        // A column whose values jitter around a line (blockwise-linear: a line in each block of 512 values), and an
        // optional column (a value on one document of three): the work of their opens (B3 of the review of
        // 2026-12-03).
        let jit = b.add_u64_field("jit", FAST);
        let opt = b.add_u64_field("opt", FAST);
        let index = Index::create_in_ram(b.build());
        let mut writer: IndexWriter = index.writer_with_num_threads(1, 64 << 20).unwrap();
        const N: u32 = 30_000;
        let tf_every = |d: u32| 1 + d % 5;
        let tf_big = |d: u32| if d % 3 == 0 { 1 + (d * 7) % 300 } else if d == 29_997 { 0 } else { 0 };
        let rare = |d: u32| d % 541 == 0;
        let huge = |d: u32| if d == 12_000 { 9_000 } else { 0 };
        let long_key = "k".repeat(5_000);
        for d in 0..N {
            let mut s = String::new();
            for _ in 0..tf_every(d) {
                s.push_str("every ");
            }
            for _ in 0..tf_big(d) {
                s.push_str("big ");
            }
            for _ in 0..huge(d) {
                s.push_str("huge ");
            }
            if rare(d) {
                s.push_str("rare ");
            }
            let key = if d == 777 { long_key.clone() } else { format!("trace-{:05}", d / 3) };
            let mut docu = doc!(text => s, id => key);
            if d % 2 == 0 {
                docu.add_text(basic, "x");
            }
            for v in 0..(d % 4) {
                docu.add_u64(col, (d as u64) * 10 + v as u64);
            }
            docu.add_u64(jit, d as u64 * 1_000 + (d as u64 * 7_919) % 997);
            if d % 3 == 0 {
                docu.add_u64(opt, d as u64 * 5);
            }
            writer.add_document(docu).unwrap();
        }
        writer.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        assert_eq!(searcher.segment_readers().len(), 1, "one segment");
        let seg = &searcher.segment_readers()[0];
        let inv = seg.inverted_index(text).unwrap();
        let positions_file = {
            let path = std::path::PathBuf::from(format!("{}.pos", seg.segment_id().uuid_string()));
            let file = tantivy::directory::Directory::open_read(index.directory(), &path).unwrap();
            tantivy::directory::CompositeFile::open(&file).unwrap().open_read(text).unwrap()
        };
        let known = |f: &dyn Fn(u32) -> u32| {
            let (mut docs, mut tf) = (Vec::new(), Vec::new());
            for d in 0..N {
                if f(d) > 0 {
                    docs.push(d);
                    tf.push(f(d));
                }
            }
            Known::new(docs, tf)
        };
        let lists = [("every", known(&tf_every)), ("big", known(&tf_big)), ("rare", known(&|d| rare(d) as u32)), ("huge", known(&huge))];
        let fuel = Arc::new(Fuel::new(u64::MAX / 2, true));
        let mut t = Tank::new(fuel.clone());
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        let mut out = Vec::new();
        for (word, k) in &lists {
            let info = inv.get_term_info(&Term::from_field_text(text, word)).unwrap().unwrap();
            assert_eq!(info.doc_freq as usize, k.docs.len(), "{word}");
            // B: the bitpacked blocks of the positions, read at the head of their range.
            let b = pos_blocks(&positions_file, &info).unwrap();
            assert_eq!(b, k.ttf() / BLOCK, "{word}: the blocks of positions at the head of the range");
            // WALK.
            let before = fuel.spent();
            let mut docs = Vec::new();
            walk_list(&inv, &info, |_| true, &mut docs, &mut t).unwrap().unwrap();
            assert_eq!(docs, k.docs);
            let work = (k.docs.len() as u64).div_ceil(BLOCK) * 2 * BLOCK + 2 * k.docs.len() as u64;
            assert!(fuel.spent() - before >= work, "{word}: WALK charged {} for work {work}", fuel.spent() - before);
            // Cursors: forward small and far, then back (a new cursor), each with positions.
            for round in 0..6 {
                let before = fuel.spent();
                let mut c = Cursor::open(&inv, &info, true, Some(b), &mut t).unwrap().unwrap();
                let open_charge = fuel.spent() - before;
                let mut m = Model::open(k, true, true);
                let mut target = r.below(50) as DocId;
                while target < N {
                    let before = fuel.spent();
                    let got = c.seek(target, &mut t).unwrap();
                    let charge = fuel.spent() - before;
                    let work = m.seek(target);
                    assert!(charge >= work, "{word}: SEEK to {target} charged {charge} for work {work}");
                    assert_eq!(got, k.docs.get(m.at).copied().unwrap_or(TERMINATED));
                    if got == TERMINATED {
                        break;
                    }
                    if got == target || k.docs.len() < 100 || r.below(3) == 0 {
                        let before = fuel.spent();
                        c.positions(&mut out, &mut t).unwrap();
                        let charge = fuel.spent() - before;
                        let work = m.positions();
                        assert!(charge >= work, "{word}: POSITIONS of {got} (tf {}) charged {charge} for work {work}", k.tf[m.at]);
                        assert_eq!(out.len() as u32, k.tf[m.at]);
                    }
                    target = got + 1 + match round % 3 {
                        0 => r.below(4) as DocId,
                        1 => r.below(600) as DocId,
                        _ => r.below(8_000) as DocId,
                    };
                }
                assert!(open_charge >= m.open_work, "{word}: OPEN charged {open_charge} for the work of its life {}", m.open_work);
            }
        }
        // A list with no frequencies (W): SEEK and OPEN.
        let binv = seg.inverted_index(basic).unwrap();
        let info = binv.get_term_info(&Term::from_field_text(basic, "x")).unwrap().unwrap();
        let k = Known::new((0..N).filter(|d| d % 2 == 0).collect(), vec![1; N as usize / 2]);
        let before = fuel.spent();
        let mut c = Cursor::open(&binv, &info, false, None, &mut t).unwrap().unwrap();
        let open_charge = fuel.spent() - before;
        let mut m = Model::open(&k, false, false);
        let mut target = 1;
        while target < N {
            let before = fuel.spent();
            let got = c.seek(target, &mut t).unwrap();
            let charge = fuel.spent() - before;
            let work = m.seek(target);
            assert!(charge >= work, "W: SEEK to {target} charged {charge} for work {work}");
            if got == TERMINATED {
                break;
            }
            target = got + 1 + r.below(300) as DocId;
        }
        assert!(open_charge >= m.open_work, "W: OPEN charged {open_charge} for {}", m.open_work);
        // VALUE: a block and a bit unpack, and a binary search of at most 17 steps in a sparse block of an
        // optional index (u16 places, `sparse.rs`).
        assert!(VALUE >= 17 + 2 + 8);
        // VALUES: two offsets and the values.
        let ff = seg.fast_fields();
        let c = ff.u64("c").unwrap();
        for d in [0, 1, 2, 3, 17, 29_999] {
            let n = c.values_for_doc(d).count();
            assert_eq!(n as u32, d % 4);
            assert!(values(n) >= 2 + n as u64);
        }
        // COLUMN OPEN: a header of at least 3 bytes for each block of 512 values.
        let handle = ff.dynamic_column_handles("c").unwrap().pop().unwrap();
        let vals = c.values.num_vals() as u64;
        assert!(column_open(handle.num_bytes().get_bytes()) >= vals.div_ceil(512), "COLUMN OPEN under its blocks");
        // The charge of the preflight (D196) against the work of the open in the pinned source: a blockwise-linear
        // column decodes, for each block of 512 values, a line (two VInts) and a bit width, then walks its blocks
        // again (`blockwise_linear.rs`, `load`): 4 steps a block; an optional index decodes each block meta and writes
        // its entry (`optional_index/mod.rs`, `deserialize_optional_index_block_metadatas`): 2 steps a block.
        let jl = crate::fast::look_column(ff, "jit").unwrap().expect("the preflight takes the column");
        assert_eq!(jl.codec, 2, "the jittered column is blockwise-linear");
        let blocks = (N as u64).div_ceil(512);
        assert!(jl.work >= 64 + 4 * blocks, "the open of a blockwise-linear column of {blocks} blocks charged {} steps, its work is {}", jl.work, 64 + 4 * blocks);
        let ol = crate::fast::look_column(ff, "opt").unwrap().expect("the preflight takes the column");
        assert_eq!(ol.cardinality, 1, "the column is optional");
        let metas = (N as u64).div_ceil(65_536) + 1;
        assert!(ol.work >= 64 + 2 * metas, "the open of an optional index of {metas} blocks charged {} steps, its work is at least {}", ol.work, 64 + 2 * metas);
        // TEXT and BLOCKS (B3 of the review of 2026-12-03): the walk of the block headers (`dict_blocks`) finds every
        // block, and its largest size is at least what each block holds once decompressed, counted here from the
        // keys by the delta format (a header of one byte, or a mode byte and two VInts, and the suffix; the first key
        // of a block keeps nothing). TEXT is then at least the work of one block: 2 x its bytes and the search.
        let ids = ff.str("id").unwrap().unwrap();
        let dict = ids.dictionary();
        let vint = |v: u64| (u64::BITS - v.leading_zeros()).div_ceil(7).max(1) as u64;
        let mut content: std::collections::BTreeMap<usize, u64> = Default::default();
        let (mut prev, mut prev_block, mut longest) = (Vec::new(), None, 0);
        let mut stream = dict.stream().unwrap();
        while stream.advance() {
            let key = stream.key();
            longest = longest.max(key.len());
            let at = dict.sstable_index.get_block_with_key(key).unwrap().byte_range.start;
            if prev_block != Some(at) {
                prev.clear();
                prev_block = Some(at);
            }
            let keep = prev.iter().zip(key).take_while(|(a, b)| a == b).count() as u64;
            let add = key.len() as u64 - keep;
            *content.entry(at).or_default() += if keep < 16 && add < 16 { 1 } else { 1 + vint(keep) + vint(add) } + add;
            prev = key.to_vec();
        }
        assert_eq!(longest, 5_000);
        let (largest, blocks) = super::dict_blocks(dict.sstable_slice.read_bytes().unwrap().as_slice());
        assert_eq!(blocks, content.len() as u64, "the walk found every block");
        for (at, c) in &content {
            assert!(largest >= *c, "the block at {at} holds {c} bytes, the walk says at most {largest}");
            assert!(super::text(largest, blocks) >= 2 * c + 16 + bits(blocks), "TEXT under the work of the block at {at}");
        }
        assert!(super::blocks(tantivy::HasLen::len(&dict.sstable_slice) as u64) >= 23 * blocks, "BLOCKS under its headers");
        // UNION (gate 4c, D300): its result and its work against its charge, on lists of many sizes and overlaps (a
        // list empty, all four equal, one long and three short). A charge of one step for each list is far under it.
        for round in 0..300 {
            let n = [0u64, 1, 3, 40, 700][round % 5];
            let lists: Vec<Vec<DocId>> = (0..1 + r.below(4) as usize)
                .map(|i| {
                    let mut v: Vec<DocId> = (0..r.below(n + 1)).map(|_| r.below(if round % 7 == 0 { 8 } else { 3_000 }) as DocId).collect();
                    if round % 11 == 0 && i > 0 {
                        v.clear();
                    }
                    v.sort_unstable();
                    v.dedup();
                    v
                })
                .collect();
            let total: usize = lists.iter().map(Vec::len).sum();
            let (mut docs, mut got, mut work) = (Vec::with_capacity(total), Vec::with_capacity(total), 0u64);
            let (cap_docs, cap_bits) = (docs.capacity(), got.capacity());
            union_lists(&lists, &[1, 2, 4, 8], &mut docs, &mut got, &mut work);
            assert_eq!((docs.capacity(), got.capacity()), (cap_docs, cap_bits), "UNION allocated");
            let want: std::collections::BTreeMap<DocId, u8> = lists.iter().enumerate().flat_map(|(i, l)| l.iter().map(move |d| (*d, i))).fold(Default::default(), |mut m, (d, i)| {
                *m.entry(d).or_default() |= 1 << i;
                m
            });
            assert_eq!(docs, want.keys().copied().collect::<Vec<_>>(), "UNION: the documents");
            assert_eq!(got, want.values().copied().collect::<Vec<_>>(), "UNION: the bits");
            assert!(work <= union(total), "UNION of {total} entries: work {work}, charged {}", union(total));
            assert!(total < 32 || work > lists.len() as u64 + 64, "UNION of {total} entries does more than a step for each list");
        }
        // SORT, search, MATCH: the compares of this crate's loops.
        for n in [0usize, 1, 2, 3, 7, 20, 21, 32, 100, 1_000, 5_000] {
            for shape in 0..5 {
                let mut v: Vec<u64> = (0..n as u64)
                    .map(|i| match shape {
                        0 => i,
                        1 => n as u64 - i,
                        2 => r.next(),
                        3 => 7,
                        _ => i % 13,
                    })
                    .collect();
                let mut work = 0;
                sort_by_key(&mut v, &mut work, |x| *x);
                assert!(work <= sort(n), "SORT of {n} (shape {shape}): {work} compares, charged {}", sort(n));
                let mut work = 0;
                let target = r.below(n as u64 + 1);
                let _ = binary_search_by(&v, &mut work, |x| x.cmp(&target));
                assert!(work <= search(n), "a search in {n}: {work} compares");
            }
        }
        for _ in 0..200 {
            let reqs = 1 + r.below(12) as usize;
            let uniq = 1 + r.below(reqs as u64) as usize;
            let words: Vec<(u32, usize)> = (0..reqs).map(|i| (i as u32, r.below(uniq as u64) as usize)).collect();
            let places: Vec<Vec<u32>> = (0..uniq)
                .map(|_| {
                    let mut p: Vec<u32> = (0..r.below(400)).map(|_| r.below(2_000) as u32).collect();
                    p.sort_unstable();
                    p.dedup();
                    p
                })
                .collect();
            let p_min = words.iter().map(|w| places[w.1].len()).min().unwrap();
            let p_max = places.iter().map(Vec::len).max().unwrap();
            let (mut starts, mut work) = (Vec::new(), 0);
            match_places(&words, &places, &mut starts, &mut work);
            assert!(work <= matching(p_min, reqs, p_max), "MATCH: {work} compares, charged {}", matching(p_min, reqs, p_max));
        }
    }
}
