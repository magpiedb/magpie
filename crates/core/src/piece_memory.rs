//! Gate 6, step 1 (`docs/PLAN.md` D-g6w-1; the design of gate 6, sections 2.1 and 2.6): byte accounts, their
//! leases, and buffers that pay for their own growth. Not an API: `#[doc(hidden)]`, for the engine and its tests.
//!
//! An [`Account`] admits bytes up to its limit and, through its parent (a sublimit inside a larger account), up to
//! every limit above it, all or nothing. A [`Lease`] holds bytes of one account and gives them back when it drops.
//! The rules (design 2.1):
//!
//! 1. Charge BEFORE the allocation, the whole destination while the old buffer still exists. Growth is
//!    allocate-copy-drop ([`BVec::room`], [`BString::room`], [`BMap::room`], [`BTable::room`]), never a `reserve`
//!    whose size is not ours. The size of a block is the size Rust asks for, rounded up to the classes of the
//!    allocator ([`block`]); a hash table is counted by its buckets ([`table_bytes`]).
//! 2. A lease moves with the object it pays for ([`Budgeted`], and each buffer type holds its own lease), never with
//!    the function that made it. Clearing a buffer keeps its charge; dropping it gives the charge back AFTER the
//!    buffer is freed (the buffer is the first field, the lease the last: Rust drops fields in that order).
//! 3. A refusal changes nothing: no level of the chain keeps a part of the bytes, and no buffer was made.
//! 4. The counters say what they count: bytes reserved now, the most reserved (high water), the admissions, the
//!    refusals by reason, and the charges made after an allocation (`late`, which must stay 0).
//!
//! The phase (`enter`): a thread says what its allocations are for, so that a test allocator can tag each block and
//! check, at every allocation, that the bytes of a phase in use are at most the bytes its accounts reserved
//! ([`reserved_in`]; `tests/gate6_support`). A thread-local cell, read by the allocator of a test only. The bytes of
//! a lease count for the phase of the account the lease is on, also when that account is a sublimit with a phase of
//! its own ([`Account::sub_as`]: the reload sublimit of W is of the phase `Load`): each account is checked against
//! its own blocks, never against the blocks of the account above it.
//!
//! The handoff ([`Lease::leave_sub`]): bytes that a sublimit holds become bytes of its parent alone. The parent
//! holds them already, so nothing is asked and nothing can be refused; no moment has them in neither account or
//! in the parent twice. A move that asks the destination again must never come after a change (the first design had
//! one, `move_to`: with W full it was refused for bytes W already held).

use std::cell::{Cell, RefCell};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash};
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed};
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, OnceLock};

/// What the allocations of a thread are for, now (`enter`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Phase {
    None = 0,
    /// The writer's pieces: the tables, the word cache, the plan of a text (account W, design 2.1).
    Writer = 1,
    /// The load of a trace's tables (gate 3d; the reload sublimit of W).
    Load = 2,
    /// Reader state and the work of a public call (account R).
    Read = 3,
    /// The fallback scan (account S).
    Scan = 4,
    /// The documents the writer thread makes of the texts of its spans (`Fields::put_texts`): outside W, and handed
    /// to Tantivy's queue, which frees them when it has indexed them (with pieces off the caller's thread makes
    /// them). No account: the mark lets a test allocator tell them from the pieces' own bytes (gate 6, F69).
    Docs = 5,
    /// The tests: a sublimit with a phase of its own (`tests/gate6_alloc.rs`).
    Test2 = 6,
    /// The tests of this module.
    Test = 7,
    /// The packs of the process (packs/account.rs, ANU-157 gate 7): open packs and the work of a search of packs. Its
    /// account is not an `Account` of this file (it has a floor and a lane): it tells its bytes with `outside`.
    Packs = 8,
}

/// The number of phases (the size of the arrays of a test allocator).
pub const PHASES: usize = 9;

/// The bytes reserved now by the accounts of each phase, over the whole process (a byte counts once, for the phase
/// of the account its lease is on).
static RESERVED: [AtomicUsize; PHASES] = [const { AtomicUsize::new(0) }; PHASES];

thread_local! {
    static NOW: Cell<u8> = const { Cell::new(0) };
}

/// The phase of this thread (0 when none, or in the destructor of a thread-local).
pub fn phase() -> u8 {
    NOW.try_with(Cell::get).unwrap_or(0)
}

/// The bytes that the leases of the accounts of a phase hold now, in the whole process. A test allocator reads it
/// at every allocation of that phase: no allocation of a phase may take its bytes in use over this.
pub fn reserved_in(phase: u8) -> usize {
    RESERVED.get(phase as usize).map_or(0, |r| r.load(Acquire))
}

/// An account that is not of this file (packs/account.rs) took or gave back bytes of `phase`: they count in
/// `reserved_in`.
pub(crate) fn outside(phase: Phase, bytes: usize, took: bool) {
    match took {
        true => RESERVED[phase as usize].fetch_add(bytes, AcqRel),
        false => RESERVED[phase as usize].fetch_sub(bytes, AcqRel),
    };
}

/// The thread is in `phase` until the guard drops (then in the phase it was in before).
pub fn enter(phase: Phase) -> InPhase {
    InPhase(NOW.with(|c| c.replace(phase as u8)))
}

#[must_use = "the phase ends when this drops"]
pub struct InPhase(u8);

impl Drop for InPhase {
    fn drop(&mut self) {
        let _ = NOW.try_with(|c| c.set(self.0));
    }
}

/// Why bytes are asked for: the refusals are counted by it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Why {
    /// The maps of a table of pieces (by identity, by number, the texts).
    Table = 0,
    /// The map of the hours of a trace's tables.
    Hours = 1,
    /// The word cache of a batch (`plan::budget::BatchWords`).
    Words = 2,
    /// The plan of one text: its scratch and what the document gets.
    Plan = 3,
    /// A text that keeps its part (a trial and its keep).
    Keep = 4,
    /// The load of a trace (gate 3d) and its publication.
    Load = 5,
    /// The tests.
    Test = 6,
}

/// The number of reasons (`Why`).
pub const WHYS: usize = 7;
/// The counts an owner keeps on its account (`Account::note`).
pub const NOTES: usize = 18;

/// Bytes refused: the account that refused (the first in the chain with no room), why, how many were asked for,
/// and the room that account had.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refused {
    pub account: &'static str,
    pub why: Why,
    pub asked: usize,
    pub room: usize,
}

/// A count of bytes with a limit. Shared (`Arc`): every lease holds its account.
pub struct Account {
    name: &'static str,
    phase: Phase,
    limit: usize,
    /// A sublimit inside this account: every byte admitted here is admitted there too.
    parent: Option<Arc<Account>>,
    reserved: AtomicUsize,
    high: AtomicUsize,
    granted: AtomicU64,
    refused: [AtomicU64; WHYS],
    /// Charges made after an allocation that was larger than its reservation (`Lease::late`): never in a correct
    /// build (the tests assert 0).
    late: AtomicU64,
    /// Charges past the limit that a change which must not fail made (`Lease::force`).
    forced: AtomicU64,
    /// Counts of the owner of the account, by its own numbering (`note`, `notes`): what it did for room.
    notes: [AtomicU64; NOTES],
    /// Test hook: refuse the admission number `refuse_at` and the `refuse_count - 1` after it (0: every one after it);
    /// `refuse_at` 0: never. The admissions are counted in `asked` (also the ones of a sublimit that reach this account).
    refuse_at: AtomicU64,
    refuse_count: AtomicU64,
    asked: AtomicU64,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Account({} {} of {})", self.name, self.reserved(), self.limit)
    }
}

/// An account with no limit (the tables a load makes before they are published to a writer's account, and tests).
pub fn unmetered() -> &'static Arc<Account> {
    static U: OnceLock<Arc<Account>> = OnceLock::new();
    U.get_or_init(|| Account::new("unmetered", Phase::None, usize::MAX))
}

impl Account {
    /// A root account of `phase` with this limit (test hooks: `set_test_limit`, `set_test_refusal`, `capture`).
    pub fn new(name: &'static str, phase: Phase, limit: usize) -> Arc<Account> {
        let a = Arc::new(Account::make(name, phase, test_limit(name).unwrap_or(limit), None));
        hooked(&a);
        a
    }

    /// A sublimit inside this account, of its phase: its admissions are admissions of this account too, all or
    /// nothing.
    pub fn sub(self: &Arc<Self>, name: &'static str, limit: usize) -> Arc<Account> {
        self.sub_as(name, self.phase, limit)
    }

    /// A sublimit inside this account with a phase of its own: its bytes are inside this account's limit, and count
    /// for `phase` (`reserved_in`), not for the phase of this account.
    pub fn sub_as(self: &Arc<Self>, name: &'static str, phase: Phase, limit: usize) -> Arc<Account> {
        let a = Arc::new(Account::make(name, phase, test_limit(name).unwrap_or(limit), Some(self.clone())));
        hooked(&a);
        a
    }

    fn make(name: &'static str, phase: Phase, limit: usize, parent: Option<Arc<Account>>) -> Account {
        Account {
            name,
            phase,
            limit,
            parent,
            reserved: AtomicUsize::new(0),
            high: AtomicUsize::new(0),
            granted: AtomicU64::new(0),
            refused: [const { AtomicU64::new(0) }; WHYS],
            late: AtomicU64::new(0),
            forced: AtomicU64::new(0),
            notes: [const { AtomicU64::new(0) }; NOTES],
            refuse_at: AtomicU64::new(0),
            refuse_count: AtomicU64::new(0),
            asked: AtomicU64::new(0),
        }
    }

    /// A lease of `bytes`, or nothing at all.
    pub fn lease(self: &Arc<Self>, bytes: usize, why: Why) -> Result<Lease, Refused> {
        self.admit(bytes, why, self.phase)?;
        Ok(Lease { account: self.clone(), bytes })
    }

    /// A lease of 0 bytes (it grows later).
    pub fn empty(self: &Arc<Self>) -> Lease {
        Lease { account: self.clone(), bytes: 0 }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn reserved(&self) -> usize {
        self.reserved.load(Acquire)
    }
    /// The most this account held at once since it was made (or since `reset_high`).
    pub fn high(&self) -> usize {
        self.high.load(Relaxed)
    }
    pub fn reset_high(&self) {
        self.high.store(self.reserved(), Relaxed);
    }
    /// The bytes it could admit now: its own room, and the room of every account above it.
    pub fn room(&self) -> usize {
        let own = self.limit.saturating_sub(self.reserved());
        self.parent.as_ref().map_or(own, |p| own.min(p.room()))
    }
    /// Admissions granted, refusals by `Why`, charges after an allocation.
    pub fn granted(&self) -> u64 {
        self.granted.load(Relaxed)
    }
    pub fn refusals(&self) -> [u64; WHYS] {
        std::array::from_fn(|i| self.refused[i].load(Relaxed))
    }
    pub fn late(&self) -> u64 {
        self.late.load(Relaxed)
    }
    pub fn forced(&self) -> u64 {
        self.forced.load(Relaxed)
    }
    /// Adds `n` to the owner's count `i` (`plan::budget::COUNT_NAMES` for a writer's account W).
    pub fn note(&self, i: usize, n: u64) {
        self.notes[i].fetch_add(n, Relaxed);
    }
    /// Raises the owner's note `i` to `v` when it is higher (a highest value, not a count).
    pub fn note_max(&self, i: usize, v: u64) {
        self.notes[i].fetch_max(v, Relaxed);
    }
    pub fn notes(&self) -> [u64; NOTES] {
        std::array::from_fn(|i| self.notes[i].load(Relaxed))
    }
    /// Test hook: refuse `count` admissions in a row from the `at`-th from now on (1: the next one); `count` 0: every
    /// one from there on. `at` 0: refuse nothing. (Up to four in a row refuse a growth of a `BVec` or a `BString` and
    /// each smaller step of it: `grow_by_steps`.)
    pub fn refuse_from_now(&self, at: u64, count: u64) {
        self.asked.store(0, Relaxed);
        self.refuse_count.store(count, Relaxed);
        self.refuse_at.store(at, Relaxed);
    }

    /// Takes `bytes` here and in every account above, or nowhere. The high water of each level moves only when all
    /// levels admitted. `phase`: of the account the lease is on (the bytes count for it once, at the root).
    fn admit(&self, bytes: usize, why: Why, phase: Phase) -> Result<(), Refused> {
        if bytes == 0 {
            return Ok(());
        }
        let at = self.refuse_at.load(Relaxed);
        if at > 0 {
            let n = self.asked.fetch_add(1, Relaxed) + 1;
            let count = self.refuse_count.load(Relaxed);
            if n >= at && (count == 0 || n < at + count) {
                return Err(self.refuse(bytes, why));
            }
        }
        let mut cur = self.reserved.load(Relaxed);
        let next = loop {
            let next = match cur.checked_add(bytes) {
                Some(n) if n <= self.limit => n,
                _ => return Err(self.refuse(bytes, why)),
            };
            match self.reserved.compare_exchange_weak(cur, next, AcqRel, Relaxed) {
                Ok(_) => break next,
                Err(x) => cur = x,
            }
        };
        match &self.parent {
            Some(p) => {
                if let Err(e) = p.admit(bytes, why, phase) {
                    self.take_back(bytes);
                    self.refused[why as usize].fetch_add(1, Relaxed);
                    return Err(e);
                }
            }
            None => {
                RESERVED[phase as usize].fetch_add(bytes, AcqRel);
            }
        }
        self.high.fetch_max(next, Relaxed);
        self.granted.fetch_add(1, Relaxed);
        Ok(())
    }

    fn refuse(&self, bytes: usize, why: Why) -> Refused {
        self.refused[why as usize].fetch_add(1, Relaxed);
        Refused { account: self.name, why, asked: bytes, room: self.limit.saturating_sub(self.reserved()) }
    }

    /// Takes back bytes admitted here only (a refusal above): no level but this one had them.
    fn take_back(&self, bytes: usize) {
        let before = self.reserved.fetch_sub(bytes, AcqRel);
        assert!(before >= bytes, "account {}: gave back {bytes} bytes of {before}", self.name);
    }

    /// Gives back bytes of a lease of an account of `phase`, here and in every account above.
    fn give_back(&self, bytes: usize, phase: Phase) {
        if bytes == 0 {
            return;
        }
        self.take_back(bytes);
        match &self.parent {
            Some(p) => p.give_back(bytes, phase),
            None => {
                let before = RESERVED[phase as usize].fetch_sub(bytes, AcqRel);
                assert!(before >= bytes, "phase {phase:?}: gave back {bytes} bytes of {before}");
            }
        }
    }

    /// A charge that cannot be refused (see `Lease::late`).
    fn force(&self, bytes: usize, phase: Phase) {
        let next = self.reserved.fetch_add(bytes, AcqRel) + bytes;
        self.high.fetch_max(next, Relaxed);
        match &self.parent {
            Some(p) => p.force(bytes, phase),
            None => {
                RESERVED[phase as usize].fetch_add(bytes, AcqRel);
            }
        }
    }
}

/// Bytes of one account, given back when the lease drops. A lease is not `Clone`: the bytes are held once.
pub struct Lease {
    account: Arc<Account>,
    bytes: usize,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lease({} of {})", self.bytes, self.account.name)
    }
}

impl Lease {
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn account(&self) -> &Arc<Account> {
        &self.account
    }
    /// `extra` bytes more, all or nothing.
    pub fn grow(&mut self, extra: usize, why: Why) -> Result<(), Refused> {
        let total = self.bytes.checked_add(extra).ok_or(Refused { account: self.account.name, why, asked: extra, room: 0 })?;
        self.account.admit(extra, why, self.account.phase)?;
        self.bytes = total;
        Ok(())
    }
    /// Gives `less` bytes back. Panics when the lease does not hold them.
    pub fn shrink(&mut self, less: usize) {
        assert!(less <= self.bytes, "a lease of {} bytes of {} cannot give back {less}", self.bytes, self.account.name);
        self.account.give_back(less, self.account.phase);
        self.bytes -= less;
    }
    /// Exactly `to` bytes: more (all or nothing) or fewer.
    pub fn set(&mut self, to: usize, why: Why) -> Result<(), Refused> {
        match to.cmp(&self.bytes) {
            std::cmp::Ordering::Greater => self.grow(to - self.bytes, why),
            std::cmp::Ordering::Less => {
                self.shrink(self.bytes - to);
                Ok(())
            }
            std::cmp::Ordering::Equal => Ok(()),
        }
    }
    /// `bytes` of this lease in a lease of their own (the same account: no admission).
    pub fn split(&mut self, bytes: usize) -> Lease {
        assert!(bytes <= self.bytes, "a lease of {} bytes cannot split off {bytes}", self.bytes);
        self.bytes -= bytes;
        Lease { account: self.account.clone(), bytes }
    }
    /// The bytes of `other` (of the same account) join this lease.
    pub fn join(&mut self, mut other: Lease) {
        assert!(Arc::ptr_eq(&self.account, &other.account), "two leases of two accounts ({}, {})", self.account.name, other.account.name);
        self.bytes += std::mem::take(&mut other.bytes);
    }
    /// The handoff: the same bytes, held by the PARENT of this lease's account alone. The sublimit gets them back;
    /// the parent, and every account above it, held them already and keeps them: nothing is asked, so nothing can be
    /// refused, and no moment has the bytes free or counted twice. No high water moves. The bytes count for the
    /// phase of the parent from now on (added there before they are taken from the old phase: `reserved_in` of
    /// neither is ever short of the blocks it pays for). A lease of an account with no parent: itself.
    pub fn leave_sub(mut self) -> Lease {
        let Some(parent) = self.account.parent.clone() else { return self };
        let bytes = std::mem::take(&mut self.bytes); // this lease drops with 0 bytes: it gives nothing back
        if bytes > 0 {
            if parent.phase != self.account.phase {
                RESERVED[parent.phase as usize].fetch_add(bytes, AcqRel);
                let before = RESERVED[self.account.phase as usize].fetch_sub(bytes, AcqRel);
                assert!(before >= bytes, "phase {:?}: handed over {bytes} bytes of {before}", self.account.phase);
            }
            self.account.take_back(bytes);
        }
        Lease { account: parent, bytes }
    }
    /// A charge AFTER an allocation that was larger than its reservation (a buffer whose capacity came out larger
    /// than asked for). It is never refused, and it is counted (`Account::late`): a correct build has none.
    pub fn late(&mut self, extra: usize) {
        if extra > 0 {
            self.account.late.fetch_add(1, Relaxed);
            self.account.force(extra, self.account.phase);
            self.bytes += extra;
        }
    }
}

impl Lease {
    /// A charge BEFORE an allocation that must not fail and is rare, past the limit when there is no room: counted
    /// (`Account::forced`).
    pub fn force(&mut self, extra: usize) {
        if extra > 0 {
            self.account.forced.fetch_add(1, Relaxed);
            self.account.force(extra, self.account.phase);
            self.bytes += extra;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.account.give_back(self.bytes, self.account.phase);
        }
    }
}

/// A value and the lease that pays for it: they move together, and the value is freed before its bytes are given
/// back (fields drop in their order).
pub struct Budgeted<T> {
    value: T,
    lease: Lease,
}

impl<T> Budgeted<T> {
    pub fn new(value: T, lease: Lease) -> Budgeted<T> {
        Budgeted { value, lease }
    }
    pub fn lease(&self) -> &Lease {
        &self.lease
    }
    pub fn lease_mut(&mut self) -> &mut Lease {
        &mut self.lease
    }
    /// Both parts: the caller keeps them together.
    pub fn into_parts(self) -> (T, Lease) {
        (self.value, self.lease)
    }
}

impl<T> std::ops::Deref for Budgeted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> std::ops::DerefMut for Budgeted<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

/// The bytes the allocator takes for a block of `bytes`, an upper bound: macOS's classes (tiny blocks in quanta of
/// 16 bytes up to 1,008, small ones in quanta of 512 up to 128 KiB, large ones in pages of 16 KiB) and 16 bytes
/// more for a tiny block (a header of glibc's malloc). 0 for no block.
pub const fn block(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else if bytes <= 1008 {
        round(bytes, 16).saturating_add(16)
    } else if bytes <= 128 << 10 {
        round(bytes, 512)
    } else {
        round(bytes, 16 << 10)
    }
}

const fn round(n: usize, q: usize) -> usize {
    match n.checked_add(q - 1) {
        Some(x) => x / q * q,
        None => usize::MAX,
    }
}

/// The bytes of a buffer with room for `cap` items of `T`, as a block. `usize::MAX` when it cannot exist.
pub fn vec_bytes<T>(cap: usize) -> usize {
    match cap.checked_mul(size_of::<T>()) {
        Some(n) => block(n),
        None => usize::MAX,
    }
}

/// The heap bytes of a hash table (std's `HashMap`, hashbrown's `HashTable`) made with room for `cap` items of `item`
/// bytes, an upper bound: its buckets, a control byte a bucket and a group more, and the alignment. The buckets, as
/// hashbrown makes them (`capacity_to_buckets`): 4 for up to 3 items, 8 for up to 7, 16 for up to 14, else the power
/// of two at or above 8/7 of them; for items under 4 bytes at least 16 (hashbrown makes no smaller table of them
/// when a group is 16 bytes). 0 for no room: no allocation. The ONE count of a table (D351): the projection of a
/// load (`load.rs`, `plan::hour_bytes`) and the charge of a map (`map_bytes`, this count in the allocator's
/// classes) both come from it. (Until the gate 6 integration every table under 15 items counted as 16 buckets: W
/// counted 7,552 bytes for the tables of a trace of one small span that held 3,264: the review of gate 6 steps 1
/// and 2, M3.)
pub fn table_bytes(cap: usize, item: usize) -> usize {
    if cap == 0 {
        return 0;
    }
    let Some(eighths) = cap.checked_mul(8) else { return usize::MAX };
    let buckets = match cap {
        _ if item < 4 && cap < 15 => 16,
        ..4 => 4,
        4..8 => 8,
        8..15 => 16,
        _ => (eighths / 7).next_power_of_two(),
    };
    buckets.checked_mul(item + 1).and_then(|n| n.checked_add(32)).unwrap_or(usize::MAX)
}

/// The bytes of a map made with room for `cap` pairs, as a block.
pub fn map_bytes<K, V>(cap: usize) -> usize {
    block(table_bytes(cap, size_of::<(K, V)>()))
}

/// The bytes of a `BTable` made with room for `cap` items, as a block.
pub fn index_bytes<T>(cap: usize) -> usize {
    block(table_bytes(cap, size_of::<T>()))
}

/// The capacity a buffer grows to: twice what it had (at least 4), or what is asked for when that is more.
fn grown(cap: usize, need: usize) -> usize {
    need.max(cap.saturating_mul(2)).max(4)
}

/// The room a table grows to: twice what was asked for it before (at least 3: the smallest table, 4 buckets), or
/// what is needed when that is more. From 3 the next are 6 (8 buckets), 12 (16 buckets), 24 (32 buckets): each
/// table that hashbrown makes, none skipped.
fn grown_table(made: usize, need: usize) -> usize {
    need.max(made.saturating_mul(2)).max(3)
}

/// Charges the growth of a buffer of capacity `cap` to room for `need` items: the first of these capacities that
/// the lease admits, largest first: `grown` (twice), then 1 1/2, 1 1/4 and 1 1/8 of `cap`, each at least `need` (a
/// value equal to the one before is not asked again). Returns the capacity charged (`bytes` of it); refused (nothing
/// charged) when none is admitted. Never exactly `need` when that is less than 1 1/8 of `cap` (and `cap` is 8 or
/// more): a buffer near its limit is refused, not made again (and copied whole) for each item (the review of gate 6
/// steps 1 and 2: a text of 2.07 MB with 345,000 words asked for 77,907 blocks of 1 MiB or more). So each growth
/// adds at least an eighth, and the bytes all growths copy are at most 8 times the last capacity.
fn grow_by_steps(lease: &mut Lease, cap: usize, need: usize, bytes: impl Fn(usize) -> usize, why: Why) -> Result<usize, Refused> {
    let steps = [grown(cap, need), cap.saturating_add(cap / 2), cap.saturating_add(cap / 4), cap.saturating_add(cap / 8)];
    let mut refused = None;
    let mut last = 0;
    for c in steps.map(|c| c.max(need)) {
        if c == last {
            continue;
        }
        last = c;
        match lease.grow(bytes(c), why) {
            Ok(()) => return Ok(c),
            Err(e) => refused = Some(e),
        }
    }
    Err(refused.expect("the first step is always asked"))
}

/// A `Vec` that pays for itself. Reads through `Deref`; every change that can grow it is a method here.
pub struct BVec<T> {
    vec: Vec<T>,
    lease: Lease,
}

impl<T> BVec<T> {
    pub fn new(account: &Arc<Account>) -> BVec<T> {
        BVec { vec: Vec::new(), lease: account.empty() }
    }
    /// Room for exactly `cap` items, charged first.
    pub fn with_room(account: &Arc<Account>, cap: usize, why: Why) -> Result<BVec<T>, Refused> {
        let mut lease = account.lease(vec_bytes::<T>(cap), why)?;
        let vec = Vec::with_capacity(cap);
        lease.late(vec_bytes::<T>(vec.capacity()).saturating_sub(lease.bytes()));
        Ok(BVec { vec, lease })
    }
    /// Room for exactly `cap` items, paid by `lease`: exactly `vec_bytes(cap)` bytes, reserved before (as
    /// `BMap::with_room_paid`).
    pub fn with_room_paid(cap: usize, mut lease: Lease) -> BVec<T> {
        assert_eq!(lease.bytes(), vec_bytes::<T>(cap), "a list with room for {cap} items, paid before");
        let vec = Vec::with_capacity(cap);
        lease.late(vec_bytes::<T>(vec.capacity()).saturating_sub(lease.bytes()));
        BVec { vec, lease }
    }
    /// Room for `more` items more: when the capacity is short, a new buffer (the largest step that the account
    /// admits: `grow_by_steps`) is charged while the old one exists, made, filled, and the old one freed and its
    /// charge given back. A refusal changes nothing.
    pub fn room(&mut self, more: usize, why: Why) -> Result<(), Refused> {
        let need = self.vec.len().checked_add(more).ok_or(Refused { account: self.lease.account.name, why, asked: usize::MAX, room: 0 })?;
        if need <= self.vec.capacity() {
            return Ok(());
        }
        let old = vec_bytes::<T>(self.vec.capacity());
        let cap = grow_by_steps(&mut self.lease, self.vec.capacity(), need, vec_bytes::<T>, why)?;
        let mut new = Vec::with_capacity(cap);
        self.lease.late(vec_bytes::<T>(new.capacity()).saturating_sub(vec_bytes::<T>(cap)));
        new.append(&mut self.vec);
        self.vec = new; // the old buffer is freed here
        self.lease.shrink(old);
        Ok(())
    }
    /// Pushes into room made before (`room`). Panics with no room: a growth that is not charged is a bug.
    pub fn push(&mut self, x: T) {
        assert!(self.vec.len() < self.vec.capacity(), "BVec::push with no room (call room first)");
        self.vec.push(x);
    }
    /// Empties it and keeps its room (and its charge).
    pub fn clear(&mut self) {
        self.vec.clear();
    }
    /// Frees it and gives its charge back.
    pub fn free(&mut self) {
        self.vec = Vec::new();
        self.lease.shrink(self.lease.bytes());
    }
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.vec
    }
    /// Keeps the items that `keep` says, in place.
    pub fn retain(&mut self, keep: impl FnMut(&T) -> bool) {
        self.vec.retain(keep);
    }
    /// The bytes it holds (its lease).
    pub fn bytes(&self) -> usize {
        self.lease.bytes()
    }
}

impl<T> std::ops::Deref for BVec<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.vec
    }
}

/// A `String` that pays for itself.
pub struct BString {
    s: String,
    lease: Lease,
}

impl BString {
    pub fn new(account: &Arc<Account>) -> BString {
        BString { s: String::new(), lease: account.empty() }
    }
    /// Room for `more` bytes more (as `BVec::room`).
    pub fn room(&mut self, more: usize, why: Why) -> Result<(), Refused> {
        let need = self.s.len().checked_add(more).ok_or(Refused { account: self.lease.account.name, why, asked: usize::MAX, room: 0 })?;
        if need <= self.s.capacity() {
            return Ok(());
        }
        let old = block(self.s.capacity());
        let cap = grow_by_steps(&mut self.lease, self.s.capacity(), need, block, why)?;
        let mut new = String::with_capacity(cap);
        self.lease.late(block(new.capacity()).saturating_sub(block(cap)));
        new.push_str(&self.s);
        self.s = new;
        self.lease.shrink(old);
        Ok(())
    }
    /// Pushes into room made before. Panics with no room.
    pub fn push_str(&mut self, x: &str) {
        assert!(self.s.len() + x.len() <= self.s.capacity(), "BString::push_str with no room (call room first)");
        self.s.push_str(x);
    }
    pub fn clear(&mut self) {
        self.s.clear();
    }
    pub fn free(&mut self) {
        self.s = String::new();
        self.lease.shrink(self.lease.bytes());
    }
    pub fn bytes(&self) -> usize {
        self.lease.bytes()
    }
}

impl std::ops::Deref for BString {
    type Target = String;
    fn deref(&self) -> &String {
        &self.s
    }
}

/// The hash of a key that needs no keyed hash: a number that this store gives out itself (a piece number, an hour), or a
/// number that is a keyed hash already (`cut::PieceId`, a key of `cut::Starts`). No client chooses it, so nobody can
/// make many keys fall together. (std's keyed SipHash for a number took more work than the look into the map.)
#[derive(Clone, Copy, Default)]
pub struct NumberHasher(u64);

pub type Numbers = std::hash::BuildHasherDefault<NumberHasher>;

impl std::hash::Hasher for NumberHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(*b as u64);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }
    /// The map takes its place from the low bits and a mark from the top 7: the product moves every bit of the number
    /// up, the shift brings the top ones down again.
    fn write_u64(&mut self, n: u64) {
        let x = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = x ^ (x >> 32);
    }
    fn write_i64(&mut self, n: i64) {
        self.write_u64(n as u64);
    }
    fn write_u128(&mut self, n: u128) {
        self.write_u64(n as u64 ^ (n >> 64) as u64);
    }
}

/// A `HashMap` that pays for itself. Reads through `Deref`. A new key needs room (`room`, or `insert` grows it, which
/// can be refused). Removals leave tombstones, and the room (`HashMap::capacity` minus `len`: hashbrown counts its
/// growth left, which tombstones use up) says when a new key would make the map grow; then it is made again,
/// charged before.
pub struct BMap<K, V, S = RandomState> {
    map: HashMap<K, V, S>,
    /// The capacity it was made with: its bytes (`map_bytes`) come from it, not from `capacity()`, which tombstones
    /// lower.
    made: usize,
    lease: Lease,
}

impl<K: Eq + Hash, V, S: BuildHasher + Clone + Default> BMap<K, V, S> {
    pub fn new(account: &Arc<Account>) -> BMap<K, V, S> {
        BMap { map: HashMap::with_hasher(S::default()), made: 0, lease: account.empty() }
    }
    /// Room for exactly `cap` keys (`HashMap::with_capacity`), charged first.
    pub fn with_room(account: &Arc<Account>, cap: usize, why: Why) -> Result<BMap<K, V, S>, Refused> {
        let mut m = BMap::new(account);
        if cap > 0 {
            m.lease.grow(map_bytes::<K, V>(cap), why)?;
            m.remake(cap);
        }
        Ok(m)
    }

    /// Room for exactly `cap` keys, paid by `lease`: exactly `map_bytes(cap)` bytes, reserved before (the tables of a
    /// load: their bytes were counted, reserved and handed over to this account before a map is made).
    pub fn with_room_paid(cap: usize, lease: Lease) -> BMap<K, V, S> {
        assert_eq!(lease.bytes(), map_bytes::<K, V>(cap), "a map with room for {cap} keys, paid before");
        let mut m = BMap { map: HashMap::with_hasher(S::default()), made: 0, lease };
        if cap > 0 {
            m.remake(cap);
        }
        m
    }

    /// The map made again with room for `cap` keys, whose bytes the lease holds already (with the old map's): the
    /// items are moved, the old table freed and its charge given back.
    fn remake(&mut self, cap: usize) {
        let mut new = HashMap::with_capacity_and_hasher(cap, self.map.hasher().clone());
        self.lease.late(map_bytes::<K, V>(new.capacity()).saturating_sub(map_bytes::<K, V>(cap)));
        for (k, v) in self.map.drain() {
            new.insert(k, v);
        }
        self.map = new; // the old table is freed here
        self.lease.shrink(map_bytes::<K, V>(self.made));
        self.made = cap;
    }
    /// Room for `more` new keys: when the map's growth left is short, it is made again (with twice the room when
    /// more than half of it would be used, else with the same room: that clears the tombstones), charged while the
    /// old one exists; when twice is refused, with exactly what is needed. A refusal changes nothing.
    pub fn room(&mut self, more: usize, why: Why) -> Result<(), Refused> {
        if self.map.capacity() - self.map.len() >= more {
            return Ok(());
        }
        let need = self.map.len().checked_add(more).ok_or(Refused { account: self.lease.account.name, why, asked: usize::MAX, room: 0 })?;
        let mut cap = if need <= self.made / 2 { self.made } else { grown_table(self.made, need) };
        if let Err(e) = self.lease.grow(map_bytes::<K, V>(cap), why) {
            if cap == need {
                return Err(e);
            }
            cap = need;
            self.lease.grow(map_bytes::<K, V>(cap), why)?;
        }
        self.remake(cap);
        Ok(())
    }
    /// Inserts; a new key with no room makes room first (refused: nothing changes). A key the full map has already
    /// gets its new value in place: std's `HashMap::insert` (and `entry`) makes room for one more item BEFORE it
    /// looks for the key, so a full map would double with no charge.
    pub fn insert(&mut self, k: K, v: V, why: Why) -> Result<Option<V>, Refused> {
        if self.map.capacity() == self.map.len() {
            if let Some(old) = self.map.get_mut(&k) {
                return Ok(Some(std::mem::replace(old, v)));
            }
            self.room(1, why)?;
        }
        Ok(self.map.insert(k, v))
    }
    /// Inserts a new key that must not be refused: charged as any growth when the account has room, else past its
    /// limit (counted as `forced`). Only for a change that must not fail and is rare (`Tables::make_plain` of an hour
    /// with no entry yet). A key the full map has already gets its new value in place (as `insert`).
    pub fn insert_forced(&mut self, k: K, v: V) -> Option<V> {
        if self.map.capacity() == self.map.len() {
            if let Some(old) = self.map.get_mut(&k) {
                return Some(std::mem::replace(old, v));
            }
            let cap = grown_table(self.made, self.map.len() + 1);
            if self.lease.grow(map_bytes::<K, V>(cap), Why::Hours).is_err() {
                self.lease.force(map_bytes::<K, V>(cap));
            }
            self.remake(cap);
        }
        self.map.insert(k, v)
    }
    pub fn remove(&mut self, k: &K) -> Option<V> {
        self.map.remove(k)
    }
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.map.get_mut(k)
    }
    pub fn values_mut(&mut self) -> std::collections::hash_map::ValuesMut<'_, K, V> {
        self.map.values_mut()
    }
    /// Empties it and keeps its room (and its charge).
    pub fn clear(&mut self) {
        self.map.clear();
    }
    /// Frees it and gives its charge back.
    pub fn free(&mut self) {
        self.map = HashMap::with_hasher(self.map.hasher().clone());
        self.lease.shrink(self.lease.bytes());
        self.made = 0;
    }
    /// The bytes it holds (its lease).
    pub fn bytes(&self) -> usize {
        self.lease.bytes()
    }
    /// The capacity it was made with.
    pub fn made(&self) -> usize {
        self.made
    }
    pub fn lease_mut(&mut self) -> &mut Lease {
        &mut self.lease
    }
    pub fn account(&self) -> &Arc<Account> {
        &self.lease.account
    }
}

impl<K, V, S> std::ops::Deref for BMap<K, V, S> {
    type Target = HashMap<K, V, S>;
    fn deref(&self) -> &HashMap<K, V, S> {
        &self.map
    }
}

impl<K: std::fmt::Debug, V: std::fmt::Debug, S> std::fmt::Debug for BMap<K, V, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.map.fmt(f)
    }
}

/// A hashbrown `HashTable` that pays for itself; the caller hashes (`room` takes the hash of an item for the copy).
pub struct BTable<T> {
    table: hashbrown::HashTable<T>,
    made: usize,
    lease: Lease,
}

impl<T> BTable<T> {
    pub fn new(account: &Arc<Account>) -> BTable<T> {
        BTable { table: hashbrown::HashTable::new(), made: 0, lease: account.empty() }
    }
    /// Room for exactly `cap` items, paid by `lease`: exactly `index_bytes(cap)` bytes, reserved before (as
    /// `BMap::with_room_paid`).
    pub fn with_room_paid(cap: usize, mut lease: Lease) -> BTable<T> {
        assert_eq!(lease.bytes(), index_bytes::<T>(cap), "a table with room for {cap} items, paid before");
        let table = hashbrown::HashTable::with_capacity(cap);
        lease.late(index_bytes::<T>(table.capacity()).saturating_sub(lease.bytes()));
        BTable { table, made: cap, lease }
    }
    /// Room for `more` new items (as `BMap::room`: with the same room again when half of it would do, which clears the
    /// tombstones of `remove`).
    pub fn room(&mut self, more: usize, why: Why, hash: impl Fn(&T) -> u64) -> Result<(), Refused> {
        if self.table.capacity() - self.table.len() >= more {
            return Ok(());
        }
        let need = self.table.len().checked_add(more).ok_or(Refused { account: self.lease.account.name, why, asked: usize::MAX, room: 0 })?;
        let mut cap = if need <= self.made / 2 { self.made } else { grown_table(self.made, need) };
        if let Err(e) = self.lease.grow(index_bytes::<T>(cap), why) {
            if cap == need {
                return Err(e);
            }
            cap = need;
            self.lease.grow(index_bytes::<T>(cap), why)?;
        }
        let mut new = hashbrown::HashTable::with_capacity(cap);
        self.lease.late(index_bytes::<T>(new.capacity()).saturating_sub(index_bytes::<T>(cap)));
        for x in self.table.drain() {
            let h = hash(&x);
            new.insert_unique(h, x, |_| unreachable!("the new table has room for every item"));
        }
        self.table = new;
        self.lease.shrink(index_bytes::<T>(self.made));
        self.made = cap;
        Ok(())
    }
    pub fn find(&self, hash: u64, eq: impl FnMut(&T) -> bool) -> Option<&T> {
        self.table.find(hash, eq)
    }
    pub fn find_mut(&mut self, hash: u64, eq: impl FnMut(&T) -> bool) -> Option<&mut T> {
        self.table.find_mut(hash, eq)
    }
    /// Inserts into room made before. Panics with no room.
    pub fn insert(&mut self, hash: u64, x: T) {
        assert!(self.table.capacity() > self.table.len(), "BTable::insert with no room (call room first)");
        self.table.insert_unique(hash, x, |_| unreachable!("room was made"));
    }
    pub fn remove(&mut self, hash: u64, eq: impl FnMut(&T) -> bool) -> Option<T> {
        self.table.find_entry(hash, eq).ok().map(|e| e.remove().0)
    }
    pub fn len(&self) -> usize {
        self.table.len()
    }
    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }
    /// Empties it and keeps its room (and its charge).
    pub fn clear(&mut self) {
        self.table.clear();
    }
    pub fn free(&mut self) {
        self.table = hashbrown::HashTable::new();
        self.lease.shrink(self.lease.bytes());
        self.made = 0;
    }
    /// The capacity it was made with.
    pub fn made(&self) -> usize {
        self.made
    }
    pub fn bytes(&self) -> usize {
        self.lease.bytes()
    }
}

// Test hooks: a limit for an account by its name, a refusal for it, and the accounts made on this thread. Read when
// an account is made (a store makes its accounts in `open`, on the thread that opens it). Their lists are changed in
// no phase: a test may set a hook inside a phase that its allocator counts, and a list lives until its thread exits,
// so a block of it made there was bytes of that phase that no account reserved (gate6_alloc with two test threads
// failed 2 of 30 runs by 128 bytes, the first block of `REFUSALS`).
thread_local! {
    static LIMITS: RefCell<Vec<(&'static str, usize)>> = const { RefCell::new(Vec::new()) };
    static REFUSALS: RefCell<Vec<(&'static str, u64, u64)>> = const { RefCell::new(Vec::new()) };
    static CAPTURE: RefCell<Option<Vec<Arc<Account>>>> = const { RefCell::new(None) };
}

/// Test hook: accounts named `name` made on this thread from now on get this limit (None: their own).
pub fn set_test_limit(name: &'static str, limit: Option<usize>) {
    let _none = enter(Phase::None);
    LIMITS.with_borrow_mut(|l| {
        l.retain(|(n, _)| *n != name);
        l.extend(limit.map(|b| (name, b)));
    });
}

/// Test hook: accounts named `name` made on this thread from now on refuse `count` admissions in a row from their
/// admission number `at` (`count` 0: every one from there on; `Account::refuse_from_now`). None: no refusal.
pub fn set_test_refusal(name: &'static str, refusal: Option<(u64, u64)>) {
    let _none = enter(Phase::None);
    REFUSALS.with_borrow_mut(|l| {
        l.retain(|(n, ..)| *n != name);
        l.extend(refusal.map(|(at, count)| (name, at, count)));
    });
}

/// Test hook: keep (true) the accounts made on this thread from now on, for `captured`; false: stop and forget.
pub fn capture(on: bool) {
    let _none = enter(Phase::None);
    CAPTURE.with_borrow_mut(|c| *c = on.then(Vec::new));
}

/// The accounts made on this thread since `capture(true)`, in the order they were made.
pub fn captured() -> Vec<Arc<Account>> {
    CAPTURE.with_borrow(|c| c.clone().unwrap_or_default())
}

fn test_limit(name: &str) -> Option<usize> {
    LIMITS.try_with(|l| l.borrow().iter().find(|(n, _)| *n == name).map(|(_, b)| *b)).ok().flatten()
}

fn hooked(a: &Arc<Account>) {
    if let Ok(Some((_, at, count))) = REFUSALS.try_with(|l| l.borrow().iter().find(|(n, ..)| *n == a.name).copied()) {
        a.refuse_from_now(at, count);
    }
    let _ = CAPTURE.try_with(|c| {
        if let Some(v) = c.borrow_mut().as_mut() {
            let _none = enter(Phase::None);
            v.push(a.clone());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Items that come and go: a table (and a map) that holds a few at a time stays small.
    #[test]
    fn a_table_of_things_that_come_and_go_stays_small() {
        let account = Account::new("t", Phase::Test, usize::MAX);
        let (mut t, mut m) = (BTable::<u32>::new(&account), BMap::<u32, u32>::new(&account));
        let hash = |x: &u32| (*x as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut most = [0; 2];
        for i in 0..100_000u32 {
            t.room(1, Why::Test, hash).unwrap();
            t.insert(hash(&i), i);
            m.insert(i, i, Why::Test).unwrap();
            if i >= 4 {
                assert_eq!((t.remove(hash(&(i - 4)), |x| *x == i - 4), m.remove(&(i - 4))), (Some(i - 4), Some(i - 4)));
            }
            most = [most[0].max(t.made()), most[1].max(m.bytes())];
        }
        assert!(t.len() == 4 && most[0] <= 24 && most[1] <= 24 * 32, "4 of 100,000 items are there: {most:?}");
    }

    #[test]
    fn a_refusal_above_leaves_nothing_below() {
        let w = Account::new("w", Phase::Test, 95);
        let words = w.sub("words", 60);
        let a = words.lease(50, Why::Test).unwrap();
        let b = w.lease(40, Why::Test).unwrap();
        // 20 more do not fit the sublimit (70 > 60); 10 fit it (60) but not W (100 > 95).
        assert_eq!(words.lease(20, Why::Test).unwrap_err().account, "words");
        assert_eq!(words.lease(10, Why::Test).unwrap_err().account, "w");
        assert_eq!((words.reserved(), w.reserved()), (50, 90), "a refusal keeps no part of the bytes at any level");
        assert_eq!((words.high(), w.high()), (50, 90), "a refused admission moves no high water");
        drop((a, b));
        assert_eq!((words.reserved(), w.reserved()), (0, 0));
    }

    /// Gate 6 integration (D347): the bytes of a published load leave the reload sublimit for W itself. W holds
    /// them already, so the move asks nothing: with W full, and with every admission of both accounts refused, it
    /// still goes (failing first: the same test with `move_to`, which asked W again, was refused for 60 bytes with
    /// room 0). No high water moves. (The phases of the two accounts: `tests/gate6_alloc.rs`, with its allocator.)
    #[test]
    fn the_handoff_of_a_load_cannot_be_refused() {
        let w = Account::new("w", Phase::Test, 100);
        let reload = w.sub_as("reload", Phase::Test2, 60);
        let other = w.lease(40, Why::Test).unwrap();
        let load = reload.lease(60, Why::Test).unwrap();
        assert_eq!((reload.reserved(), w.reserved(), w.room()), (60, 100, 0), "W is full, with the load's bytes in it");
        w.refuse_from_now(1, 0);
        reload.refuse_from_now(1, 0);
        let held = load.leave_sub();
        assert_eq!((held.bytes(), reload.reserved(), w.reserved()), (60, 0, 100), "the sublimit has them back, W keeps them");
        assert!(Arc::ptr_eq(held.account(), &w));
        assert_eq!((w.high(), reload.high(), w.granted(), reload.granted()), (100, 60, 2, 1), "no admission, no high water");
        assert_eq!(w.refusals().iter().sum::<u64>() + reload.refusals().iter().sum::<u64>(), 0, "nothing was asked");
        // A lease of a root account is itself.
        let held = held.leave_sub();
        assert_eq!((held.bytes(), w.reserved()), (60, 100));
        drop((held, other));
        assert_eq!((reload.reserved(), w.reserved()), (0, 0));
    }

    #[test]
    fn sizes_are_upper_bounds_of_their_layouts() {
        assert_eq!(block(0), 0);
        assert!(block(1) >= 16 && block(1008) >= 1008 && block(1009) >= 1009 && block(200_000) >= 200_000);
        assert_eq!(vec_bytes::<u64>(usize::MAX), usize::MAX);
        assert_eq!(table_bytes(usize::MAX, 8), usize::MAX);
    }
}
