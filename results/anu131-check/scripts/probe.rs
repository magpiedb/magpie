//! ANU-131, a throwaway probe: own timestamps of the stages of a load (CLOCK_MONOTONIC, ns), kept in memory and
//! written to a file after the clock of the load has stopped. Not for production.
#![allow(missing_docs)]
use std::io::Write;
use std::sync::Mutex;

extern "C" {
    fn clock_gettime(clock: i32, ts: *mut [i64; 2]) -> i32;
}
#[cfg(target_os = "linux")]
const MONOTONIC: i32 = 1;
#[cfg(not(target_os = "linux"))]
const MONOTONIC: i32 = 6;

pub fn now() -> u64 {
    let mut ts = [0i64; 2];
    unsafe { clock_gettime(MONOTONIC, &mut ts) };
    ts[0] as u64 * 1_000_000_000 + ts[1] as u64
}

#[cfg(target_os = "linux")]
fn os_tid() -> u32 {
    extern "C" {
        fn gettid() -> i32;
    }
    unsafe { gettid() as u32 }
}
#[cfg(not(target_os = "linux"))]
fn os_tid() -> u32 {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
thread_local!(static TID: u32 = os_tid());

pub struct Ev {
    tid: u32,
    name: &'static str,
    t0: u64,
    t1: u64,
    a: u64,
    b: u64,
}
static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
static THREADS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

/// One stage of this thread, from `t0` to now.
pub fn put(name: &'static str, t0: u64, a: u64, b: u64) {
    let t1 = now();
    put_at(name, t0, t1, a, b)
}
pub fn put_at(name: &'static str, t0: u64, t1: u64, a: u64, b: u64) {
    let tid = TID.with(|t| *t);
    EVENTS.lock().unwrap().push(Ev { tid, name, t0, t1, a, b });
}
/// A wait is written only when it is long enough to be one (20 us).
pub fn put_wait(name: &'static str, t0: u64, a: u64) {
    let t1 = now();
    if t1 - t0 > 20_000 {
        put_at(name, t0, t1, a, 0)
    }
}
/// The role of this thread ("idxS": the indexer of the span index).
pub fn thread(name: &str) {
    let tid = TID.with(|t| *t);
    THREADS.lock().unwrap().push((tid, name.to_string()));
}
pub fn reserve() {
    EVENTS.lock().unwrap().reserve(2_000_000);
}
pub fn dump(path: &str) {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).expect("probe file"));
    for (tid, name) in THREADS.lock().unwrap().iter() {
        writeln!(f, "T\t{tid}\t{name}").unwrap();
    }
    for e in EVENTS.lock().unwrap().iter() {
        writeln!(f, "E\t{}\t{}\t{}\t{}\t{}\t{}", e.tid, e.name, e.t0, e.t1, e.a, e.b).unwrap();
    }
}
