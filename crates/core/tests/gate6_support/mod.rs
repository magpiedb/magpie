//! Gate 6 (the design, 2.6): a recorder of every allocation of the process, for the tests of gate 6. A test file
//! installs it with `#[global_allocator] static A: gate6_support::Recorder = gate6_support::Recorder;`.
//!
//! Each block gets a header (the 16 bytes before it) with its size, the phase of the thread that made it
//! (`piece_memory::phase`) and the kind of that thread (the writer thread of a store, a thread of Tantivy, any
//! other: by its name in the operating system), so a free on another thread counts to the phase and the thread of
//! the block, and a block that grows by `realloc` keeps both. The kind of thread works on code with no phases too
//! (the code before gate 6): it is how the tests reproduce the memory of F69 before the fix. At every allocation of a phase, the bytes of that phase in use are compared with the
//! bytes its accounts reserve now (`piece_memory::reserved_in`), and at every free the bytes in use just before it:
//! `over` keeps the most by which use passed the reservation (at most 0 when every byte of the phase was reserved
//! before it was allocated and given back only after it was freed). The counts are of the
//! layouts Rust asks for, not of the allocator's own rounding: the process's `phys_footprint` and its resident size
//! are read apart (`footprint`).
//!
//! The counters are of the whole process: a test file that asserts on them runs its cases one after the other, in
//! one test function.

#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize};

use magpiedb::piece_memory::{reserved_in, PHASES};

const HEAD: usize = 16;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
static PH_LIVE: [AtomicIsize; PHASES] = [const { AtomicIsize::new(0) }; PHASES];
static PH_PEAK: [AtomicIsize; PHASES] = [const { AtomicIsize::new(0) }; PHASES];
static OVER: [AtomicIsize; PHASES] = [const { AtomicIsize::new(isize::MIN) }; PHASES];
static ALLOCS: [AtomicU64; PHASES] = [const { AtomicU64::new(0) }; PHASES];
static BIGGEST: [AtomicUsize; PHASES] = [const { AtomicUsize::new(0) }; PHASES];
/// By the kind of thread that made a block: 0 any other, 1 the writer thread of a store (`magpie-writer`), 2 the
/// threads of Tantivy (named `thrd-tantivy-*`).
pub const KINDS: usize = 3;
static TH_LIVE: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
static TH_PEAK: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
/// The same, without the blocks of the phase `Docs` (the documents a thread made for the index, which Tantivy's
/// threads free when they have indexed them: how many wait depends on how fast those threads run), and of that
/// phase alone.
static TH_ND_LIVE: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
static TH_ND_PEAK: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
static TH_D_LIVE: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
static TH_D_PEAK: [AtomicIsize; KINDS] = [const { AtomicIsize::new(0) }; KINDS];
const DOCS: usize = magpiedb::piece_memory::Phase::Docs as usize;

thread_local! {
    /// The kind of this thread, once its name is known (0xff: not yet).
    static KIND: std::cell::Cell<u8> = const { std::cell::Cell::new(0xff) };
}

/// The kind of the calling thread, by its name in the operating system (no allocation, no std handle: the
/// allocator must not allocate). A thread with no name yet is asked again at its next allocation.
fn kind() -> usize {
    let k = KIND.try_with(|k| k.get()).unwrap_or(0);
    if k != 0xff {
        return k as usize;
    }
    let mut buf = [0u8; 64];
    let rc = unsafe { libc::pthread_getname_np(libc::pthread_self(), buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    let len = buf.iter().position(|b| *b == 0).unwrap_or(0);
    if rc != 0 || len == 0 {
        return 0;
    }
    let name = &buf[..len];
    let k = if name == b"magpie-writer" { 1 } else if name.starts_with(b"thrd-tantivy") { 2 } else { 0 };
    let _ = KIND.try_with(|c| c.set(k));
    k as usize
}

pub struct Recorder;

fn offset(align: usize) -> usize {
    align.max(HEAD)
}

fn count(n: isize, tag: usize) {
    let (ph, th) = (tag & 0xff, tag >> 8);
    let tl = TH_LIVE[th].fetch_add(n, Relaxed) + n;
    if n > 0 {
        TH_PEAK[th].fetch_max(tl, Relaxed);
    }
    let (live, peak) = if ph == DOCS { (&TH_D_LIVE, &TH_D_PEAK) } else { (&TH_ND_LIVE, &TH_ND_PEAK) };
    let l = live[th].fetch_add(n, Relaxed) + n;
    if n > 0 {
        peak[th].fetch_max(l, Relaxed);
    }
    let live = LIVE.fetch_add(n, Relaxed) + n;
    let pl = PH_LIVE[ph].fetch_add(n, Relaxed) + n;
    if n > 0 {
        PEAK.fetch_max(live, Relaxed);
        PH_PEAK[ph].fetch_max(pl, Relaxed);
        ALLOCS[ph].fetch_add(1, Relaxed);
        BIGGEST[ph].fetch_max(n as usize, Relaxed);
        if ph != 0 {
            OVER[ph].fetch_max(pl - reserved_in(ph as u8) as isize, Relaxed);
        }
    } else if ph != 0 {
        // A free: the block was still in use until now, so its bytes must still be reserved (a charge given back
        // before its buffer was freed shows here).
        OVER[ph].fetch_max(pl - n - reserved_in(ph as u8) as isize, Relaxed);
    }
}

/// The tag of a new block: the phase of the thread (low byte) and the kind of the thread.
fn tag() -> usize {
    (magpiedb::piece_memory::phase() as usize).min(PHASES - 1) | kind() << 8
}

impl Recorder {
    unsafe fn make(&self, l: Layout, tag: usize, zero: bool) -> *mut u8 {
        let h = offset(l.align());
        let Ok(sl) = Layout::from_size_align(l.size() + h, l.align().max(HEAD)) else { return std::ptr::null_mut() };
        let base = unsafe { if zero { System.alloc_zeroed(sl) } else { System.alloc(sl) } };
        if base.is_null() {
            return base;
        }
        unsafe {
            let p = base.add(h);
            (p.sub(16) as *mut usize).write(l.size());
            (p.sub(8) as *mut usize).write(tag);
            count(l.size() as isize, tag);
            p
        }
    }
}

unsafe impl GlobalAlloc for Recorder {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { self.make(l, tag(), false) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        unsafe { self.make(l, tag(), true) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            let h = offset(l.align());
            let tag = (p.sub(8) as *const usize).read();
            count(-(l.size() as isize), tag);
            System.dealloc(p.sub(h), Layout::from_size_align_unchecked(l.size() + h, l.align().max(HEAD)));
        }
    }
    /// A new block (of the phase of the old one), a copy, the old block freed: both count for a moment, as they may
    /// in the system's allocator.
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new_size: usize) -> *mut u8 {
        unsafe {
            let tag = (p.sub(8) as *const usize).read();
            let q = self.make(Layout::from_size_align_unchecked(new_size, l.align()), tag, false);
            if !q.is_null() {
                std::ptr::copy_nonoverlapping(p, q, l.size().min(new_size));
                self.dealloc(p, l);
            }
            q
        }
    }
}

/// What the recorder saw: the bytes in use now and at the most since the last `mark`, for the process and for
/// each phase, and per phase the most by which its use passed its reservation at an allocation (`isize::MIN`: no
/// allocation of the phase since the mark), its allocations and its largest block.
#[derive(Clone, Debug)]
pub struct Seen {
    pub live: isize,
    pub peak: isize,
    pub ph_live: [isize; PHASES],
    pub ph_peak: [isize; PHASES],
    pub over: [isize; PHASES],
    pub allocs: [u64; PHASES],
    pub biggest: [usize; PHASES],
    /// By the kind of thread that made the blocks (`KINDS`): in use now, and at the most since the mark.
    pub th_live: [isize; KINDS],
    pub th_peak: [isize; KINDS],
    /// The same without the documents made for the index (phase `Docs`), and of the documents alone.
    pub th_nd_live: [isize; KINDS],
    pub th_nd_peak: [isize; KINDS],
    pub th_d_live: [isize; KINDS],
    pub th_d_peak: [isize; KINDS],
}

/// Starts a window: the peaks become what is in use now, and `over` forgets. Returns what is in use now.
pub fn mark() -> Seen {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    for i in 0..KINDS {
        TH_PEAK[i].store(TH_LIVE[i].load(Relaxed), Relaxed);
        TH_ND_PEAK[i].store(TH_ND_LIVE[i].load(Relaxed), Relaxed);
        TH_D_PEAK[i].store(TH_D_LIVE[i].load(Relaxed), Relaxed);
    }
    for i in 0..PHASES {
        PH_PEAK[i].store(PH_LIVE[i].load(Relaxed), Relaxed);
        OVER[i].store(isize::MIN, Relaxed);
        ALLOCS[i].store(0, Relaxed);
        BIGGEST[i].store(0, Relaxed);
    }
    seen()
}

pub fn seen() -> Seen {
    Seen {
        live: LIVE.load(Relaxed),
        peak: PEAK.load(Relaxed),
        ph_live: std::array::from_fn(|i| PH_LIVE[i].load(Relaxed)),
        ph_peak: std::array::from_fn(|i| PH_PEAK[i].load(Relaxed)),
        over: std::array::from_fn(|i| OVER[i].load(Relaxed)),
        allocs: std::array::from_fn(|i| ALLOCS[i].load(Relaxed)),
        biggest: std::array::from_fn(|i| BIGGEST[i].load(Relaxed)),
        th_live: std::array::from_fn(|i| TH_LIVE[i].load(Relaxed)),
        th_peak: std::array::from_fn(|i| TH_PEAK[i].load(Relaxed)),
        th_nd_live: std::array::from_fn(|i| TH_ND_LIVE[i].load(Relaxed)),
        th_nd_peak: std::array::from_fn(|i| TH_ND_PEAK[i].load(Relaxed)),
        th_d_live: std::array::from_fn(|i| TH_D_LIVE[i].load(Relaxed)),
        th_d_peak: std::array::from_fn(|i| TH_D_PEAK[i].load(Relaxed)),
    }
}

/// The process's `phys_footprint` now, its most since the process started, and its resident size (macOS; 0 where
/// not known).
pub fn footprint() -> (u64, u64, u64) {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
        if rc == 0 {
            return (info.ri_phys_footprint, info.ri_lifetime_max_phys_footprint, info.ri_resident_size);
        }
    }
    (0, 0, 0)
}

/// Megabytes, for a report.
pub fn mb(b: impl Into<f64>) -> f64 {
    (b.into() / 1e6 * 10.0).round() / 10.0
}
