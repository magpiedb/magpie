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
    Keys,
    Match,
    Sort,
    Grow,
    Run,
    Step,
    ColumnOpen,
    Composite,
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

pub(crate) fn text(longest: usize) -> u64 {
    64 + DICT_BLOCK + longest as u64
}

pub(crate) fn keys(dict_bytes: u64) -> u64 {
    dict_bytes + 64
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

pub(crate) fn column_open(bytes: u64) -> u64 {
    bytes / 3 + 64
}

/// The footer of a composite file (one entry for each field of the schema).
pub(crate) fn composite(fields: usize) -> u64 {
    64 + 4 * fields as u64
}

/// The fuel of one public call (`Ask`): steps, and what was spent.
pub(crate) struct Fuel {
    left: AtomicU64,
    spent: AtomicU64,
    /// The reads of Tantivy the call did, counted AT the read (cursors opened, positions read): a read before its
    /// charge shows as more reads than paid charges (`testing::fuel_reads`).
    reads: [AtomicU64; 2],
    /// `testing::fuel_log`: every charge, in order.
    log: Option<Mutex<Vec<(Prim, u64)>>>,
}

impl Fuel {
    pub(crate) fn new(steps: u64, log: bool) -> Fuel {
        Fuel { left: AtomicU64::new(steps), spent: AtomicU64::new(0), reads: Default::default(), log: log.then(Mutex::default) }
    }

    pub(crate) fn spent(&self) -> u64 {
        self.spent.load(Relaxed)
    }

    /// (cursors opened, positions read) by the call.
    pub(crate) fn reads(&self) -> [u64; 2] {
        [self.reads[0].load(Relaxed), self.reads[1].load(Relaxed)]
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

    /// A read of Tantivy happened (0: a cursor opened, 1: positions read): counted at the read.
    fn read(&self, i: usize) {
        if let Some(f) = &self.fuel {
            f.reads[i].fetch_add(1, Relaxed);
        }
    }

    /// A charge could not be paid (the stop of the direct path is for no fuel).
    pub(crate) fn failed(&self) -> bool {
        self.failed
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
        let list = inv.read_postings_from_terminfo(info, option)?;
        t.read(0);
        Ok(Some(Cursor { list, freqs }))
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

/// WALK of a list: its live documents, in order. Paid first. Ok(None): no fuel.
pub(crate) fn walk_list(inv: &InvertedIndexReader, info: &TermInfo, alive: impl Fn(DocId) -> bool, out: &mut Vec<DocId>, t: &mut Tank) -> tantivy::Result<Option<()>> {
    if !t.pay(Prim::Walk, walk(info.doc_freq)) {
        return Ok(None);
    }
    let mut l = inv.read_postings_from_terminfo(info, IndexRecordOption::Basic)?;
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
        // TEXT and KEYS: no block of the dictionary of a string column passes 4,000 bytes and one key.
        let ids = ff.str("id").unwrap().unwrap();
        let dict = ids.dictionary();
        let mut longest = 0;
        let mut stream = dict.stream().unwrap();
        while stream.advance() {
            longest = longest.max(stream.key().len());
        }
        assert_eq!(longest, 5_000);
        let mut stream = dict.stream().unwrap();
        while stream.advance() {
            let block = dict.sstable_index.get_block_with_key(stream.key()).unwrap();
            assert!(block.byte_range.len() as u64 + 64 <= super::text(longest), "a block of {} bytes", block.byte_range.len());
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
