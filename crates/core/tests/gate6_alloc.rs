//! Gate 6, step 1 (D-g6w-1; the design of gate 6, 2.1 and 2.6): the byte accounts of `piece_memory`, checked by a
//! recorder of every allocation of the process (`gate6_support`). The recorder's counters are of the process, so the
//! tests of this file take one lock and run one at a time; their allocations are of the phase `Test`.
//!
//! - Full growth: every block that a buffer of `piece_memory` makes is reserved before it is made (`over` at most 0:
//!   at no allocation were the bytes in use above the bytes reserved), with the old and the new buffer both
//!   charged while both exist, and a refusal changes nothing (no block made, no byte kept, the items as they were).
//! - The final holder: a lease moves with its value to another thread; the bytes go back when the last holder drops
//!   it, after its block is freed.
//! - The chain: a sublimit and its parent admit all or nothing, also with threads that race.

mod gate6_support;

use std::sync::{Arc, Mutex};

use gate6_support::{mark, seen, Recorder};
use magpiedb::piece_memory::{self as pm, Account, BMap, BString, BTable, BVec, Budgeted, Phase, Why};

#[global_allocator]
static A: Recorder = Recorder;

static ONE: Mutex<()> = Mutex::new(());

const T: usize = Phase::Test as usize;

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// No allocation of the phase `Test` since the mark took its bytes in use over what its accounts reserved.
fn assert_reserved_first(what: &str) {
    let s = seen();
    assert!(s.over[T] <= 0, "{what}: an allocation took the bytes in use {} over the reservation ({s:?})", s.over[T]);
}

#[test]
fn full_growth_is_charged_before_it_is_made() {
    let _one = one();
    // Made outside the phase: the account and the scaffolding of the test are not what the account pays for.
    let acc = Account::new("growth", Phase::Test, 64 << 20);
    let mut caps = Vec::with_capacity(64); // the record of the capacities (never grows)
    let texts: Vec<String> = (0..50_000).map(|i| format!("w{i} ")).collect();
    let _p = pm::enter(Phase::Test);
    mark();
    let mut v: BVec<u64> = BVec::new(&acc);
    let mut last = 0;
    for i in 0..200_000u64 {
        v.room(1, Why::Test).unwrap();
        v.push(i);
        if v.capacity() != last {
            caps.push((last, v.capacity()));
            last = v.capacity();
        }
    }
    let (from, to) = *caps.last().unwrap();
    assert!(acc.high() >= pm::vec_bytes::<u64>(from) + pm::vec_bytes::<u64>(to), "the old and the new buffer are charged together at a growth");
    assert_eq!(acc.reserved(), v.bytes());
    assert_eq!(acc.reserved(), pm::vec_bytes::<u64>(v.capacity()));
    assert!((0..200_000u64).all(|i| v[i as usize] == i), "the items moved with the growth");

    let mut s = BString::new(&acc);
    for w in &texts {
        s.room(w.len(), Why::Test).unwrap();
        s.push_str(w);
    }
    let mut m: BMap<u64, [u64; 4]> = BMap::new(&acc);
    // Inserts and removes: the tombstones use up hashbrown's growth left, and `room` makes the map again first.
    for i in 0..100_000u64 {
        m.insert(i, [i; 4], Why::Test).unwrap();
        if i % 3 == 0 {
            m.remove(&(i / 2));
        }
    }
    let mut t: BTable<u64> = BTable::new(&acc);
    let h = |x: &u64| x.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for i in 0..60_000u64 {
        t.room(1, Why::Test, h).unwrap();
        t.insert(h(&i), i);
    }
    assert!((0..60_000u64).all(|i| t.find(h(&i), |x| *x == i).is_some()));
    assert_eq!(acc.reserved(), v.bytes() + s.bytes() + m.bytes() + t.bytes(), "the account holds what the buffers hold");
    assert_reserved_first("growth of BVec, BString, BMap, BTable");
    assert_eq!(acc.late(), 0, "no buffer came out larger than its charge");
    drop((v, s, m, t));
    assert_reserved_first("the frees of BVec, BString, BMap, BTable");
    assert_eq!(acc.reserved(), 0, "every charge went back with its buffer");
    drop(_p);
    eprintln!("growth: high water {} bytes, granted {}, recorder {:?}", acc.high(), acc.granted(), seen());
}

#[test]
fn a_refused_growth_changes_nothing() {
    let _one = one();
    // Room for the first buffer and a little more: twice is refused, exactly what is needed is not.
    let acc = Account::new("tight", Phase::Test, 4096);
    let _p = pm::enter(Phase::Test);
    let mut v: BVec<u64> = BVec::new(&acc);
    v.room(100, Why::Test).unwrap(); // 4 grows to 100 (twice 0 is 4): one block of 800 bytes
    for i in 0..100 {
        v.push(i);
    }
    let before = (v.capacity(), acc.reserved());
    v.room(150, Why::Test).unwrap(); // 250 (more than twice 100): 816 + 2,048 bytes for a moment
    assert!(v.capacity() >= 250 && acc.reserved() == pm::vec_bytes::<u64>(v.capacity()), "{before:?} -> {}", v.capacity());
    // No room for the next growth at all: refused, and nothing changed.
    let (cap, held) = (v.capacity(), acc.reserved());
    mark();
    let e = v.room(10_000, Why::Test).unwrap_err();
    let s = seen();
    assert_eq!(e.account, "tight");
    assert_eq!((v.capacity(), v.len(), acc.reserved()), (cap, 100, held), "a refusal keeps the buffer, its items and its charge");
    assert_eq!(s.allocs[T], 0, "a refused growth made no block");
    assert!((0..100).all(|i| v[i as usize] == i as u64));
    assert_eq!(acc.refusals()[Why::Test as usize], 1, "one refusal: twice the room is what is needed, no second try");

    // A chain: the words of a writer inside its account W. A refusal at either level keeps nothing at either.
    let w = Account::new("w", Phase::Test, 9_500);
    let words = w.sub("words", 6_000);
    let mut a = words.lease(5_000, Why::Words).unwrap();
    let b = w.lease(4_000, Why::Table).unwrap();
    assert_eq!(a.grow(2_000, Why::Words).unwrap_err().account, "words");
    assert_eq!(a.grow(1_001, Why::Words).unwrap_err().account, "words", "6,001 fits neither: refused by the sublimit first");
    assert_eq!(a.grow(1_000, Why::Words).unwrap_err().account, "w", "6,000 fit the sublimit, 10,000 not W: the sublimit keeps nothing");
    assert_eq!((a.bytes(), words.reserved(), w.reserved()), (5_000, 5_000, 9_000));
    drop(b);
    a.grow(1_000, Why::Words).unwrap();
    assert_eq!((words.reserved(), w.reserved(), words.high(), w.high()), (6_000, 6_000, 6_000, 9_000));
    // A sublimit made again (a test hook refuses its second admission and every one after it).
    pm::set_test_refusal("hooked", Some((2, 0)));
    let hooked = w.sub("hooked", 1_000);
    pm::set_test_refusal("hooked", None);
    let first = hooked.lease(10, Why::Test).unwrap();
    assert!(hooked.lease(10, Why::Test).is_err() && hooked.lease(10, Why::Test).is_err(), "refused from the second on");
    assert_eq!((hooked.reserved(), w.reserved()), (10, 6_010));
    drop((first, a));
    assert_eq!(w.reserved(), 0);
}

/// Gate 6 integration (D-g6-1): a sublimit with a phase of its own (the reload sublimit of W is of the phase `Load`)
/// is checked against ITS blocks: its bytes do not count for the phase of the account above it, so a reservation of
/// one never covers a block of the other. The handoff (`Lease::leave_sub`) gives a block and its bytes to the parent's
/// phase with no admission: the block made under the parent's phase is paid at every moment.
#[test]
fn a_sublimit_is_checked_against_its_own_blocks() {
    let _one = one();
    const T2: usize = Phase::Test2 as usize;
    let w = Account::new("w2", Phase::Test, 64 << 10);
    let sub = w.sub_as("load2", Phase::Test2, 32 << 10);
    let base = mark().ph_live[T];
    // 8,192 bytes reserved in the sublimit only: a block of the PARENT's phase is not paid by them.
    let mut lease = sub.lease(pm::vec_bytes::<u8>(8_192), Why::Test).unwrap();
    assert_eq!((pm::reserved_in(Phase::Test as u8), pm::reserved_in(Phase::Test2 as u8)), (0, 8_192));
    let unpaid = {
        let _p = pm::enter(Phase::Test);
        Vec::<u8>::with_capacity(4_096)
    };
    assert_eq!(seen().over[T], base + 4_096, "a block of the parent's phase with its bytes reserved in the sublimit is over");
    drop(unpaid);
    mark();
    // The handoff, at the birth of what the parent will own: its part of the lease leaves the sublimit, then the
    // block is made under the parent's phase. The rest of the load's blocks are the sublimit's.
    let part = lease.split(pm::vec_bytes::<u8>(4_096)).leave_sub();
    assert_eq!((pm::reserved_in(Phase::Test as u8), pm::reserved_in(Phase::Test2 as u8)), (4_096, 4_096));
    assert_eq!((w.reserved(), sub.reserved(), w.high(), w.granted()), (8_192, 4_096, 8_192, 1), "nothing was asked of W");
    let owned = {
        let _p = pm::enter(Phase::Test);
        Budgeted::new(Vec::<u8>::with_capacity(4_096), part)
    };
    let scratch = {
        let _p = pm::enter(Phase::Test2);
        Vec::<u8>::with_capacity(4_096)
    };
    let s = seen();
    assert!(s.over[T] <= 0 && s.over[T2] <= 0, "each phase holds at most what its own account reserved: {s:?}");
    drop(scratch);
    drop(lease);
    assert_eq!((w.reserved(), sub.reserved()), (4_096, 0), "the load is over: W keeps what it owns");
    drop(owned);
    let s = seen();
    assert!(s.over[T] <= 0 && s.over[T2] <= 0, "{s:?}");
    assert_eq!((w.reserved(), pm::reserved_in(Phase::Test as u8), pm::reserved_in(Phase::Test2 as u8)), (0, 0, 0));
}

/// A buffer near its limit grows by the largest step that its account admits: twice its room, then 1 1/2, 1 1/4 and
/// 1 1/8 of it (each at least what is needed), or it is refused. Never by exactly what is needed: then every item
/// made the buffer again and copied it whole (the review of gate 6 steps 1 and 2: a text of 2.07 MB with 345,000
/// words asked for 77,907 blocks of 1 MiB or more; a `BVec<u64>` of 2 MiB in an account of 5 MiB was made again
/// 65,536 times). With steps, the bytes copied by all growths are at most 8 times the last capacity.
#[test]
fn a_buffer_near_its_limit_grows_by_steps() {
    let _one = one();
    // Made outside the phase: the accounts, the record of the growths and the part of text. The buffers here are
    // charged exactly (no slack of a block's rounding), so any block of the test's own would be bytes over.
    let acc = Account::new("steps", Phase::Test, 5 << 20);
    let acc_s = Account::new("steps-s", Phase::Test, 5 << 20);
    let mut made = Vec::with_capacity(16); // never grows: the test stops at 9
    let part = "w".repeat(64);
    let _p = pm::enter(Phase::Test);
    mark();
    // BVec: room for a buffer of 2 MiB and one of 3 MiB together (5 MiB), not for one of 4 MiB next to it.
    let mut v: BVec<u64> = BVec::new(&acc);
    v.room((2 << 20) / 8, Why::Test).unwrap();
    assert_eq!(v.capacity(), (2 << 20) / 8);
    while v.len() < v.capacity() {
        v.push(v.len() as u64);
    }
    loop {
        let cap = v.capacity();
        if v.room(1, Why::Test).is_err() {
            break;
        }
        if v.capacity() != cap {
            made.push(v.capacity());
            assert!(made.len() <= 8, "BVec: made again {} times near its limit ({made:?})", made.len());
        }
        v.push(v.len() as u64);
    }
    assert_eq!(made, [(3 << 20) / 8], "twice is refused, 1 1/2 is admitted; then no step fits");
    assert_eq!(acc.refusals()[Why::Test as usize], 1 + 4, "twice once, then the four steps of the last growth");
    assert!((0..v.len()).all(|i| v[i] == i as u64), "the items moved with the growths");
    assert_eq!((acc.late(), acc.reserved()), (0, pm::vec_bytes::<u64>(v.capacity())));
    assert_reserved_first("the growth of a BVec near its limit");
    drop(v);

    // BString: the same, in parts of 64 bytes.
    let acc = acc_s;
    let mut s = BString::new(&acc);
    s.room(2 << 20, Why::Test).unwrap();
    let start = s.capacity();
    while s.len() + 64 <= s.capacity() {
        s.push_str(&part);
    }
    let mut made = 0;
    loop {
        let cap = s.capacity();
        if s.room(64, Why::Test).is_err() {
            break;
        }
        if s.capacity() != cap {
            made += 1;
            assert!(made <= 8, "BString: made again {made} times near its limit (from {start} to {} bytes)", s.capacity());
        }
        s.push_str(&part);
    }
    assert!(made >= 1 && s.capacity() >= start + start / 8, "BString: grew by a step ({start} to {})", s.capacity());
    assert!(s.as_bytes().iter().all(|&b| b == b'w'), "the text moved with the growths");
    assert_eq!((acc.late(), acc.reserved()), (0, s.bytes()));
    assert_reserved_first("the growth of a BString near its limit");
}

/// An insert of a key that a full map has already replaces its value in place: no growth and no block. Std's
/// `HashMap::insert` (and `entry`) makes room for one more item before it looks for the key: the table doubled with
/// no charge (the review of gate 6 steps 1 and 2, R1: capacity 28 to 56 with nothing charged, late or forced).
#[test]
fn an_insert_of_a_key_it_has_does_not_grow_a_full_map() {
    let _one = one();
    for forced in [false, true] {
        let acc = Account::new("full", Phase::Test, 64 << 20);
        let _p = pm::enter(Phase::Test);
        let mut m: BMap<i64, [u8; 224]> = BMap::with_room(&acc, 16, Why::Test).unwrap();
        let cap = m.capacity();
        for k in 0..cap as i64 {
            m.insert(k, [0; 224], Why::Test).unwrap();
        }
        assert_eq!((m.len(), m.capacity()), (cap, cap), "the map is full, and it did not grow while it filled");
        let before = (m.capacity(), m.bytes(), acc.reserved(), acc.late(), acc.forced());
        mark();
        let old = if forced { m.insert_forced(3, [1; 224]) } else { m.insert(3, [1; 224], Why::Test).unwrap() };
        let s = seen();
        let after = (m.capacity(), m.bytes(), acc.reserved(), acc.late(), acc.forced());
        assert_eq!(after, before, "forced {forced}: (capacity, charged bytes, reserved, late, forced) changed");
        assert_eq!(s.allocs[T], 0, "forced {forced}: the insert of a key it has made a block");
        assert_eq!(old, Some([0; 224]), "forced {forced}: the old value comes back");
        assert_eq!(m.get_mut(&3).map(|v| v[0]), Some(1), "forced {forced}: the new value is in");
        assert_eq!(m.len(), cap);
        assert_reserved_first(if forced { "an insert of a key it has (forced)" } else { "an insert of a key it has" });
    }
}

#[test]
fn the_final_holder_gives_the_bytes_back() {
    let _one = one();
    // Only the buffers under test are made in the phase (`tagged`); the account, the channels and the threads are not.
    let tagged = |f: &mut dyn FnMut()| {
        let _p = pm::enter(Phase::Test);
        f()
    };
    let acc = Account::new("holder", Phase::Test, 1 << 20);
    mark();
    // Made here, moved to another thread, dropped there: charged until that drop, and the block freed first.
    let lease = acc.lease(pm::vec_bytes::<u8>(100_000), Why::Test).unwrap();
    let mut made = None;
    tagged(&mut || made = Some(vec![7u8; 100_000]));
    let b = Budgeted::new(made.take().unwrap(), lease);
    let (tx, rx) = std::sync::mpsc::channel::<Budgeted<Vec<u8>>>();
    let (said, heard) = std::sync::mpsc::channel::<usize>();
    let acc2 = acc.clone();
    let t = std::thread::spawn(move || {
        let b = rx.recv().unwrap();
        said.send(acc2.reserved()).unwrap();
        assert_eq!(b[99_999], 7);
        drop(b);
        acc2.reserved()
    });
    tx.send(b).unwrap();
    assert_eq!(heard.recv().unwrap(), pm::vec_bytes::<u8>(100_000), "still charged on the other thread");
    assert_eq!(t.join().unwrap(), 0, "given back by the last holder");
    // Shared by three threads: charged once, given back when the last one drops it.
    let lease = acc.lease(pm::vec_bytes::<u64>(10_000), Why::Test).unwrap();
    let mut made = None;
    tagged(&mut || made = Some(vec![1u64; 10_000]));
    let shared = Arc::new(Budgeted::new(made.take().unwrap(), lease));
    let hs: Vec<_> = (0..3)
        .map(|k| {
            let s = shared.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(10 * k));
                s.iter().sum::<u64>()
            })
        })
        .collect();
    assert_eq!(acc.reserved(), pm::vec_bytes::<u64>(10_000), "one buffer shared, charged once");
    drop(shared);
    for h in hs {
        assert_eq!(h.join().unwrap(), 10_000);
    }
    assert_eq!(acc.reserved(), 0);
    // Clear keeps the charge, free gives it back.
    let _p = pm::enter(Phase::Test);
    let mut v: BVec<u32> = BVec::with_room(&acc, 1_000, Why::Test).unwrap();
    let held = acc.reserved();
    v.clear();
    assert_eq!(acc.reserved(), held, "a cleared buffer keeps its block and its charge");
    v.free();
    assert_eq!(acc.reserved(), 0);
    assert_reserved_first("a lease on other threads");
}

/// Threads that grow and shrink leases of one sublimit at once never take the parent or the sublimit past its
/// limit, and give everything back.
#[test]
fn racing_admissions_stay_inside_every_limit() {
    let _one = one();
    let w = Account::new("race-w", Phase::Test, 1_000_000);
    let words = w.sub("race-words", 400_000);
    let hs: Vec<_> = (0..8)
        .map(|k| {
            let (w, words) = (w.clone(), words.clone());
            std::thread::spawn(move || {
                let mut x = 0x9E37_79B9u64 ^ k;
                let mut held = Vec::new();
                for _ in 0..20_000 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let bytes = (x % 100_000) as usize;
                    let got = if x % 3 == 0 { w.lease(bytes, Why::Test) } else { words.lease(bytes, Why::Test) };
                    if let Ok(l) = got {
                        held.push(l);
                    }
                    // Up to 20 leases a thread: one thread alone passes both limits, so the race reaches them also
                    // when a busy machine runs the threads one after another.
                    if held.len() > 20 || x % 11 == 0 {
                        held.pop();
                    }
                    assert!(w.reserved() <= 1_000_000 && words.reserved() <= 400_000);
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert!(w.high() <= 1_000_000 && words.high() <= 400_000, "high water {} {}", w.high(), words.high());
    assert_eq!((w.reserved(), words.reserved()), (0, 0));
    assert!(w.refusals().iter().sum::<u64>() > 0 && words.refusals().iter().sum::<u64>() > 0, "the race reached both limits");
}

/// The size of a hash table (`table_bytes`, `map_bytes`) is an upper bound of what std's `HashMap` allocates for a
/// capacity, for every capacity up to 3,000 and a few large ones, and for three sizes of item.
#[test]
fn the_bytes_of_a_table_are_an_upper_bound() {
    let _one = one();
    let _p = pm::enter(Phase::Test);
    fn check<K: Default + Eq + std::hash::Hash, V>(cap: usize) {
        let before = seen().ph_live[T];
        let m: std::collections::HashMap<K, V> = std::collections::HashMap::with_capacity(cap);
        let held = (seen().ph_live[T] - before) as usize;
        drop(m);
        assert!(held <= pm::table_bytes(cap, size_of::<(K, V)>()), "cap {cap}, item {}: {held} > {}", size_of::<(K, V)>(), pm::table_bytes(cap, size_of::<(K, V)>()));
        assert_eq!(held == 0, cap == 0, "a table with room allocates, one with none does not");
    }
    for cap in (0..3_000).chain([65_536, 100_000, 1 << 20]) {
        check::<u64, ()>(cap);
        check::<u64, [u8; 88]>(cap);
        check::<[u64; 4], u64>(cap);
    }
}
