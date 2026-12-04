//! The cache of whole logical ranges of packed files (disk step T, part 1; decisions D-T-1 to D-T-12 in
//! `docs/disk/t-decisions.md`, the design in section 5 of `magpie-disk-steps-design.md`).
//!
//! Why: Tantivy reads a `.fast` column or a `.term` dictionary as ONE contiguous range and keeps the bytes (an
//! `OwnedBytes`) as long as its reader lives. A block cache alone (stage 2, `packed.rs`) gives such a read a fresh
//! `Vec` put together from many blocks, again at every read: the offline probe measured seconds of copies per query
//! (F82, `results/disk-stage4/report.md` section 4). This cache keeps the whole range, once, and gives every later
//! read of that range, or of a range inside it, a slice of the same memory: no copy, no unpack.
//!
//! The contract (each rule has a test in `crates/core/tests/disk_ranges.rs`):
//!
//! 1. **Key.** A range is found by `(FileId, start, end)`. A `FileId` is made once per opened immutable file
//!    (`FileId::new`, never reused in a process): the opener gives a new one to a file of another store, another
//!    incarnation, another envelope or another S3 object generation, so a name alone never finds bytes (D-T-2).
//! 2. **Containment.** A read inside a range that the cache can find gets a slice of that range's memory (the same
//!    allocation; `hits_inside`). An exact repeat is the same case. A read that only OVERLAPS kept ranges is a miss:
//!    its own new range, charged on its own; the cache never widens a read to join two ranges (D-T-3).
//! 3. **One copy.** The ranges the cache can find form an antichain: none holds another. When a new range holds
//!    older ones, the older ones leave the index (`displaced`); a reader that still holds one keeps it, charged
//!    (rule 5). So two copies of the same bytes exist only while a reader holds the older one (D-T-3).
//! 4. **Charge first.** A miss charges the range's bytes plus `ENTRY_COST` (plus `FILE_COST` for the first range of a
//!    file) to the `Budget` BEFORE it allocates anything; a filler charges its scratch (`Sink::reserve`, `scratch`)
//!    before it allocates it. Nothing grows after the charge: the range is one allocation of its exact length,
//!    written in place (`Sink`), never a `Vec` that grows (D-T-4).
//! 5. **Leases.** A charge is let go only together with the memory it counts. A range that a reader holds (an
//!    `OwnedBytes` of it, or a slice of one, is alive) is never evicted; when its file is closed (`forget`), when a
//!    larger range displaces it, when `clear` or a drop of the cache takes it out of the index, it moves to the
//!    budget's retired list with its charge, and `Budget::sweep` frees memory and charge when the last reader let go
//!    (D-T-5).
//! 6. **Eviction.** Only ranges that no reader holds are evicted, oldest use first: when the bytes the cache can
//!    find are above `keep` after a miss, and when a charge does not fit (D-T-6).
//! 7. **Refusal.** A charge that does not fit after eviction and a sweep is refused: an error of kind `OutOfMemory`
//!    that says what is held. Never empty bytes, never other bytes, never a read with no charge. A read larger than
//!    the whole budget is refused at once, before it evicts anything (D-T-7).
//! 8. **One builder.** Concurrent misses of one range (or of a range inside a range being built) wait for the one
//!    builder. No lock of the cache is held while the filler reads or unpacks. A filler that fails or panics leaves
//!    nothing: its charges go back, waiters try again, no entry says "done" (D-T-8).
//! 9. **Whole or nothing.** A filler must write exactly the range's length, in order; anything else is an error and
//!    the bytes are never shown (D-T-9).
//!
//! What it does NOT count: the `OwnedBytes` handle each read returns (one small `Arc` of the reader, as for every
//! Tantivy read), the allocator's own slack per block, and memory a C library (zstd) takes without asking Rust's
//! allocator: a filler charges a decoder context with `Sink::reserve` by a fixed estimate (D-T-10).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::mem::MaybeUninit;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use tantivy::directory::OwnedBytes;

/// The bytes charged per range besides its own bytes: the header of its `Arc`, its node in the index of its file,
/// its pending entry while it is built, its slot in the retired list. Checked against a counting allocator
/// (`tests/disk_ranges.rs`, `the_cost_of_an_entry_covers_its_bookkeeping`).
pub const ENTRY_COST: usize = 256;
/// The bytes charged for the index of one file (its map entry and empty maps), with the first range of that file.
pub const FILE_COST: usize = 512;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(what: impl fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::OutOfMemory, format!("range cache: {what}"))
}

// ---------------------------------------------------------------------------------------------------------------
// The budget

/// The bytes that the range cache (and every pool that shares it) may hold: charged before an allocation, let go
/// with the memory.
pub struct Budget {
    cap: usize,
    charged: AtomicUsize,
    peak: AtomicUsize,
    refused: AtomicU64,
    /// Ranges no cache can find any more, that a reader may still hold: still charged.
    retired: Mutex<Vec<Retired>>,
}

struct Retired {
    // The order of the fields is the order of the drop: the memory first, then its charge.
    bytes: Arc<[u8]>,
    _charge: Charge,
}

impl fmt::Debug for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Budget({} of {} bytes charged, peak {})", self.charged(), self.cap, self.peak())
    }
}

/// Bytes charged to a budget. Dropped: given back.
pub struct Charge {
    budget: Arc<Budget>,
    n: usize,
}

impl fmt::Debug for Charge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Charge({})", self.n)
    }
}

impl Charge {
    #[allow(dead_code)] // for tests and reports; the lib does not call it
    pub fn bytes(&self) -> usize {
        self.n
    }

    /// Moves `n` of its bytes into a charge of their own.
    fn split(&mut self, n: usize) -> Charge {
        assert!(n <= self.n, "a split of {n} bytes from a charge of {}", self.n);
        self.n -= n;
        Charge { budget: self.budget.clone(), n }
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        if self.n > 0 {
            self.budget.charged.fetch_sub(self.n, Ordering::AcqRel);
        }
    }
}

impl Budget {
    pub fn new(cap: usize) -> Arc<Budget> {
        Arc::new(Budget { cap, charged: AtomicUsize::new(0), peak: AtomicUsize::new(0), refused: AtomicU64::new(0), retired: Mutex::default() })
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Bytes charged now.
    pub fn charged(&self) -> usize {
        self.charged.load(Ordering::Acquire)
    }

    /// The most bytes charged at one time.
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Acquire)
    }

    /// Charges refused.
    pub fn refusals(&self) -> u64 {
        self.refused.load(Ordering::Relaxed)
    }

    /// The counter of the charged bytes, for a counting allocator of a test (it reads it at every allocation).
    #[doc(hidden)]
    #[allow(dead_code)] // for tests and reports; the lib does not call it
    pub fn charged_cell(&self) -> &AtomicUsize {
        &self.charged
    }

    /// Charges `n` bytes when they fit. Never waits, never allocates.
    pub fn try_charge(self: &Arc<Self>, n: usize) -> Option<Charge> {
        let mut cur = self.charged.load(Ordering::Acquire);
        loop {
            let next = cur.checked_add(n).filter(|&x| x <= self.cap)?;
            match self.charged.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    self.peak.fetch_max(next, Ordering::AcqRel);
                    return Some(Charge { budget: self.clone(), n });
                }
                Err(c) => cur = c,
            }
        }
    }

    /// Frees every retired range that no reader holds any more, with its charge. Returns the bytes given back.
    pub fn sweep(&self) -> usize {
        let mut r = lock(&self.retired);
        let before: usize = r.iter().map(|x| x._charge.n).sum();
        r.retain(|x| Arc::strong_count(&x.bytes) > 1);
        before - r.iter().map(|x| x._charge.n).sum::<usize>()
    }

    /// Retired ranges and their charged bytes.
    pub fn retired(&self) -> (usize, usize) {
        let r = lock(&self.retired);
        (r.len(), r.iter().map(|x| x._charge.n).sum())
    }

    /// Takes a range out of every index: freed now when no reader holds it, else kept, charged, until a sweep sees
    /// that the last reader let go.
    fn retire(&self, bytes: Arc<[u8]>, charge: Charge) {
        // Only this cache made clones of `bytes`, and none can be made any more (no index has it): a count of 1 means
        // nobody else holds it, for good.
        if Arc::strong_count(&bytes) > 1 {
            lock(&self.retired).push(Retired { bytes, _charge: charge });
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The filler's side

/// The one allocation of a range being built: the filler writes its bytes in order, from the first to the last.
pub struct Sink<'a> {
    out: &'a mut [MaybeUninit<u8>],
    at: usize,
    start: usize,
    cache: &'a RangeCache,
}

impl Sink<'_> {
    /// The logical offset in the file of the first byte of the range.
    pub fn start(&self) -> usize {
        self.start
    }

    /// The length of the range.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    #[allow(dead_code)] // for tests and reports; the lib does not call it
    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// Bytes written so far.
    #[allow(dead_code)] // for tests and reports; the lib does not call it
    pub fn filled(&self) -> usize {
        self.at
    }

    pub fn remaining(&self) -> usize {
        self.out.len() - self.at
    }

    /// Writes the next bytes of the range.
    pub fn put(&mut self, b: &[u8]) -> io::Result<()> {
        if b.len() > self.remaining() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("range cache: a filler wrote {} bytes past the end of a range of {}", b.len() - self.remaining(), self.len())));
        }
        let dst = &mut self.out[self.at..self.at + b.len()];
        // SAFETY: `MaybeUninit<u8>` has the size and alignment of `u8`; `dst` is `b.len()` bytes long, borrowed
        // mutably from the range (so it cannot overlap `b`, a shared borrow).
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), dst.as_mut_ptr().cast::<u8>(), b.len()) };
        self.at += b.len();
        Ok(())
    }

    /// Gives the next `n` bytes of the range (set to 0 first) to `f`, which writes them in place: a decoder that
    /// unpacks a block straight into the range. They count as written only when `f` returns `Ok`.
    pub fn put_with<T>(&mut self, n: usize, f: impl FnOnce(&mut [u8]) -> io::Result<T>) -> io::Result<T> {
        if n > self.remaining() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("range cache: a filler asked for {n} bytes with {} left", self.remaining())));
        }
        let region = &mut self.out[self.at..self.at + n];
        for x in region.iter_mut() {
            x.write(0);
        }
        // SAFETY: every byte of `region` was set just above; `MaybeUninit<u8>` has the layout of `u8`.
        let init: &mut [u8] = unsafe { &mut *(region as *mut [MaybeUninit<u8>] as *mut [u8]) };
        let t = f(init)?;
        self.at += n;
        Ok(t)
    }

    /// Charges `n` bytes of scratch (an encoded-input window, a decoder's context) before the filler allocates them.
    /// The charge is given back when it drops. Evicts ranges no reader holds when it must; refused like a range.
    pub fn reserve(&self, n: usize) -> io::Result<Charge> {
        self.cache.admit(&mut self.cache.state(), n, false)
    }

    /// A buffer of `n` bytes of capacity, charged first. Do not grow it past `n`.
    pub fn scratch(&self, n: usize) -> io::Result<Scratch> {
        let charge = self.reserve(n)?;
        Ok(Scratch { buf: Vec::with_capacity(n), _charge: charge })
    }
}

/// A charged buffer of a filler (`Sink::scratch`).
pub struct Scratch {
    pub buf: Vec<u8>,
    _charge: Charge,
}

// ---------------------------------------------------------------------------------------------------------------
// The cache

/// One opened immutable file (D-T-2): a new one for every open of a file whose identity was not checked to be the
/// same (another store, another incarnation, another envelope fingerprint, another S3 object generation).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FileId(u64);

static NEXT_FILE: AtomicU64 = AtomicU64::new(1);

impl FileId {
    #[allow(clippy::new_without_default)]
    pub fn new() -> FileId {
        FileId(NEXT_FILE.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the cache did (tests, reports).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Reads of exactly a kept range.
    pub hits_exact: u64,
    /// Reads strictly inside a kept range (a slice of it).
    pub hits_inside: u64,
    /// Ranges built (the filler ran) and their bytes.
    pub fills: u64,
    pub fill_bytes: u64,
    /// Fillers that failed (an error, a panic, a short or long write).
    pub fill_errors: u64,
    /// Reads that waited for a builder of the same range or of a range that holds it.
    pub waits: u64,
    /// Kept ranges evicted (no reader held them).
    pub evicted: u64,
    /// Kept ranges taken out of the index because a new range holds them.
    pub displaced: u64,
    /// Built ranges not kept, because a range that holds them was kept first (two builders at once).
    pub not_kept: u64,
    /// Reads refused for the budget.
    pub refused: u64,
    /// Ranges the cache can find now, and their bytes with their entry cost.
    pub entries: u64,
    pub kept: u64,
    /// Of those, the ranges that a reader holds now.
    pub held_entries: u64,
    pub held_bytes: u64,
}

#[derive(Default)]
struct Counters {
    hits_exact: AtomicU64,
    hits_inside: AtomicU64,
    fills: AtomicU64,
    fill_bytes: AtomicU64,
    fill_errors: AtomicU64,
    waits: AtomicU64,
    evicted: AtomicU64,
    displaced: AtomicU64,
    not_kept: AtomicU64,
    refused: AtomicU64,
}

fn add(c: &AtomicU64, n: u64) {
    c.fetch_add(n, Ordering::Relaxed);
}

struct Slot {
    end: usize,
    bytes: Arc<[u8]>,
    charge: Charge,
    tick: u64,
}

impl Slot {
    fn held(&self) -> bool {
        Arc::strong_count(&self.bytes) > 1
    }
}

/// When an eviction stops: when a charge of this many bytes fits, or when the kept bytes are at most this.
#[derive(Clone, Copy)]
enum Until {
    Room(usize),
    Kept(usize),
}

/// The ranges one scan of an eviction picks.
const PICK: usize = 32;

struct Pending {
    start: usize,
    end: usize,
    id: u64,
}

struct Ranges {
    /// start -> slot. An antichain (rule 3): no range holds another, so the ends grow with the starts, and the slot
    /// with the largest start at or before a read's start is the only one that can hold the read.
    done: BTreeMap<usize, Slot>,
    pending: Vec<Pending>,
    _charge: Charge,
}

#[derive(Default)]
struct State {
    files: HashMap<FileId, Ranges>,
    tick: u64,
    next_build: u64,
    /// Bytes of the ranges the cache can find, with their entry cost.
    kept: usize,
}

/// The cache of whole ranges of one store's packed files (both indexes). Its memory is charged to a `Budget`, which
/// can be shared with other pools.
pub struct RangeCache {
    budget: Arc<Budget>,
    /// The bytes of ranges that no reader holds the cache keeps findable (the LRU target); the budget is the hard cap.
    keep: usize,
    st: Mutex<State>,
    built: Condvar,
    c: Counters,
}

impl fmt::Debug for RangeCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RangeCache(keep {}, {:?}, {:?})", self.keep, self.budget, self.counts())
    }
}

/// Takes a build's pending entry out when its filler returns or panics, and wakes the readers that wait.
struct Building<'a> {
    cache: &'a RangeCache,
    file: FileId,
    id: u64,
    armed: bool,
}

impl Drop for Building<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut st = self.cache.state();
            if let Some(r) = st.files.get_mut(&self.file) {
                r.pending.retain(|p| p.id != self.id);
            }
            add(&self.cache.c.fill_errors, 1);
            drop(st);
            self.cache.built.notify_all();
        }
    }
}

impl RangeCache {
    pub fn new(budget: &Arc<Budget>, keep: usize) -> RangeCache {
        RangeCache { budget: budget.clone(), keep, st: Mutex::default(), built: Condvar::new(), c: Counters::default() }
    }

    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.st)
    }

    pub fn counts(&self) -> Counts {
        let st = self.state();
        let (mut entries, mut held_entries, mut held_bytes) = (0, 0, 0);
        for s in st.files.values().flat_map(|r| r.done.values()) {
            entries += 1;
            if s.held() {
                held_entries += 1;
                held_bytes += s.charge.n as u64;
            }
        }
        let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
        Counts {
            hits_exact: l(&self.c.hits_exact),
            hits_inside: l(&self.c.hits_inside),
            fills: l(&self.c.fills),
            fill_bytes: l(&self.c.fill_bytes),
            fill_errors: l(&self.c.fill_errors),
            waits: l(&self.c.waits),
            evicted: l(&self.c.evicted),
            displaced: l(&self.c.displaced),
            not_kept: l(&self.c.not_kept),
            refused: l(&self.c.refused),
            entries,
            kept: st.kept as u64,
            held_entries,
            held_bytes,
        }
    }

    /// The bytes of `r` in `file`: a slice of a kept range that holds it, or a new range that `fill` writes (rules 1
    /// to 9 at the top of this file). `fill` runs with no lock of the cache held, at most once per call; it gets the
    /// range's one allocation (`Sink`) and must write exactly `r.len()` bytes.
    pub fn read(&self, file: FileId, r: Range<usize>, fill: impl FnOnce(&mut Sink<'_>) -> io::Result<()>) -> io::Result<OwnedBytes> {
        if r.start > r.end {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("range cache: a read of {r:?}")));
        }
        if r.is_empty() {
            return Ok(OwnedBytes::empty());
        }
        let len = r.len();
        let mut waited = false;
        let mut st = self.state();
        let (id, charge) = loop {
            if let Some((s, bytes)) = Self::find(&mut st, file, &r) {
                drop(st);
                add(if s == r.start && bytes.len() == len { &self.c.hits_exact } else { &self.c.hits_inside }, 1);
                return Ok(OwnedBytes::new(bytes).slice(r.start - s..r.end - s));
            }
            let building = st.files.get(&file).is_some_and(|f| f.pending.iter().any(|p| p.start <= r.start && r.end <= p.end));
            if building {
                if !waited {
                    waited = true;
                    add(&self.c.waits, 1);
                }
                st = self.built.wait(st).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let new_file = !st.files.contains_key(&file);
            let need = len.checked_add(ENTRY_COST).and_then(|n| n.checked_add(if new_file { FILE_COST } else { 0 }));
            let need = need.ok_or_else(|| refused(format!("a read of {len} bytes")))?;
            let mut charge = self.admit(&mut st, need, true)?;
            let file_charge = new_file.then(|| charge.split(FILE_COST));
            st.next_build += 1;
            let id = st.next_build;
            let ranges = st.files.entry(file).or_insert_with(|| Ranges {
                done: BTreeMap::new(),
                pending: Vec::new(),
                _charge: file_charge.expect("charged for a new file"),
            });
            ranges.pending.push(Pending { start: r.start, end: r.end, id });
            break (id, charge);
        };
        drop(st);

        // Build it, with no lock held. The guard takes the pending entry out if the filler fails or panics.
        let mut guard = Building { cache: self, file, id, armed: true };
        let mut buf: Arc<[MaybeUninit<u8>]> = Arc::new_uninit_slice(len);
        let out = Arc::get_mut(&mut buf).expect("a new Arc has one owner");
        let mut sink = Sink { out, at: 0, start: r.start, cache: self };
        fill(&mut sink)?;
        if sink.at != len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("range cache: a filler wrote {} of the {len} bytes of {r:?}", sink.at)));
        }
        // SAFETY: `Sink` writes in order from the first byte and counts only bytes it wrote; it wrote all `len`.
        let bytes: Arc<[u8]> = unsafe { buf.assume_init() };
        guard.armed = false;
        add(&self.c.fills, 1);
        add(&self.c.fill_bytes, len as u64);

        let mine = bytes.clone();
        let mut st = self.state();
        self.insert(&mut st, file, id, r.start, r.end, bytes, charge);
        self.trim(&mut st);
        drop(st);
        self.built.notify_all();
        Ok(OwnedBytes::new(mine))
    }

    /// A kept range of `file` that holds `r`: its start and its bytes. Marks its use.
    fn find(st: &mut State, file: FileId, r: &Range<usize>) -> Option<(usize, Arc<[u8]>)> {
        let State { files, tick, .. } = st;
        let (&s, slot) = files.get_mut(&file)?.done.range_mut(..=r.start).next_back()?;
        if slot.end < r.end {
            return None;
        }
        *tick += 1;
        slot.tick = *tick;
        Some((s, slot.bytes.clone()))
    }

    /// Charges `n` bytes: evicts ranges no reader holds, oldest first, then sweeps the retired ones, until they fit
    /// (rules 4, 6, 7). `range`: for a range (else a filler's scratch), in the error only.
    fn admit(&self, st: &mut State, n: usize, range: bool) -> io::Result<Charge> {
        if n > self.budget.cap {
            return Err(self.refuse(st, n, range));
        }
        loop {
            if let Some(c) = self.budget.try_charge(n) {
                return Ok(c);
            }
            if self.evict(st, Until::Room(n)) {
                continue;
            }
            if self.budget.sweep() > 0 {
                continue;
            }
            return Err(self.refuse(st, n, range));
        }
    }

    fn refuse(&self, st: &State, n: usize, range: bool) -> io::Error {
        self.budget.refused.fetch_add(1, Ordering::Relaxed);
        add(&self.c.refused, 1);
        let held: usize = st.files.values().flat_map(|r| r.done.values()).filter(|s| s.held()).map(|s| s.charge.n).sum();
        let (retired, retired_bytes) = self.budget.retired();
        io::Error::new(
            io::ErrorKind::OutOfMemory,
            format!(
                "range cache: {} of {n} bytes does not fit the budget of {} bytes: {} bytes are charged, {held} of them by ranges that readers hold, {retired_bytes} by {retired} retired ranges that readers hold",
                if range { "a read" } else { "a filler's scratch" },
                self.budget.cap,
                self.budget.charged(),
            ),
        )
    }

    /// Evicts kept ranges that no reader holds, least recently used first, until `until` holds. One scan of the
    /// slots picks the `PICK` oldest (in an array on the stack: no allocation); scans again while more are needed.
    /// False: no range could be evicted.
    fn evict(&self, st: &mut State, until: Until) -> bool {
        let done = |st: &State| match until {
            Until::Room(n) => self.budget.cap - self.budget.charged().min(self.budget.cap) >= n,
            Until::Kept(k) => st.kept <= k,
        };
        let mut any = false;
        while !done(st) {
            // The oldest unheld slots, oldest first: (tick, file, start).
            let mut pick = [(u64::MAX, FileId(0), 0usize); PICK];
            let mut n = 0;
            for (f, r) in &st.files {
                for (&s, slot) in &r.done {
                    if slot.held() || (n == PICK && slot.tick >= pick[PICK - 1].0) {
                        continue;
                    }
                    let mut k = n.min(PICK - 1);
                    while k > 0 && pick[k - 1].0 > slot.tick {
                        pick[k] = pick[k - 1];
                        k -= 1;
                    }
                    pick[k] = (slot.tick, *f, s);
                    n = (n + 1).min(PICK);
                }
            }
            if n == 0 {
                return any;
            }
            for &(_, f, s) in &pick[..n] {
                let slot = st.files.get_mut(&f).and_then(|r| r.done.remove(&s)).expect("picked above");
                st.kept -= slot.charge.n;
                add(&self.c.evicted, 1);
                any = true;
                // Nobody holds it (checked under the lock; no clone can be made without it): memory and charge go now.
                drop(slot);
                if done(st) {
                    break;
                }
            }
        }
        any
    }

    /// Evicts ranges no reader holds while the kept bytes are above `keep` (rule 6).
    fn trim(&self, st: &mut State) {
        self.evict(st, Until::Kept(self.keep));
    }

    /// Puts a built range into its file's index (rule 3).
    #[allow(clippy::too_many_arguments)]
    fn insert(&self, st: &mut State, file: FileId, id: u64, start: usize, end: usize, bytes: Arc<[u8]>, charge: Charge) {
        let tick = {
            st.tick += 1;
            st.tick
        };
        let ranges = match st.files.get_mut(&file) {
            Some(r) if r.pending.iter().any(|p| p.id == id) => r,
            // The file was closed (`forget`) while this range was built: nobody can find it.
            _ => {
                add(&self.c.not_kept, 1);
                self.budget.retire(bytes, charge);
                return;
            }
        };
        ranges.pending.retain(|p| p.id != id);
        if ranges.done.range(..=start).next_back().is_some_and(|(_, s)| s.end >= end) {
            // Another builder kept a range that holds this one first.
            add(&self.c.not_kept, 1);
            self.budget.retire(bytes, charge);
            return;
        }
        let mut gone = 0;
        while let Some(k) = ranges.done.range(start..).next().filter(|(_, s)| s.end <= end).map(|(&k, _)| k) {
            let old = ranges.done.remove(&k).expect("found above");
            gone += old.charge.n;
            add(&self.c.displaced, 1);
            self.budget.retire(old.bytes, old.charge);
        }
        let n = charge.n;
        ranges.done.insert(start, Slot { end, bytes, charge, tick });
        st.kept = st.kept - gone + n;
    }

    /// Closes a file: none of its ranges can be found any more. Ranges that readers hold stay charged until they let go.
    pub fn forget(&self, file: FileId) {
        let mut st = self.state();
        if let Some(r) = st.files.remove(&file) {
            for (_, s) in r.done {
                st.kept -= s.charge.n;
                self.budget.retire(s.bytes, s.charge);
            }
        }
    }

    /// Takes every range out of the index (a cold-cache measurement, a test). Ranges that readers hold stay charged.
    #[allow(dead_code)] // for tests and reports; the lib does not call it
    pub fn clear(&self) {
        let mut st = self.state();
        let st = &mut *st;
        for r in st.files.values_mut() {
            for (_, s) in std::mem::take(&mut r.done) {
                self.budget.retire(s.bytes, s.charge);
            }
        }
        st.kept = 0;
    }
}

impl Drop for RangeCache {
    /// A reader may outlive the cache (a searcher held by a caller): its ranges stay charged to the budget.
    fn drop(&mut self) {
        let st = self.st.get_mut().unwrap_or_else(PoisonError::into_inner);
        for (_, r) in st.files.drain() {
            for (_, s) in r.done {
                self.budget.retire(s.bytes, s.charge);
            }
        }
    }
}
