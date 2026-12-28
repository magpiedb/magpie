//! Which texts of a store with pieces are cut, and where (ANU-72, D651 to D654).
//!
//! A text that is cut costs some bytes of its own (its run of numbers, the ends of its pieces) and the work of a plan.
//! That pays only when a part of it is in another text too. So a text is cut only when that is SEEN: at least
//! `REPEATED` of its bytes are in pieces that another text of its trace and hour has, in this write or in an earlier
//! one. Every other text is written whole, as in a store with no pieces. (And a new text is cut at once when the texts of its
//! sort often come again in a later write: `Sorts`.)
//!
//! This is a memory of what was seen, on the side of the callers: for each piece of each text its identity, who had it
//! first, and which last piece came after it at the END of a text. It grows by need, up to `SEEN_BYTES` for a store and
//! `ALL_BYTES` for all stores of the process together, and a store with no writes gives it back (D680).
//! With that last one a chat is cut where its steps end: a text that starts with all of an earlier one has a cut where
//! that one ended, so it points to the whole of it and not only to the pieces that its content gives. The place is
//! known by the hash of the piece, so it does not matter in which write the earlier text came.
//!
//! A span that is sent again (its start and then its end, or a client that got no answer) is cut as the first time: every
//! text and every end has a number in one order, the memory keeps the number of each text that was cut, and the text
//! sees the ends that came before that number, however the spans are put into writes. The writer keeps a text that
//! others point to only when it has the same pieces; else the hour stops to share.
//!
//! Nothing here decides an answer. A wrong or a lost memory gives another cut or a text that is written whole, and the
//! writer thread plans what it gets by its tables. A store that opens starts with an empty memory.

use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};

use crate::cut::{Cut, Cutter, Earlier, PieceHasher, PieceId, Starts, CLOSING, CUT_FROM, TARGET};
use crate::piece_memory::{Account, BMap, Numbers, Phase, Why};
use crate::span::Span;

/// A text is cut when this many of its bytes are in pieces that another text has too ...
pub(crate) const REPEATED: usize = 1024;
/// ... and no less than this part of it.
pub(crate) const REPEATED_PART: usize = 16;
/// The last piece of a text is a piece of a longer text that starts with it when it has this many bytes.
pub(crate) const STEP: usize = 512;

/// A new text is cut at once when this part of the new bytes of its sort came again in a later write. A cut that nobody
/// needs costs about 1% of a text, and one that is missing costs the text (F168), so at the limit the two are near to
/// each other, and a little too much or too little costs little.
const AGAIN_PART: u32 = 16;
/// The counts of a sort are halved at so many bytes: what came last counts more.
const SORT_BYTES: u32 = 4 << 20;

const SHARDS: usize = 16;
/// The entries of one map: what a map of hashbrown with 16,384 buckets takes before it grows.
const ENTRIES: usize = (1 << 14) / 8 * 7;
/// What the memory of one store may hold, 13.6 MB: two generations of maps, each map (409,632 bytes: 16,384 places of 24
/// bytes, and a byte for each) as a block of the allocator (`piece_memory::block`).
pub(crate) const SEEN_BYTES: usize = SHARDS * 2 * (26 << 14);
/// What the memories of all stores of the process may hold together, plus `FLOOR` for each store (D680): nearly that of
/// five stores at their most, and 126.5 MiB with 1,000 stores. A store that writes while it holds more than an equal share
/// goes down to it; one that does not write keeps what it has (`Seen::rest`). 100 open tenants could hold 1.31 GB without it.
pub(crate) const ALL_BYTES: usize = 64 << 20;
/// A map has room for so many entries whatever the other stores hold: 64 KB a store, the pieces of about its last 2 MB of
/// texts.
const FLOOR: usize = 64 / 8 * 7;
/// A store with no write for a minute gives its memory back when the memories of the process are over half of `ALL_BYTES`,
/// and after so many minutes in any case. (Longer than nearly every step of an agent: a span whose end comes later than
/// that, to a store that had nothing else to do, can be cut in another way than its start.)
pub(crate) const REST_MINUTES: u32 = 15;

/// Nobody has it: an entry for the start of a text (`Seen::start`), or one that only holds an end.
const NOBODY: u32 = 0;
/// More than one text has it.
const MANY: u32 = u32::MAX;

/// What is known of a piece (or of the start of a text).
#[derive(Clone, Copy)]
struct Entry {
    /// The text that had it first (a hash of its span and of which text it is), or `MANY`.
    who: u32,
    end: End,
    /// The sort of the text that had it first (`Sorts`), and the write that it came in (of 256).
    sort: u8,
    write: u8,
}

/// The last piece of a text that ended after a piece (or after the start). An end that another text had too stays; one that
/// nobody had gives its place to the next one.
#[derive(Clone, Copy, PartialEq)]
#[repr(Rust, packed(2))] // 10 bytes, so an entry has 16
struct End {
    /// Its place in the order of all texts and ends (`Seen::next`). In an entry for a text that was cut: that of the text.
    at: u32,
    /// Its bytes (0: no end; a piece is nearly always under 9 KB, and a longer one is no end), and `USED`.
    len: u16,
    /// 16 bits of its hash (`Quick`), and of its last 8 bytes: few other bytes are hashed for nothing. (A wrong one is no
    /// harm: the piece gets the hash of its own bytes.)
    hash: u16,
    last: u16,
}

const USED: u16 = 1 << 15;
const NO_END: End = End { at: 0, len: 0, hash: 0, last: 0 };

impl End {
    fn of(hash: u64, bytes: &[u8]) -> Option<End> {
        (bytes.len() < USED as usize).then(|| End { at: 0, len: bytes.len() as u16, hash: hash as u16, last: End::last(bytes) })
    }
    fn last(bytes: &[u8]) -> u16 {
        (bytes.last_chunk::<8>().map_or(0, |b| u64::from_le_bytes(*b)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 48) as u16
    }
    fn len(self) -> usize {
        (self.len & !USED) as usize
    }
    fn used(self) -> bool {
        self.len & USED != 0
    }
    /// A text with this number sees it.
    fn before(self, text: u32) -> bool {
        self.len() > 0 && before(self.at, text)
    }
}

/// `a` came before `b`, of two numbers that are near to each other (they start again at 0 after 4 billion).
fn before(a: u32, b: u32) -> bool {
    (b.wrapping_sub(a) as i32) > 0
}

/// How often the texts of one sort (the kind and the name of the span, input or output: `Seen::sort`) come again in a LATER
/// write: the bytes of the pieces that were new, and of those the ones that came in a later write in a text that is cut.
/// Where that is often, a new text is cut at once, or its first copy has nobody who can point to it.
struct Sorts([[AtomicU32; 2]; 256]);

impl Sorts {
    fn count(&self, sort: u8, which: usize, bytes: usize) {
        let s = &self.0[sort as usize];
        // (Two callers at once can lose a count: it is a measure, and nothing more.)
        if s[which].fetch_add(bytes as u32, Relaxed) > SORT_BYTES {
            for n in s {
                n.store(n.load(Relaxed) / 2, Relaxed);
            }
        }
    }
    /// New texts of this sort come again in a later write often enough.
    fn often(&self, sort: u8) -> bool {
        let [new, again] = [0, 1].map(|i| self.0[sort as usize][i].load(Relaxed));
        new >= SORT_BYTES / 64 && again >= new / AGAIN_PART
    }
}

/// The memories of all stores of the process.
struct All {
    /// Every map is in it before it is made.
    account: Arc<Account>,
    /// How many stores hold something.
    stores: AtomicUsize,
}

impl All {
    fn new(bytes: usize) -> Arc<All> {
        Arc::new(All { account: Account::new("seen", Phase::None, bytes), stores: AtomicUsize::new(0) })
    }
    /// What one map may take: the share of a store, for each of its maps.
    fn share(&self) -> usize {
        self.account.limit() / self.stores.load(Relaxed).max(1) / (2 * SHARDS)
    }
}

static ALL: LazyLock<Arc<All>> = LazyLock::new(|| All::new(ALL_BYTES));

type Map = BMap<u64, Entry, Numbers>;

/// Two generations: when the new one is full, it is the old one, and what nobody asked for since is forgotten. Full is a
/// map of `ENTRIES`, and a smaller one that has no room to grow: the share of the store is used, or the memory of the
/// process. So a store that held much gives it back as it goes on, when others need it.
struct Shard {
    new: Map,
    old: Map,
}

impl Shard {
    fn get(&mut self, key: u64) -> Option<Entry> {
        self.new.get(&key).or_else(|| self.old.get(&key)).copied()
    }
    fn put(&mut self, key: u64, e: Entry, all: &All) {
        let n = self.new.len();
        if n >= FLOOR && n == self.new.capacity() && !self.new.contains_key(&key) {
            let share = all.share();
            if n >= ENTRIES || 2 * self.new.bytes() > share || self.new.room(1, Why::Table).is_err() {
                std::mem::swap(&mut self.new, &mut self.old);
                match self.new.bytes() > share {
                    true => self.new.free(),
                    false => self.new.clear(),
                }
            }
        }
        self.new.insert_forced(key, e); // (forced: only up to `FLOOR`)
    }
}

/// The text that is cut now.
#[derive(Clone, Copy)]
struct Me {
    who: u32,
    sort: u8,
    write: u8,
    /// Its number in the order of texts and ends: that of the first time, when it was cut then.
    at: u32,
}

/// A fast hash of the bytes of a piece, for the memory alone: 16 bytes for each multiplication of 64 bits. Its keys are
/// those of one store, in memory only. Two pieces with one hash are no harm here, by chance or made by somebody: a text
/// is cut that has no need to be. The identity that decides what a pointer points to is `cut::PieceId`, and only a text
/// that is cut has the cost of it.
struct Quick([u64; 3]);

impl Quick {
    fn new(keys: &RandomState) -> Quick {
        Quick([1u8, 2, 3].map(|i| keys.hash_one(i) | 1))
    }
    fn hash(&self, b: &[u8]) -> u64 {
        #[cfg(test)]
        tests::HASHED.set(tests::HASHED.get() + b.len());
        let [k, a, c] = self.0;
        let mix = |x: u64, y: u64| {
            let m = x as u128 * y as u128;
            m as u64 ^ (m >> 64) as u64
        };
        let two = |b: &[u8; 16]| [0, 8].map(|i| u64::from_le_bytes(*b[i..].first_chunk().unwrap()));
        let mut h = k ^ b.len() as u64;
        let (sixteens, rest) = b.as_chunks::<16>();
        for x in sixteens {
            let [x, y] = two(x);
            h = mix(x ^ h ^ a, y ^ c);
        }
        let mut last = [0; 16];
        last[..rest.len()].copy_from_slice(rest);
        let [x, y] = two(&last);
        mix(mix(x ^ h ^ a, y ^ c), k)
    }
}

/// How one text is cut (`plan::CutText` without its text).
pub(crate) struct Marks {
    /// The positions (the second number) are 0 until the end, as `ids`.
    pub pieces: Vec<(usize, u32)>,
    pub end: usize,
    /// The identities of the pieces and of the text: made at the end, when the text is cut.
    pub ids: Vec<PieceId>,
    pub hash: u128,
    /// `Quick` of each piece.
    hashes: Vec<u64>,
    /// An earlier text of the same write and hour whose first pieces are the first ones of this text, and how many.
    from: Option<((u32, u8), usize)>,
    /// Its first pieces that its content alone gives: every text with the same bytes there has them.
    by_content: usize,
    /// `Me::at`.
    at: u32,
}

impl Marks {
    /// Of a cut that is made next to `Seen` (the writer thread, for a text that is stored already).
    pub fn of(text: &str, cut: Cut, hour: i64, hasher: &PieceHasher) -> Marks {
        let starts = std::iter::once(0).chain(cut.pieces.iter().map(|p| p.0));
        let ids: Vec<PieceId> = starts.zip(&cut.pieces).map(|(from, p)| hasher.piece(hour, &text.as_bytes()[from..p.0])).collect();
        Marks { hash: hasher.text(&ids, &text.as_bytes()[cut.end..]), pieces: cut.pieces, end: cut.end, ids, hashes: Vec::new(), from: None, by_content: 0, at: 0 }
    }
}

pub(crate) struct Seen {
    all_stores: Arc<All>,
    /// It is one of `All::stores`.
    holds: AtomicBool,
    pub hasher: Arc<PieceHasher>,
    keys: RandomState,
    quick: Quick,
    shards: [Mutex<Shard>; SHARDS],
    sorts: Sorts,
    writes: AtomicU32,
    order: AtomicU32,
    /// `testing::CUT_ALL` of the thread that made it.
    all: bool,
    /// `testing::cuts_aside`.
    pub aside: AtomicU32,
    pub ahead: AtomicU32,
}

impl Default for Seen {
    fn default() -> Seen {
        Seen::of(ALL.clone())
    }
}

impl Drop for Seen {
    fn drop(&mut self) {
        self.forget();
    }
}

impl Seen {
    fn of(all: Arc<All>) -> Seen {
        let keys = RandomState::new();
        let shards = std::array::from_fn(|_| Mutex::new(Shard { new: Map::new(&all.account), old: Map::new(&all.account) }));
        Seen { all_stores: all, holds: AtomicBool::new(false), hasher: Arc::default(), quick: Quick::new(&keys), keys, shards, sorts: Sorts([const { [const { AtomicU32::new(0) }; 2] }; 256]), writes: AtomicU32::new(0), order: AtomicU32::new(0), all: crate::store::testing::CUT_ALL.get(), aside: AtomicU32::new(0), ahead: AtomicU32::new(0) }
    }
}

impl Seen {
    /// (A caller that panicked with a map in its hands leaves a map that is whole, or one that lost entries. That changes
    /// which texts are cut, never an answer: so the next caller goes on.)
    fn shard(&self, key: u64) -> std::sync::MutexGuard<'_, Shard> {
        self.shards[(key >> 60) as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The store had no write for so many minutes (`REST_MINUTES`).
    pub fn rest(&self, minutes: u32) {
        let a = &self.all_stores.account;
        if minutes >= REST_MINUTES || (minutes > 0 && a.reserved() > a.limit() / 2) {
            self.forget();
        }
    }

    fn forget(&self) {
        if self.holds.swap(false, Relaxed) {
            self.all_stores.stores.fetch_sub(1, Relaxed);
        }
        for s in &self.shards {
            let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
            s.new.free();
            s.old.free();
        }
    }

    /// What it holds, in bytes.
    pub fn bytes(&self) -> usize {
        self.shards.iter().map(|s| s.lock().unwrap_or_else(|e| e.into_inner())).map(|s| s.new.bytes() + s.old.bytes()).sum()
    }

    fn next(&self) -> u32 {
        self.order.fetch_add(1, Relaxed)
    }

    /// `me` has the piece of `key`. Gives: another text had it; the sort of that one, when this is the second text and in a
    /// later write; and the end after it.
    fn piece(&self, key: u64, len: usize, me: Me) -> (bool, Option<u8>, End) {
        let mut s = self.shard(key);
        let found = s.get(key).filter(|e| e.who != NOBODY);
        let mut e = found.unwrap_or(Entry { who: me.who, end: NO_END, sort: me.sort, write: me.write });
        let other = e.who != me.who;
        let second = other && e.who != MANY;
        if other {
            e.who = MANY;
        }
        if found.is_none() || second || !s.new.contains_key(&key) {
            s.put(key, e, &self.all_stores);
        }
        drop(s);
        if found.is_none() {
            self.sorts.count(me.sort, 0, len);
        }
        (other, (second && e.write != me.write).then_some(e.sort), e.end)
    }

    /// The end after the piece (or the start) of `key`.
    fn end(&self, key: u64) -> End {
        self.shard(key).get(key).map_or(NO_END, |e| e.end)
    }

    /// A text ends with a piece of these bytes, with this hash, after the piece (or the start) of `key`.
    fn set_end(&self, key: u64, hash: u64, bytes: &[u8]) {
        let Some(new) = End::of(hash, bytes) else { return };
        let mut s = self.shard(key);
        let e = s.get(key).unwrap_or(Entry { who: NOBODY, end: NO_END, sort: 0, write: 0 });
        let same = (e.end.len(), e.end.hash, e.end.last) == (new.len(), new.hash, new.last);
        if !same && !e.end.used() {
            s.put(key, Entry { end: End { at: self.next(), ..new }, ..e }, &self.all_stores);
        }
    }

    /// The end after the piece of `key` is in this text too, from `from` on: the hash of that piece. `lost`: the bytes that
    /// were hashed for ends that are not there, never more than the text has.
    fn has_end(&self, key: u64, end: End, b: &[u8], from: usize, lost: &mut usize) -> Option<u64> {
        let to = from + end.len();
        if to >= b.len() || End::last(&b[from..to]) != end.last || *lost + end.len() > b.len() {
            return None;
        }
        let hash = self.quick.hash(&b[from..to]);
        if hash as u16 != end.hash {
            *lost += end.len();
            return None;
        }
        if !end.used() {
            let mut s = self.shard(key);
            if let Some(e) = s.get(key).filter(|e| e.end == end) {
                s.put(key, Entry { end: End { len: end.len | USED, ..end }, ..e }, &self.all_stores);
            }
        }
        Some(hash)
    }

    /// A text of this span is cut: it is cut also when the span is sent again (an `upsert`), and in the same places, because
    /// others can point to its pieces now, and the writer keeps the document only for the same pieces.
    fn is_cut(&self, key: u64, at: u32) {
        self.shard(key).put(key, Entry { who: NOBODY, end: End { at, ..NO_END }, sort: 0, write: 0 }, &self.all_stores);
    }

    /// The number of this text when it was cut.
    fn was_cut(&self, key: u64) -> Option<u32> {
        self.shard(key).get(key).map(|e| e.end.at)
    }

    fn many(&self, key: u64) -> bool {
        self.shard(key).get(key).is_some_and(|e| e.who == MANY)
    }

    /// The sort of a text (`Sorts`): 128 for the inputs and 128 for the outputs. Two names can be one sort by chance, with new
    /// keys for each store. The input and the output of one name never are: the inputs of a chat come again and its outputs
    /// may not. (They were one sort in one store of 256, and that store cut other texts than the next one.)
    fn sort(&self, kind: &str, name: &str, which: usize) -> u8 {
        (self.keys.hash_one((kind, name)) as u8) << 1 | which as u8
    }

    /// How the input and the output of each span are cut. None: the text is written whole. The time is that of the cut, a
    /// fast hash of each piece and one or two looks into the memory for it; what is hashed for an end that is not there
    /// is at most as long as the text. The identities are made only for a text that is cut.
    pub fn cut(&self, spans: &[Span]) -> Vec<[Option<Marks>; 2]> {
        let mut out: Vec<[Option<Marks>; 2]> = Vec::with_capacity(spans.len());
        let mut yes = vec![[self.all; 2]; spans.len()];
        let mut traces = Vec::with_capacity(spans.len());
        let (mut cutter, mut starts, mut cuts) = (Cutter::new(TARGET), Starts::default(), 0);
        let write = self.writes.fetch_add(1, Relaxed) as u8;
        for (i, s) in spans.iter().enumerate() {
            let hour = s.started_at.div_euclid(3_600_000);
            let trace = self.keys.hash_one((s.trace_id.as_str(), hour));
            traces.push(trace);
            out.push([None, None]);
            for (which, text) in [&s.input, &s.output].into_iter().enumerate() {
                // (A word place is 32 bits in the cutter: a text of 4 GB or more is not cut.)
                if text.len() < CUT_FROM || text.len() >= u32::MAX as usize {
                    continue;
                }
                if !self.holds.swap(true, Relaxed) {
                    self.all_stores.stores.fetch_add(1, Relaxed);
                }
                let key = trace.wrapping_add(self.keys.hash_one((s.span_id.as_str(), which)));
                let was = self.was_cut(key);
                let me = Me {
                    who: (key as u32).clamp(NOBODY + 1, MANY - 1),
                    sort: self.sort(&s.kind, &s.name, which),
                    write,
                    at: was.unwrap_or_else(|| self.next()),
                };
                let keys = starts.keys(&s.trace_id, text);
                let get = |(i, which): (u32, u8)| if which == 0 { &spans[i as usize].input } else { &spans[i as usize].output };
                let found = starts.find(keys, text, |p| get(p).as_str());
                let before = found.map(|(p, common)| (p, out[p.0 as usize][p.1 as usize].as_ref().expect("a text that is cut"), common));
                let before = before.map(|(p, e, common)| (get(p).as_str(), e, common, traces[p.0 as usize] == trace));
                let mut m = self.one(&cutter, text, trace, me, before);
                m.0.from = m.0.from.zip(found).map(|((_, kept), f)| (f.0, kept));
                yes[i][which] |= enough(m.1, text.len()) || self.sorts.often(me.sort) || was.is_some();
                cuts += 1;
                let after = found.filter(|(p, common)| common + CLOSING >= get(*p).len()).map(|f| f.0);
                starts.put(keys, (i as u32, which as u8), after);
                out[i][which] = Some(m.0);
            }
        }
        for i in 0..out.len() {
            let hour = spans[i].started_at.div_euclid(3_600_000);
            for which in 0..2 {
                let Some(mut c) = out[i][which].take() else { continue };
                let text = if which == 0 { &spans[i].input } else { &spans[i].output };
                // The texts of this write that came after it are seen too.
                let start = |k: usize| if k == 0 { 0 } else { c.pieces[k - 1].0 };
                let later = || (0..c.pieces.len()).filter(|k| self.many(traces[i].wrapping_add(c.hashes[*k]))).map(|k| c.pieces[k].0 - start(k));
                if !yes[i][which] && (cuts == 1 || !enough(later().sum(), text.len())) {
                    continue;
                }
                // The identities and the positions: an earlier text that is cut has the first ones.
                let earlier = c.from.and_then(|((i, which), kept)| Some((out[i as usize][which as usize].as_ref()?, kept)));
                let mut ids = Vec::with_capacity(c.pieces.len());
                ids.extend(earlier.iter().flat_map(|(e, kept)| &e.ids[..*kept]));
                for k in ids.len()..c.pieces.len() {
                    ids.push(self.hasher.piece(hour, &text.as_bytes()[start(k)..c.pieces[k].0]));
                }
                let counted = earlier.map_or(&[][..], |(e, kept)| &e.pieces[..kept]);
                c.pieces[..counted.len()].copy_from_slice(counted);
                cutter.count(text, &mut c.pieces, counted.len());
                c.hash = self.hasher.text(&ids, &text.as_bytes()[c.end..]);
                c.ids = ids;
                self.is_cut(traces[i].wrapping_add(self.keys.hash_one((spans[i].span_id.as_str(), which))), c.at);
                out[i][which] = Some(c);
            }
        }
        out
    }

    /// One text: its pieces, and how many of its bytes are in pieces that another text has too. `earlier`: a text of the
    /// same write that starts with the same bytes, its marks, how many bytes, and: it is of this trace and hour.
    fn one(&self, cutter: &Cutter, text: &str, trace: u64, me: Me, earlier: Option<(&str, &Marks, usize, bool)>) -> (Marks, usize) {
        let b = text.as_bytes();
        let key = |hash: u64| trace.wrapping_add(hash);
        let start = self.keys.hash_one((trace, &b[..CUT_FROM]));
        let mut got = Got::default();
        let take = |got: &mut Got, from: usize, to: usize, hash: Option<u64>| {
            let hash = hash.unwrap_or_else(|| self.quick.hash(&b[from..to]));
            let (other, sort, end) = self.piece(key(hash), to - from, me);
            got.repeated += if other { to - from } else { 0 };
            got.again.extend(sort.map(|s| (s, to - from)));
            got.end = end;
            got.hashes.push(hash);
        };
        let (mut lost, mut by_content) = (0, usize::MAX);
        // What the earlier text gives: its first pieces, up to a place where this text alone would be cut in another way,
        // because only one of the two sees an end there. From another trace or hour only the pieces that the content
        // gives.
        let mut from = None;
        let earlier = earlier.map(|(t, m, common, here)| {
            let e = Earlier { text: t, pieces: &m.pieces[..if here { m.pieces.len() } else { m.by_content }], end: m.end };
            // A few of the pieces are enough to say that two texts have them.
            let few = if here { m.pieces.partition_point(|p| p.0 < REPEATED.max(b.len() / REPEATED_PART)) + 1 } else { usize::MAX };
            let (mut at, mut before_it, mut end, mut same) = (0, start, self.end(start), 0);
            for (i, &(to, _)) in e.pieces[..e.same_pieces(common)].iter().enumerate() {
                let (mine, its) = (end.before(me.at) && !self.all, here && end.before(m.at) && !self.all);
                if mine && !its && self.has_end(before_it, end, b, at, &mut lost).is_some() || its && !mine && at + end.len() == to {
                    break;
                }
                if i < few {
                    take(&mut got, at, to, Some(m.hashes[i]));
                } else {
                    got.hashes.push(m.hashes[i]);
                    got.end = self.end(key(m.hashes[i]));
                }
                (at, before_it, end, same) = (to, key(m.hashes[i]), got.end, i + 1);
            }
            if here {
                (from, by_content) = (Some(same), if same > m.by_content { m.by_content } else { usize::MAX });
            }
            (Earlier { pieces: &e.pieces[..same], ..e }, common)
        });
        let mut next = None;
        let (Cut { pieces, end }, known) = cutter.ends_after(text, earlier, |pieces, kept| {
            if pieces.len() == kept && got.hashes.len() > kept {
                // Nothing is taken over after all.
                (got, from) = (Got::default(), None);
            }
            let at = |i: usize| if i == 0 { 0 } else { pieces[i - 1].0 };
            for i in got.hashes.len()..pieces.len() {
                let hash = next.take().filter(|(to, _)| *to == pieces[i].0).map(|n: (usize, u64)| n.1);
                take(&mut got, at(i), pieces[i].0, hash);
            }
            if self.all {
                return None; // (A test that wants every text cut by its content.)
            }
            let (after, end) = got.hashes.last().map_or_else(|| (start, self.end(start)), |h| (key(*h), got.end));
            let to = at(pieces.len()) + end.len();
            next = Some((to, end.before(me.at).then(|| self.has_end(after, end, b, at(pieces.len()), &mut lost))??));
            Some(to)
        });
        let at = |i: usize| if i == 0 { 0 } else { pieces[i - 1].0 };
        for i in got.hashes.len()..pieces.len() {
            let hash = next.take().filter(|(to, _)| *to == pieces[i].0).map(|n| n.1);
            take(&mut got, at(i), pieces[i].0, hash);
        }
        let Got { hashes, repeated, again, .. } = got;
        // The end of this text, for the ones that go on after it.
        let last = at(pieces.len().saturating_sub(1));
        if let Some(hash) = hashes.last().filter(|_| end - last >= STEP && !self.all) {
            self.set_end(hashes.len().checked_sub(2).map_or(start, |i| key(hashes[i])), *hash, &b[last..end]);
        }
        if enough(repeated, b.len()) {
            again.iter().for_each(|&(sort, bytes)| self.sorts.count(sort, 1, bytes));
        }
        let by_content = by_content.min(known).min(pieces.len());
        (Marks { pieces, end, ids: Vec::new(), hash: 0, hashes, from: from.map(|n| ((0, 0), n)), by_content, at: me.at }, repeated)
    }
}

/// What is known of the pieces of a text so far: the hash of each, the bytes of them that another text has too, those that
/// came again in a later write (`Seen::piece`), and the end after the last one.
struct Got {
    hashes: Vec<u64>,
    repeated: usize,
    again: Vec<(u8, usize)>,
    end: End,
}

impl Default for Got {
    fn default() -> Got {
        Got { hashes: Vec::new(), repeated: 0, again: Vec::new(), end: NO_END }
    }
}

/// So many repeated bytes are enough for a text of `len` bytes.
fn enough(repeated: usize, len: usize) -> bool {
    repeated >= REPEATED.max(len / REPEATED_PART)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::tests::{mixed_text, words, Rng};
    use crate::cut::{Tok, MIN_POSITIONS};

    thread_local! {
        /// The bytes that `Quick::hash` read on this thread.
        pub(super) static HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn span(trace: &str, id: &str, input: &str, output: &str) -> Span {
        Span { input: input.into(), output: output.into(), ..Span::new(trace, id, "tool_call", 5) }
    }

    /// Words that nothing else has.
    fn new_text(r: &mut Rng, bytes: usize) -> String {
        let mut t = String::new();
        while t.len() < bytes {
            t.push_str(&format!("{:x} ", r.below(1 << 40)));
        }
        t
    }

    fn places(m: &[Option<Marks>; 2]) -> [Option<Vec<usize>>; 2] {
        [0, 1].map(|i| m[i].as_ref().map(|m| m.pieces.iter().map(|p| p.0).collect()))
    }

    /// A text with nothing in common with another one is whole, also a long one; one with enough in common is cut, in the
    /// write of the other one or in a later one, as an input or an output, at the start or in the middle. Other traces
    /// and other hours do not count, and no repeat inside one text.
    #[test]
    fn only_a_text_that_repeats_is_cut() {
        let mut r = Rng(3);
        let s = Seen::default();
        let cut = |spans: &[Span]| s.cut(spans).iter().map(|m| [0, 1].map(|i| m[i].is_some())).collect::<Vec<_>>();
        let (a, b, c) = (new_text(&mut r, 9000), new_text(&mut r, 300), new_text(&mut r, 20_000));
        assert_eq!(cut(&[span("t", "1", &a, &b), span("t", "2", &c, "")]), [[false; 2]; 2]);
        // The second time, in another write: from now on it is cut.
        assert_eq!(cut(&[span("t", "3", "", &a)]), [[false, true]]);
        assert_eq!(cut(&[span("other", "3", "", &a)]), [[false; 2]], "another trace");
        let mut later = span("t", "4", &a, "");
        later.started_at += 3_600_000;
        assert_eq!(cut(&[later]), [[false; 2]], "another hour");
        // Two texts of one write, and of one span.
        let (d, e) = (new_text(&mut r, 4000), new_text(&mut r, 5000));
        assert_eq!(cut(&[span("t", "5", &d, ""), span("t", "6", &e, &e), span("t", "7", &d, &b)]), [[true, false], [true, true], [true, false]]);
        // In the middle of two new texts: enough for the short one, too little for the long one.
        let middle = |r: &mut Rng, n: usize| format!("{}{d}{}", new_text(r, n), new_text(r, n));
        let texts = [middle(&mut r, 2000), middle(&mut r, 100_000)];
        assert_eq!(cut(&[span("t", "8", &texts[0], ""), span("t", "9", &texts[1], "")]), [[true, false], [false, false]]);
        let again = new_text(&mut r, 6000).repeat(4);
        assert_eq!(cut(&[span("t", "10", &again, "")]), [[false; 2]], "a repeat inside one text");
    }

    /// The steps of chats, each with all of the steps before it: every piece of a step is a piece of the next one, the
    /// last one too, also when each step is a write of its own. And the steps are cut in the same places, however they
    /// are put into writes.
    #[test]
    fn a_chat_is_cut_where_its_steps_end() {
        let mut r = Rng(5);
        let mut ended = 0;
        for round in 0..40 {
            let mut steps: Vec<String> = Vec::new();
            for k in 0..12 {
                let n = 60 + r.below(3000);
                let more = format!("{{\"role\":\"user\",\"n\":{k},\"text\":\"{}\"}}", if round % 4 == 0 { mixed_text(&mut r, n / 60) } else { new_text(&mut r, n) });
                // With the brackets of a list, or with nothing: what comes last goes on in the next step or it does not.
                steps.push(match (steps.last(), round % 2) {
                    (None, 0) => format!("[{more}]"),
                    (Some(last), 0) => format!("{},{more}]", &last[..last.len() - 1]),
                    (None, _) => more,
                    (Some(last), _) => format!("{last}\n{more}"),
                });
            }
            let spans: Vec<Span> = steps.iter().enumerate().map(|(i, t)| span("t", &i.to_string(), t, "")).collect();
            let (one, all, some) = (Seen::default(), Seen::default(), Seen::default());
            let alone: Vec<_> = spans.iter().flat_map(|s| one.cut(std::slice::from_ref(s))).collect();
            let at_once = all.cut(&spans);
            let in_parts: Vec<_> = spans.chunks(5).flat_map(|s| some.cut(s)).collect();
            for (k, text) in steps.iter().enumerate() {
                let (Some(a), Some(b)) = (&alone[k][0], &at_once[k][0]) else {
                    assert!(k < 2 || steps[k - 1].len() < 2 * REPEATED, "step {k} of {} bytes is whole", text.len());
                    continue;
                };
                assert_eq!((&a.pieces, a.end), (&b.pieces, b.end), "round {round}, step {k}");
                if let Some(c) = &in_parts[k][0] {
                    assert_eq!((&a.pieces, a.end), (&c.pieces, c.end), "round {round}, step {k}");
                }
                let Some(before) = k.checked_sub(1).and_then(|k| alone[k][0].as_ref()) else { continue };
                let last = before.ids.last().unwrap();
                if last.len as usize >= STEP && round % 4 != 0 {
                    assert!(a.ids.starts_with(&before.ids), "round {round}, step {k}");
                    ended += 1;
                }
            }
        }
        assert!(ended > 100, "{ended}");
    }

    /// A span that is sent again is cut as the first time (or it was whole then: nobody points to it): the writer keeps a
    /// text that others point to only when it has the same pieces. With the output that came later (the end of a span),
    /// which brings new ends into the chats that hold it; in writes of another size; and with chats that have the same
    /// start and go on in two ways.
    #[test]
    fn a_span_that_comes_again_is_cut_the_same() {
        let mut r = Rng(9);
        let (mut cuts, mut whole) = (0, 0);
        for (batch, mixed) in [(1, false), (3, false), (20, false), (64, false), (1, true), (20, true)] {
            let s = Seen::default();
            let mut spans = Vec::new();
            let mut chats: Vec<String> = Vec::new();
            for chat in 0..8 {
                // (Every second one has the first half of the one before it.)
                let mut h = if chat % 2 == 1 { chats[chat - 1].clone() } else { String::new() };
                for k in 0..10 {
                    let n = 700 + r.below(2500);
                    h.push_str(&new_text(&mut r, n));
                    let n = 100 + r.below(2900);
                    let answer = new_text(&mut r, n);
                    spans.push(span("t", &format!("{chat}-{k}"), &h, &answer));
                    h.push_str(&answer);
                    if k == 4 {
                        chats.push(h.clone());
                    }
                }
                spans.push(span("t", &format!("{chat}-x"), &new_text(&mut r, 5000), ""));
            }
            if batch == 20 {
                // The chats side by side.
                spans.sort_by_key(|s| s.span_id.split_once('-').unwrap().1.to_string());
            }
            let mix = |r: &mut Rng, n: usize| {
                let mut order: Vec<usize> = (0..n).collect();
                (1..n).rev().for_each(|i| order.swap(i, r.below(i + 1)));
                order
            };
            if mixed {
                // The start of a chat can come after its later steps.
                spans = mix(&mut r, spans.len()).into_iter().map(|i| spans[i].clone()).collect();
            }
            let starts: Vec<Span> = spans.iter().map(|s| Span { output: String::new(), ..s.clone() }).collect();
            let mut first: Vec<[Option<Vec<usize>>; 2]> = Vec::new();
            let mut check = |now: Vec<[Option<Marks>; 2]>, of: &[usize]| {
                for (&i, now) in of.iter().zip(now.iter().map(places)) {
                    if i == first.len() {
                        first.push(now);
                        continue;
                    }
                    let first = &mut first[i];
                    for (first, now) in first.iter_mut().zip(now) {
                        match (&first, now) {
                            (Some(f), Some(n)) => {
                                assert_eq!(**f, n, "span {i}, writes of {batch}");
                                cuts += 1;
                            }
                            (Some(_), None) => panic!("span {i}, writes of {batch}: it is whole now"),
                            (None, now) => {
                                whole += usize::from(now.is_some());
                                *first = now;
                            }
                        }
                    }
                }
            };
            let every: Vec<usize> = (0..spans.len()).collect();
            for of in every.chunks(batch) {
                let (a, b) = (&starts[of[0]..][..of.len()], &spans[of[0]..][..of.len()]);
                check(s.cut(a), of);
                // (The outputs are new now: whole or cut. From here on they are the same too, but in this very write.)
                let with: Vec<_> = s.cut(b).into_iter().map(|[a, _]| [a, None]).collect();
                check(with, of);
            }
            for (size, mixed) in [(64, false), (1, false), (7, false), (88, false), (88, true), (7, true), (88, true)] {
                let order = if mixed { mix(&mut r, spans.len()) } else { every.clone() };
                for of in order.chunks(size) {
                    check(s.cut(&of.iter().map(|i| spans[*i].clone()).collect::<Vec<_>>()), of);
                }
            }
        }
        assert!(cuts > 4 * 80 * 5 && whole < cuts / 5, "{cuts} texts cut again, {whole} cut that were whole");
    }

    /// The steps of a chat and then the same text in another trace, or in another hour, in one write: there it is cut as if
    /// the chat were not there (its ends are those of its own trace and hour), and with the identities of its own hour.
    /// Else the text gets other pieces when it is sent again.
    #[test]
    fn another_trace_or_hour_has_its_own_ends() {
        let mut r = Rng(13);
        let mut other = 0;
        for round in 0..30 {
            let mut steps = vec![new_text(&mut r, 3000)];
            for _ in 0..8 {
                let n = 600 + r.below(2000);
                steps.push(format!("{}{}", steps.last().unwrap(), new_text(&mut r, n)));
            }
            let mut all: Vec<Span> = steps.iter().enumerate().map(|(i, t)| span("a", &i.to_string(), t, "")).collect();
            let last = steps.last().unwrap();
            let mut twice = [span(if round % 2 == 0 { "b" } else { "a" }, "x", last, ""), span(if round % 2 == 0 { "b" } else { "a" }, "y", last, "")];
            if round % 2 == 1 {
                twice.iter_mut().for_each(|s| s.started_at += 3_600_000);
            }
            all.extend(twice.clone());
            let s = Seen::default();
            let with = s.cut(&all);
            let alone = Seen::default().cut(&twice);
            other += usize::from(places(&with[8]) != places(&with[9]));
            for i in 0..2 {
                assert_eq!(places(&with[9 + i]), places(&alone[i]), "round {round}");
                let again = s.cut(&twice[i..][..1]);
                let ids = |m: &[Option<Marks>; 2]| m[0].as_ref().map(|m| (m.ids.clone(), m.hash));
                assert!(ids(&again[0]).is_some() && ids(&again[0]) == ids(&with[9 + i]), "round {round}");
            }
        }
        assert!(other > 20, "{other} chats with an end that the other text has not");
    }

    /// C1 and C2 of `cut.rs` for a text that is cut where earlier texts ended: the words and the positions are those of
    /// the text, and a piece that is not the last one has its 8 positions. Texts of every script, each the start of the
    /// next one up to anywhere.
    #[test]
    fn the_pieces_have_the_words_of_the_text() {
        let mut r = Rng(21);
        let s = Seen::default();
        let (mut texts, mut ends) = (vec![mixed_text(&mut r, 40)], 0);
        let mut cutter = Cutter::new(TARGET);
        for i in 0..3000 {
            let from = &texts[r.below(texts.len())];
            let mut to = if i % 2 == 0 { from.len() } else { r.below(from.len() + 1) };
            while !from.is_char_boundary(to) {
                to -= 1;
            }
            let n = r.below(30);
            let text = format!("{}{}", &from[..to], mixed_text(&mut r, n));
            if let Some(m) = s.cut(&[span("t", &i.to_string(), &text, "")])[0][0].as_ref() {
                let alone = cutter.cut(&text);
                ends += usize::from(alone.pieces != m.pieces);
                let (mut start, mut base, mut got) = (0, 0u32, Vec::new());
                for (k, &(end, positions)) in m.pieces.iter().enumerate() {
                    let piece = &text[start..end];
                    got.extend(words(piece).into_iter().map(|(pos, w)| (base as usize + pos, w)));
                    let mut raw: Vec<Tok> = Vec::new();
                    cutter.words(piece, &mut raw);
                    let n = raw.last().map_or(0, |t| t.pos + 1);
                    assert_eq!(base + n, positions, "piece {k} of {text:?}");
                    assert!(k + 1 == m.pieces.len() || n >= MIN_POSITIONS, "piece {k} of {text:?}");
                    (start, base) = (end, positions);
                }
                assert_eq!(got, words(&text), "{text:?}");
                assert_eq!((start, m.end), (alone.end, alone.end), "{text:?}");
            }
            if text.len() < 40_000 {
                texts.push(text);
            }
            if texts.len() > 40 {
                texts.swap_remove(r.below(40));
            }
        }
        assert!(ends > 500, "{ends} texts with a cut where an earlier one ended");
    }

    /// Whole writes, with texts that start as others of the same write, of its trace and of another one, which are cut or not:
    /// each piece of a cut text has the position and the identity that its bytes alone say, and the text its hash.
    #[test]
    fn a_cut_text_has_its_positions_and_identities() {
        let mut r = Rng(58);
        let mut s = Seen::default();
        let mut cutter = Cutter::new(TARGET);
        let (mut texts, mut raw): (Vec<String>, Vec<Tok>) = (vec![mixed_text(&mut r, 60)], Vec::new());
        let (mut cut, mut whole, mut taken) = (0, 0, 0);
        for i in 0..20_000 {
            if i % 4 == 0 {
                s = Seen::default(); // (Else every new text is soon cut at once: `Sorts`.)
            }
            let spans: Vec<Span> = (0..1 + r.below(8)).map(|k| {
                let from = &texts[r.below(texts.len())];
                let mut to = if r.below(2) == 0 { from.len() } else { r.below(from.len() + 1) };
                while !from.is_char_boundary(to) {
                    to -= 1;
                }
                // Half of the texts start anew, with words that no other text has: most of them stay whole.
                let start = [&from[..to], ""][r.below(2)].to_string();
                let n = r.below(30);
                let text = format!("{start}{}{}", new_text(&mut r, 1500), mixed_text(&mut r, n / 10));
                if text.len() < 30_000 {
                    texts.push(text.clone());
                }
                let mut x = span(["t", "u"][r.below(2)], &format!("{i}-{k}"), &text, "");
                x.started_at += 3_600_000 * i64::from(r.below(4) == 0);
                x
            }).collect();
            for (x, m) in spans.iter().zip(s.cut(&spans)) {
                let Some(m) = &m[0] else {
                    whole += usize::from(x.input.len() >= CUT_FROM);
                    continue;
                };
                let (hour, mut from, mut positions) = (x.started_at.div_euclid(3_600_000), 0, 0);
                assert_eq!(m.ids.len(), m.pieces.len());
                for (k, (&(to, after), id)) in m.pieces.iter().zip(&m.ids).enumerate() {
                    cutter.words(&x.input[from..to], &mut raw);
                    positions += raw.last().map_or(0, |t| t.pos + 1);
                    assert_eq!((after, *id), (positions, s.hasher.piece(hour, &x.input.as_bytes()[from..to])), "piece {k} of {:?}", x.input);
                    from = to;
                }
                assert_eq!((from, m.hash), (m.end, s.hasher.text(&m.ids, &x.input.as_bytes()[m.end..])), "{:?}", x.input);
                (cut, taken) = (cut + 1, taken + usize::from(m.from.is_some_and(|f| f.1 > 0)));
            }
            while texts.len() > 40 {
                texts.swap_remove(r.below(texts.len()));
            }
        }
        assert!(cut > 2_000 && whole > 2_000 && taken > 400, "{cut} texts cut, {whole} whole, {taken} that start as one of their write");
    }

    /// A new text is cut at once when the texts of its sort often come again in a LATER write; never because they come
    /// again in the same write, and not a text of another sort.
    #[test]
    fn a_sort_that_comes_again_is_cut_at_once() {
        let mut r = Rng(33);
        for later in [false, true] {
            let s = Seen::default();
            let texts: Vec<String> = (0..40).map(|_| new_text(&mut r, 4000)).collect();
            let of = |name: &str, what: &str, texts: &[String]| texts.iter().enumerate().map(|(i, t)| Span { name: name.into(), ..span("t", &format!("{what}{i}"), t, "") }).collect::<Vec<_>>();
            let (a, b) = (of("x", "a", &texts), of("x", "b", &texts));
            if later {
                s.cut(&a);
                s.cut(&b);
            } else {
                s.cut(&[a, b].concat());
            }
            let new = new_text(&mut r, 4000);
            // Two names are one sort once in 128 (new keys for each `Seen`): a name of another one.
            let sort = |name: &str| s.sort(&span("t", "x", "", "").kind, name, 0);
            let other = (0..).map(|i| format!("y{i}")).find(|n| sort(n) != sort("x")).unwrap();
            assert!(s.cut(&of(&other, "c", &[new]))[0][0].is_none(), "another sort");
            let new = new_text(&mut r, 4000);
            let at_once = of("x", "d", &[new]);
            assert_eq!(s.cut(&at_once)[0][0].is_some(), later);
            // Many new texts of the sort: it does not come again often any more. But the text that was cut is cut also when
            // it is sent again: others can point to it.
            let many: Vec<String> = (0..700).map(|_| new_text(&mut r, 4000)).collect();
            s.cut(&of("x", "e", &many));
            let new = new_text(&mut r, 4000);
            assert!(s.cut(&of("x", "f", &[new]))[0][0].is_none());
            assert_eq!(s.cut(&at_once)[0][0].is_some(), later);
        }
    }

    /// The input and the output of one name are two sorts, whatever the keys of the store. (The test
    /// `the_words_of_a_load_are_made_side_by_side` failed when one of its four stores had keys that made them one.)
    #[test]
    fn an_input_and_an_output_are_never_one_sort() {
        for _ in 0..5000 {
            let s = Seen::default();
            assert_ne!(s.sort("llm", "chat", 0), s.sort("llm", "chat", 1));
        }
    }

    /// The work of a text has a limit: at most its bytes two times are hashed, also when there is an end after each of its
    /// pieces that looks as if it were in the text too (its length fits, and its last bytes are there).
    #[test]
    fn ends_that_are_not_there_cost_at_most_the_text() {
        let mut r = Rng(44);
        let (s, mut cutter) = (Seen::default(), Cutter::new(TARGET));
        let text = new_text(&mut r, 60_000);
        let places: Vec<usize> = cutter.cut(&text).pieces.iter().map(|p| p.0).collect();
        let mut ends = 0;
        for (k, &at) in places.iter().enumerate().filter(|(_, at)| **at + 5000 < text.len()) {
            // A last piece of 3,000 bytes and more with no cut in it: not the bytes of the text, but the last ones.
            for _ in 0..500 {
                // (A space where the text has one: else the place is inside a word.)
                let space = if text[at..].starts_with(' ') { " " } else { "" };
                let mut t = format!("{}{space}{}", &text[..at], new_text(&mut r, 3000));
                let last = t.len();
                t.push_str(&text[last..last + 16]);
                let pieces = cutter.cut(&t).pieces;
                if pieces.len() == k + 2 && pieces.iter().map(|p| p.0).take(k + 1).eq(places[..=k].iter().copied()) {
                    s.cut(&[span("t", &format!("e{k}"), &t, "")]);
                    ends += 1;
                    break;
                }
            }
        }
        assert!(ends * 3000 > 2 * text.len(), "{ends} ends");
        HASHED.set(0);
        s.cut(&[span("t", "the text", &text, "")]);
        assert!(HASHED.get() > text.len() * 3 / 2 && HASHED.get() <= 2 * text.len(), "{} bytes hashed for a text of {}", HASHED.get(), text.len());
    }

    /// The memory has a fixed limit, and it forgets what is old, not what is asked for again and again.
    #[test]
    fn the_memory_has_a_limit() {
        let s = Seen::of(All::new(ALL_BYTES));
        for i in 0..2_000_000u64 {
            let key = i.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            assert!(!s.piece(key, 1000, Me { who: 1, sort: 0, write: 0, at: 0 }).0);
            s.piece(7, 1000, Me { who: 2, sort: 0, write: 0, at: 0 });
        }
        let held = s.bytes();
        assert_eq!(SEEN_BYTES, 2 * SHARDS * crate::piece_memory::map_bytes::<u64, Entry>(ENTRIES));
        assert!(held <= SEEN_BYTES && held > SEEN_BYTES / 2 && SEEN_BYTES < 14 << 20, "{held} of {SEEN_BYTES}");
        let known = |i: u64| s.shard(i.wrapping_mul(0x9e37_79b9_7f4a_7c15)).get(i.wrapping_mul(0x9e37_79b9_7f4a_7c15)).is_some();
        assert!(known(1_999_999) && known(1_999_999 - (SHARDS * ENTRIES / 2) as u64) && !known(0));
        assert!(s.shard(7).get(7).is_some(), "asked for all the time");
    }

    /// D680: the memories of all stores of a process have one limit, each store has its share of it, and a store with no
    /// writes gives its memory back.
    #[test]
    fn the_stores_of_a_process_share_one_limit() {
        let all = All::new(8 << 20);
        let floor = 2 * SHARDS * crate::piece_memory::map_bytes::<u64, Entry>(FLOOR);
        assert_eq!(floor, 64 << 10);
        // New pieces, as the texts of a store bring them.
        let more = |s: &Seen, from: u64, n: u64| {
            if !s.holds.swap(true, Relaxed) {
                all.stores.fetch_add(1, Relaxed);
            }
            for i in from..from + n {
                s.piece(i.wrapping_mul(0x9e37_79b9_7f4a_7c15), 1000, Me { who: 1, sort: 0, write: 0, at: 0 });
            }
        };
        let held = || all.account.reserved();
        // A small store takes what it needs: 1,000 pieces.
        let first = Seen::of(all.clone());
        more(&first, 0, 1_000);
        assert!(first.bytes() == held() && held() < 100 << 10, "{} bytes for 1,000 pieces", held());
        // Alone, a store has all of the limit.
        more(&first, 1_000, 400_000);
        assert!(held() > 5 << 20 && held() <= 8 << 20, "{}", held());
        // 100 stores write: never more than the limit and the floor of each, and the first one gives back what is over
        // its share.
        let others: Vec<Seen> = (0..99).map(|_| Seen::of(all.clone())).collect();
        for round in 0..4 {
            for s in others.iter().chain([&first]) {
                more(s, round * 20_000, 20_000);
                assert!(held() <= (8 << 20) + 100 * floor, "{}", held());
            }
        }
        let share = ((8 << 20) / 100).max(floor);
        assert!(first.bytes() <= share && others.iter().all(|s| s.bytes() <= share), "{} of {share}", first.bytes());
        assert_eq!(held(), first.bytes() + others.iter().map(Seen::bytes).sum::<usize>(), "every byte is counted");
        // No write for a minute: a store gives its memory back when the process holds much, and else it waits.
        assert!(held() > 4 << 20, "{}", held());
        others[0].rest(0);
        assert!(others[0].bytes() > 0);
        others.iter().for_each(|s| s.rest(1));
        assert!(others[0].bytes() == 0 && held() <= 4 << 20, "{}", held());
        first.rest(REST_MINUTES - 1);
        assert!(first.bytes() > 0);
        first.rest(REST_MINUTES);
        assert_eq!(first.bytes(), 0);
        // The rest go with their stores, and one store alone has all of it again.
        drop(others);
        assert_eq!((held(), all.stores.load(Relaxed)), (0, 0));
        more(&first, 0, 400_000);
        assert!(held() > 5 << 20, "{}", held());
        // A store has its floor whatever the others hold: here the process has no room at all.
        let none = Seen::of(All::new(1));
        (0..100_000u64).for_each(|i| {
            none.piece(i.wrapping_mul(0x9e37_79b9_7f4a_7c15), 1000, Me { who: 1, sort: 0, write: 0, at: 0 });
        });
        assert_eq!(none.bytes(), floor);
    }

    /// The limit of the product as the allocator sees it: big stores first, then many small ones, then all write on. What
    /// the docs say: at most 64 MiB together, plus 64 KB for each store.
    #[test]
    fn a_hundred_stores_hold_no_more_than_the_limit_says() {
        use crate::load::counting;
        const STORES: usize = 100;
        let all = All::new(ALL_BYTES);
        let stores: Vec<Seen> = (0..STORES).map(|_| Seen::of(all.clone())).collect();
        let limit = ALL_BYTES + STORES * (64 << 10);
        let before = counting::mark();
        let write = |s: &Seen, from: u64, n: u64| {
            if !s.holds.swap(true, Relaxed) {
                all.stores.fetch_add(1, Relaxed);
            }
            (from..from + n).for_each(|i| drop(s.piece(i.wrapping_mul(0x9e37_79b9_7f4a_7c15), 1000, Me { who: 1, sort: 0, write: 0, at: 0 })));
            let held = counting::since(before).0;
            assert!(held <= limit as isize && all.account.reserved() <= limit, "{held} bytes, {} counted, of {limit}", all.account.reserved());
        };
        for (k, s) in stores.iter().enumerate() {
            write(s, 0, if k < 4 { 500_000 } else if k < 8 { 250_000 } else { 4_000 });
        }
        assert!(all.account.reserved() > ALL_BYTES / 2, "{}", all.account.reserved());
        for round in 1..4 {
            stores.iter().for_each(|s| write(s, round * 1_000_003, 20_000));
        }
        assert_eq!(all.account.reserved(), stores.iter().map(Seen::bytes).sum::<usize>());
        drop(stores);
        assert_eq!((all.stores.load(Relaxed), all.account.reserved()), (0, 0));
    }

    /// A caller that panics with a map in its hands takes nothing with it: the store goes on, and gives all back.
    #[test]
    fn a_panic_of_a_caller_leaves_the_memory_whole() {
        let all = All::new(ALL_BYTES);
        let s = Seen::of(all.clone());
        let text = "test ".repeat(1024);
        s.cut(&[span("t", "s", &text, "")]);
        assert!(all.account.reserved() > 0);
        for i in 0..SHARDS as u64 {
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _map = s.shard(i << 60);
                panic!("planted: a caller panics while it holds a map");
            }));
            assert!(panicked.is_err());
        }
        s.cut(&[span("t", "s2", &text, "")]);
        assert_eq!(s.bytes(), all.account.reserved());
        s.rest(REST_MINUTES);
        assert_eq!(s.bytes(), 0);
        drop(s);
        assert_eq!((all.stores.load(Relaxed), all.account.reserved()), (0, 0));
    }
}
