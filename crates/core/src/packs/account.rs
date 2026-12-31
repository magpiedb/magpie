//! The memory of the packs of the process (ANU-157, gate 7; docs/pack-design.md section 8.6; the facts for a builder:
//! docs/agent-pack-lists.md).
//!
//! ONE account for all packs of all stores of the process, with a limit. RESERVE FIRST, THEN USE: a `Lease` is taken
//! before the bytes are allocated, and it is given back after they are freed (a value drops before its lease).
//!
//! What is in it: an open pack (directory, tables, blocks), a start text, and of a search of packs the live rows of a
//! pack, its sets of rows, a page of a list, an unpacked frame, the kept states, the answer.
//!
//! TWO PARTS. The limit is cut in two: the WIDE part (the limit less the floor) and the FLOOR.
//!
//! - Every reservation tries the wide part first. With no room there, what nobody uses goes (`evict`): the start texts,
//!   then the open packs, of each the one that was used longest ago first. A start text is up to 4 MiB and only frames
//!   need it. The rest of an open pack is small and every question needs it. (With both in one, a store of more packs than
//!   had room opened every pack again at every call.)
//! - Still no room: the caller gets None. It lets go of what it holds for its pack, takes the LANE (one thread of
//!   the process at a time) and works on one pack and one frame at a time, with bytes of the floor. Only the holder
//!   of the lane takes bytes of the floor, so they are always there.
//!
//! NO DEADLOCK. A thread never waits for memory. It waits for the lane only, and the holder of the lane waits for
//! nothing: not for memory (the floor is its own), not for the lane, not for a scan. A lock of this file is never
//! held over a wait.
//!
//! OVER THE FLOOR. One pack and one frame of the sizes that the writer makes fit in the floor (`FLOOR`, and the page
//! of this gate). A file at the limits of the format (3.10) can need more. Then the bytes are taken all the same and
//! counted (`FORCED`): the call ends, and the number says that the account was over its limit.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::{AcqRel, Relaxed};
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use crate::piece_memory::Phase;

/// The start value of the limit: the proposal of the design (8.6). Why it holds: docs/agent-pack-lists.md, D-pack-7-2.
pub const LIMIT: usize = 128 << 20;
/// The start value of the floor: one pack and one frame of the writer, with the sets of one question.
pub const FLOOR: usize = 48 << 20;

/// The places in `Account::counts`.
pub const NAMES: [&str; 8] = [
    "reservations granted",
    "reservations with no room in the wide part",
    "open packs that went for room",
    "times the lane was taken",
    "reservations from the floor",
    "reservations over the limit (forced)",
    "packs opened",
    "packs opened in the lane, not kept",
];
pub(crate) const GRANTED: usize = 0;
pub(crate) const NO_ROOM: usize = 1;
pub(crate) const EVICTED: usize = 2;
pub(crate) const LANES: usize = 3;
pub(crate) const FROM_FLOOR: usize = 4;
pub(crate) const FORCED: usize = 5;
pub(crate) const OPENED: usize = 6;
pub(crate) const OPENED_NARROW: usize = 7;

pub(crate) struct Account {
    limit: AtomicUsize,
    floor: AtomicUsize,
    /// Bytes held of the wide part, and of the floor.
    wide: AtomicUsize,
    narrow: AtomicUsize,
    /// The most that both held together.
    high: AtomicUsize,
    counts: [AtomicU64; 8],
    lane: Mutex<()>,
    /// The start texts (false) and the open packs (true) that can go, by the tick of their last use.
    loaded: Mutex<Lru>,
}

#[derive(Default)]
struct Lru {
    tick: u64,
    by_tick: BTreeMap<(bool, u64), Weak<super::Open>>,
}

thread_local! {
    /// This thread holds the lane: its reservations may come from the floor.
    static NARROW: Cell<bool> = const { Cell::new(false) };
}

/// The account of the process.
pub(crate) fn account() -> &'static Account {
    static A: OnceLock<Account> = OnceLock::new();
    A.get_or_init(|| Account {
        limit: AtomicUsize::new(LIMIT),
        floor: AtomicUsize::new(FLOOR),
        wide: AtomicUsize::new(0),
        narrow: AtomicUsize::new(0),
        high: AtomicUsize::new(0),
        counts: Default::default(),
        lane: Mutex::new(()),
        loaded: Mutex::default(),
    })
}

/// Bytes of the account, given back when it drops. Not `Clone`: the bytes are held once.
#[derive(Debug, Default)]
pub(crate) struct Lease {
    wide: usize,
    narrow: usize,
}

impl Lease {
    pub(crate) fn bytes(&self) -> usize {
        self.wide + self.narrow
    }

    /// Gives back all but `keep` bytes. With `keep` over what it holds, nothing changes.
    pub(crate) fn shrink(&mut self, keep: usize) {
        let mut less = self.bytes().saturating_sub(keep);
        let a = account();
        let n = less.min(self.narrow);
        a.give(&a.narrow, n);
        (self.narrow, less) = (self.narrow - n, less - n);
        a.give(&a.wide, less);
        self.wide -= less;
    }

    /// Has it bytes of the floor? Then what it pays for must go before the lane is free again.
    pub(crate) fn of_floor(&self) -> bool {
        self.narrow > 0
    }

    /// The bytes of another lease are held by this one from now on.
    pub(crate) fn join(&mut self, mut other: Lease) {
        self.wide += std::mem::take(&mut other.wide);
        self.narrow += std::mem::take(&mut other.narrow);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.shrink(0)
    }
}

/// The lane: one thread of the process at a time. Its holder may take bytes of the floor.
pub(crate) struct Lane(Option<MutexGuard<'static, ()>>);

impl Drop for Lane {
    fn drop(&mut self) {
        if self.0.is_some() {
            NARROW.with(|n| n.set(false));
        }
    }
}

/// Does this thread hold the lane?
pub(crate) fn narrow() -> bool {
    NARROW.with(Cell::get)
}

impl Account {
    fn give(&self, part: &AtomicUsize, bytes: usize) {
        if bytes > 0 {
            let before = part.fetch_sub(bytes, AcqRel);
            debug_assert!(before >= bytes, "the account of the packs gave back {bytes} bytes of {before}");
            crate::piece_memory::outside(Phase::Packs, bytes, false);
        }
    }

    fn took(&self, bytes: usize) {
        crate::piece_memory::outside(Phase::Packs, bytes, true);
        self.high.fetch_max(self.wide.load(Relaxed) + self.narrow.load(Relaxed), Relaxed);
        self.counts[GRANTED].fetch_add(1, Relaxed);
    }

    fn try_wide(&self, bytes: usize) -> bool {
        let room = self.limit.load(Relaxed).saturating_sub(self.floor.load(Relaxed));
        let mut cur = self.wide.load(Relaxed);
        loop {
            match cur.checked_add(bytes) {
                Some(next) if next <= room => match self.wide.compare_exchange_weak(cur, next, AcqRel, Relaxed) {
                    Ok(_) => return true,
                    Err(now) => cur = now,
                },
                _ => return false,
            }
        }
    }

    /// `bytes` of the account, before they are used. None: the wide part has no room, also after every open pack
    /// that nobody uses went, and this thread does not hold the lane. The holder of the lane always gets its bytes.
    /// Never waits.
    pub(crate) fn take(&self, bytes: usize) -> Option<Lease> {
        if bytes == 0 {
            return Some(Lease::default());
        }
        loop {
            if self.try_wide(bytes) {
                self.took(bytes);
                return Some(Lease { wide: bytes, narrow: 0 });
            }
            if !self.evict() {
                break;
            }
        }
        if !narrow() {
            self.counts[NO_ROOM].fetch_add(1, Relaxed);
            return None;
        }
        Some(self.from_floor(bytes))
    }

    fn from_floor(&self, bytes: usize) -> Lease {
        let now = self.narrow.fetch_add(bytes, AcqRel) + bytes;
        self.counts[if now > self.floor.load(Relaxed) { FORCED } else { FROM_FLOOR }].fetch_add(1, Relaxed);
        self.took(bytes);
        Lease { wide: 0, narrow: bytes }
    }

    /// Takes the lane. It waits for the thread that has it, and for nothing else. A thread that holds it already
    /// goes on (the guard then does nothing).
    pub(crate) fn lane(&'static self) -> Lane {
        if narrow() {
            return Lane(None);
        }
        let guard = self.lane.lock().unwrap_or_else(|e| e.into_inner());
        NARROW.with(|n| n.set(true));
        self.counts[LANES].fetch_add(1, Relaxed);
        Lane(Some(guard))
    }

    pub(crate) fn count(&self, i: usize) {
        self.counts[i].fetch_add(1, Relaxed);
    }

    /// An open pack (`reader`), or its start text, was used now: of its kind it goes last.
    pub(crate) fn used(&self, open: &Arc<super::Open>, reader: bool, tick: &mut u64) {
        let mut lru = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        lru.by_tick.remove(&(reader, *tick));
        lru.tick += 1;
        *tick = lru.tick;
        lru.by_tick.insert((reader, *tick), Arc::downgrade(open));
    }

    /// Lets go of the start text, or with none of them the open pack, that was used longest ago and that nobody uses
    /// now. False: there is none.
    fn evict(&self) -> bool {
        let mut lru = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        let mut gone = vec![];
        let mut freed = None;
        for (tick, weak) in lru.by_tick.iter() {
            let Some(open) = weak.upgrade() else {
                gone.push(*tick);
                continue;
            };
            // A pack whose lock is taken is being opened or asked for: it stays.
            if let Some(held) = open.let_go(*tick) {
                gone.push(*tick);
                freed = Some(held);
                break;
            }
        }
        for tick in gone {
            lru.by_tick.remove(&tick);
        }
        drop(lru);
        if freed.is_some() {
            self.counts[EVICTED].fetch_add(1, Relaxed);
        }
        freed.is_some()
    }

    /// For tests and the status: the limit, the floor, bytes held now, the most held, and the counts (`NAMES`).
    pub(crate) fn state(&self) -> State {
        State {
            limit: self.limit.load(Relaxed),
            floor: self.floor.load(Relaxed),
            held: self.wide.load(Relaxed) + self.narrow.load(Relaxed),
            floor_held: self.narrow.load(Relaxed),
            high: self.high.load(Relaxed),
            counts: std::array::from_fn(|i| self.counts[i].load(Relaxed)),
        }
    }

    /// Sets the limit and the floor of the process, and starts `high` and the counts again. Gives what was set
    /// before. Not while a search of packs runs: bytes that are held stay held.
    pub(crate) fn set(&self, limit: usize, floor: usize) -> (usize, usize) {
        let was = (self.limit.swap(limit, Relaxed), self.floor.swap(floor.min(limit), Relaxed));
        // The open packs that nobody uses go: what is held after it is held by somebody.
        while self.evict() {}
        self.high.store(self.wide.load(Relaxed) + self.narrow.load(Relaxed), Relaxed);
        self.counts.iter().for_each(|c| c.store(0, Relaxed));
        was
    }
}

/// What the account says of itself (`testing::pack_memory`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub limit: usize,
    pub floor: usize,
    pub held: usize,
    /// Of `held`, the bytes of the floor. With no call at work it is 0: only the holder of the lane has such bytes.
    pub floor_held: usize,
    pub high: usize,
    pub counts: [u64; 8],
}

/// The bytes of one set of rows of a pack with `rows` rows.
pub(crate) fn set_bytes(rows: usize) -> usize {
    rows.div_ceil(64) * 8 + 32
}
