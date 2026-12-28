//! The table of the terms of a segment that is being written (a change of Magpie: CHANGES-FROM-TANTIVY.md, 3).
//!
//! This is `ArenaHashMap` of tantivy-stacker 0.27.0 (MIT, the same authors): the same slots, the same hash, the same
//! growth, and so the same numbers of `mem_usage`, which end a segment. Two things are new: `look_ahead`, and a table
//! that starts small.
//!
//! The writer asks for 512K slots (4 MB) for each segment. All of them were filled at the start and read at the end,
//! also for a commit of one span. Now the table has `FIRST_SLOTS` at the start and grows to the number that was asked.
//! `mem_usage` counts the slots that were asked for from the start, so a segment ends at the same document as before.
//!
//! The table of a segment is larger than the cache of a CPU, so a word that is not one of the most common ones costs two
//! waits for the memory: for its slot, and for its key. A CPU can wait for many such reads at once, but not when it has
//! to end one word before it starts the next. `look_ahead` reads the slots of a batch of words, and then their keys, and
//! does nothing with them: a moment later each word finds both in the cache. The words still go into the table one after
//! the other, in their order.

use stacker::{Addr, MemoryArena};

/// The words of one batch of `TermTable::look_ahead`.
pub(crate) const BATCH: usize = 32;

/// The slots of a new table (32 KB), if it was asked for more.
const FIRST_SLOTS: usize = 1 << 12;

/// The length of a key is stored in two bytes before it.
const LEN: usize = 2;

#[derive(Clone, Copy)]
struct Slot {
    /// The place of the key and, after it, of the value. Null: the slot is empty.
    entry: Addr,
    hash: u32,
}

const EMPTY: fn() -> Slot = || Slot {
    entry: Addr::null_pointer(),
    hash: 0,
};

/// The bytes of a table with this many slots.
pub(crate) fn compute_table_memory_size(slots: usize) -> usize {
    slots * std::mem::size_of::<Slot>()
}

/// A hash table from terms to values that are copied in and out.
pub(crate) struct TermTable {
    /// A power of two of them, at most half full.
    table: Vec<Slot>,
    mask: usize,
    len: usize,
    /// The slots that `with_capacity` was asked for: `mem_usage` never counts fewer.
    asked: usize,
    /// The keys and the values.
    entries: MemoryArena,
}

/// The hash of a term.
#[inline]
pub(crate) fn hash(term: &[u8]) -> u32 {
    murmurhash32::murmurhash2(key(term))
}

/// What the table keeps of a term: at most `u16::MAX` bytes.
#[inline]
fn key(term: &[u8]) -> &[u8] {
    &term[..term.len().min(u16::MAX as usize)]
}

/// `a == b`, without a call for the short ones.
#[inline]
fn same(a: &[u8], b: &[u8]) -> bool {
    let n = a.len();
    if n != b.len() {
        return false;
    }
    let eight = |s: &[u8], at: usize| u64::from_le_bytes(s[at..at + 8].try_into().unwrap());
    let four = |s: &[u8], at: usize| u32::from_le_bytes(s[at..at + 4].try_into().unwrap());
    match n {
        8..=16 => eight(a, 0) == eight(b, 0) && eight(a, n - 8) == eight(b, n - 8),
        4..=7 => four(a, 0) == four(b, 0) && four(a, n - 4) == four(b, n - 4),
        _ => a == b,
    }
}

impl TermTable {
    /// `asked`: rounded down to a power of two. The table starts with `FIRST_SLOTS` of them at most.
    pub fn with_capacity(asked: usize) -> TermTable {
        let asked = 1 << asked.max(1).ilog2();
        let slots = asked.min(FIRST_SLOTS);
        TermTable {
            table: vec![EMPTY(); slots],
            mask: slots - 1,
            len: 0,
            asked,
            entries: MemoryArena::default(),
        }
    }

    /// The bytes of the table as if it had all the slots it was asked for, and of the keys and values. This number ends
    /// a segment: with the real size, the segments of a load would end at other documents.
    pub fn mem_usage(&self) -> usize {
        compute_table_memory_size(self.table.len().max(self.asked)) + self.entries.mem_usage()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// The first slot of a hash; the next ones follow it.
    #[inline]
    fn first(&self, hash: u32) -> usize {
        (hash as usize).wrapping_add(1) & self.mask
    }

    #[inline]
    fn entry(&self, entry: Addr) -> (&[u8], Addr) {
        let bytes = self.entries.slice_from(entry);
        let len = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        (&bytes[LEN..LEN + len], entry.offset((LEN + len) as u32))
    }

    /// Every term and the place of its value, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], Addr)> {
        self.table
            .iter()
            .filter(|slot| !slot.entry.is_null())
            .map(|slot| self.entry(slot.entry))
    }

    #[inline]
    pub fn read<V: Copy + 'static>(&self, value: Addr) -> V {
        self.entries.read(value)
    }

    /// Brings the slots and the keys of these terms into the cache. (Plain reads that do not depend on each other: the
    /// CPU has many of them on their way at the same time.)
    #[inline]
    pub fn look_ahead(&self, hashes: impl ExactSizeIterator<Item = u32>) {
        let mut slots = [EMPTY(); BATCH];
        for (slot, hash) in slots.iter_mut().zip(hashes) {
            *slot = self.table[self.first(hash)];
        }
        let mut read = 0;
        for slot in &slots {
            if !slot.entry.is_null() {
                read ^= self.entries.read::<u8>(slot.entry);
            }
        }
        std::hint::black_box(read);
    }

    /// Puts the value that `update` makes of the old one (None: the term is new) in its place. `hash`: of `term`.
    #[inline]
    pub fn mutate_or_create<V: Copy + 'static>(
        &mut self,
        term: &[u8],
        hash: u32,
        mut update: impl FnMut(Option<V>) -> V,
    ) {
        if self.table.len() <= self.len * 2 {
            self.grow();
        }
        let key = key(term);
        let mut at = self.first(hash);
        loop {
            let slot = self.table[at];
            if slot.entry.is_null() {
                let value = update(None);
                let len = LEN + key.len();
                let entry = self
                    .entries
                    .allocate_space(len + std::mem::size_of::<V>());
                let bytes = self.entries.slice_mut(entry, len);
                bytes[..LEN].copy_from_slice(&(key.len() as u16).to_le_bytes());
                bytes[LEN..].copy_from_slice(key);
                self.entries.write_at(entry.offset(len as u32), value);
                self.table[at] = Slot { entry, hash };
                self.len += 1;
                return;
            }
            if slot.hash == hash {
                let (stored, value) = self.entry(slot.entry);
                if same(stored, key) {
                    let new = update(Some(self.entries.read(value)));
                    self.entries.write_at(value, new);
                    return;
                }
            }
            at = (at + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let slots = (self.table.len() * 2).max(8);
        let old = std::mem::replace(&mut self.table, vec![EMPTY(); slots]);
        self.mask = slots - 1;
        for slot in old.into_iter().filter(|slot| !slot.entry.is_null()) {
            let mut at = self.first(slot.hash);
            while !self.table[at].entry.is_null() {
                at = (at + 1) & self.mask;
            }
            self.table[at] = slot;
        }
    }
}

/// The words of a text that were read and are not in the table yet.
#[derive(Default)]
pub(crate) struct Batch {
    /// The terms, one after the other.
    bytes: Vec<u8>,
    /// Of each term: its end in `bytes`, its hash, its position.
    terms: Vec<(u32, u32, u32)>,
}

impl Batch {
    /// Adds the term `start` + `rest`. True: the batch is full.
    #[inline]
    pub fn push(&mut self, start: &[u8], rest: &[u8], position: u32) -> bool {
        let from = self.bytes.len();
        self.bytes.extend_from_slice(start);
        self.bytes.extend_from_slice(rest);
        let hash = hash(&self.bytes[from..]);
        self.terms.push((self.bytes.len() as u32, hash, position));
        self.terms.len() == BATCH
    }

    #[inline]
    pub fn look_ahead(&self, table: &TermTable) {
        // For a name or an id there is nothing to win.
        if self.terms.len() > 1 {
            table.look_ahead(self.terms.iter().map(|&(_, hash, _)| hash));
        }
    }

    /// The term, its hash and its position, for each. The batch is empty after it.
    #[inline]
    pub fn take(&mut self, mut each: impl FnMut(&[u8], u32, u32)) {
        let mut from = 0;
        for &(to, hash, position) in &self.terms {
            each(&self.bytes[from..to as usize], hash, position);
            from = to as usize;
        }
        self.bytes.clear();
        self.terms.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use stacker::ArenaHashMap;

    use super::*;

    #[test]
    fn it_is_the_table_of_the_stacker() {
        let mut ours = TermTable::with_capacity(5);
        let mut theirs = ArenaHashMap::with_capacity(5);
        let mut all = BTreeMap::new();
        let mut random = 1u64;
        let mut batch = Batch::default();
        for i in 0..100_000u32 {
            random = random.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            let word = (random >> 40) as u32 % 30_000;
            // Keys of 4 to 24 bytes, many with the same start or the same end.
            let text = format!("{word:b}");
            let term = &text.as_bytes()[..text.len().min(word as usize % 21)];
            let start = [0u8, 0, 0, (word % 3) as u8];
            let full = batch.push(&start, term, i);
            let term = [&start[..], term].concat();
            theirs.mutate_or_create(&term, |old: Option<u64>| old.unwrap_or(0) + u64::from(i));
            *all.entry(term).or_insert(0u64) += u64::from(i);
            if full || i == 99_999 {
                batch.look_ahead(&ours);
                batch.take(|term, hash, position| {
                    assert_eq!(hash, super::hash(term));
                    ours.mutate_or_create(term, hash, |old: Option<u64>| {
                        old.unwrap_or(0) + u64::from(position)
                    });
                });
                assert_eq!(ours.mem_usage(), theirs.mem_usage());
            }
        }
        assert_eq!(ours.len(), all.len());
        let got: BTreeMap<Vec<u8>, u64> = ours
            .iter()
            .map(|(term, value)| (term.to_vec(), ours.read(value)))
            .collect();
        assert_eq!(got, all);
    }

    /// A table that was asked for many slots starts with few, and says the bytes of the table of the stacker after each
    /// new term: before it has the slots that were asked for, and when it grows over them.
    #[test]
    fn a_large_table_starts_small_and_counts_as_a_large_one() {
        const ASKED: usize = 4 * FIRST_SLOTS;
        let mut ours = TermTable::with_capacity(ASKED);
        let mut theirs = ArenaHashMap::with_capacity(ASKED);
        assert_eq!(ours.table.len(), FIRST_SLOTS);
        for n in 0..ASKED as u32 {
            let term = n.to_le_bytes();
            ours.mutate_or_create(&term, hash(&term), |_: Option<u32>| n);
            theirs.mutate_or_create(&term, |_: Option<u32>| n);
            assert_eq!(ours.mem_usage(), theirs.mem_usage(), "{n}");
        }
        assert_eq!(ours.table.len(), 2 * ASKED);
        let mut got: Vec<u32> = ours.iter().map(|(_, value)| ours.read(value)).collect();
        got.sort_unstable();
        assert!(got.into_iter().eq(0..ASKED as u32));
    }

    #[test]
    fn a_long_term_is_cut_at_the_same_place() {
        let mut ours = TermTable::with_capacity(8);
        let mut theirs = ArenaHashMap::with_capacity(8);
        for len in [65_534, 65_535, 65_536, 70_000] {
            let term = vec![7u8; len];
            ours.mutate_or_create(&term, hash(&term), |old: Option<u32>| old.unwrap_or(0) + 1);
            theirs.mutate_or_create(&term, |old: Option<u32>| old.unwrap_or(0) + 1);
        }
        assert_eq!((ours.len(), theirs.len()), (2, 2));
        assert_eq!(ours.mem_usage(), theirs.mem_usage());
        let mut got: Vec<(usize, u32)> = ours.iter().map(|(t, v)| (t.len(), ours.read(v))).collect();
        got.sort_unstable();
        assert_eq!(got, [(65_534, 1), (65_535, 3)]);
    }

    #[test]
    fn short_keys_are_compared_in_full() {
        for len in 0..40 {
            let a: Vec<u8> = (0..len as u8).collect();
            assert!(same(&a, &a.clone()));
            assert!(!same(&a, &[&a[..], &[0]].concat()));
            for at in 0..len {
                let mut b = a.clone();
                b[at] ^= 1;
                assert!(!same(&a, &b), "{len} {at}");
            }
        }
    }
}
