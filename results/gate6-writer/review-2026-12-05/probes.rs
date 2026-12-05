//! Review probes of gate 6 steps 1 and 2 (reviewer: Fable; not part of the branch; kept in the notes folder).
//! Counts only: no time here is a result (a busy machine); the elapsed seconds are printed for information.

mod gate6_support;

use std::alloc::{GlobalAlloc, Layout};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::Mutex;

use gate6_support::{mark, seen, Recorder};
use magpiedb::piece_memory::{self as pm, Account, BMap, BString, BVec, Phase, Why};
use magpiedb::*;

/// The recorder of the branch, and a count of the large blocks (1 MiB or more) that are asked for.
struct Count;
static BIG: AtomicU64 = AtomicU64::new(0);
static BIG_BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.size() >= 1 << 20 {
            BIG.fetch_add(1, Relaxed);
            BIG_BYTES.fetch_add(l.size(), Relaxed);
        }
        unsafe { Recorder.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if l.size() >= 1 << 20 {
            BIG.fetch_add(1, Relaxed);
            BIG_BYTES.fetch_add(l.size(), Relaxed);
        }
        unsafe { Recorder.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { Recorder.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n >= 1 << 20 {
            BIG.fetch_add(1, Relaxed);
            BIG_BYTES.fetch_add(n, Relaxed);
        }
        unsafe { Recorder.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Count = Count;

static ONE: Mutex<()> = Mutex::new(());
fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

const TEST: usize = Phase::Test as usize;

/// R1. `BMap::insert` (and `insert_forced`) of a key that is in the map already, when the map is full: std's
/// `HashMap::insert` reserves room for one more item before it looks for the key, so the table doubles. No charge is
/// made, `late` stays 0, and the map's own count (`made`, `bytes`) no longer says what it holds.
#[test]
fn r1_an_insert_of_an_existing_key_into_a_full_map_grows_it_with_no_charge() {
    let _one = one();
    for forced in [false, true] {
        let acc = Account::new("r1", Phase::Test, usize::MAX);
        let _in = pm::enter(Phase::Test);
        let mut m: BMap<i64, [u8; 224]> = BMap::with_room(&acc, 16, Why::Test).unwrap();
        let cap = m.capacity();
        for k in 0..cap as i64 {
            m.insert(k, [0; 224], Why::Test).unwrap();
        }
        assert_eq!((m.len(), m.capacity()), (cap, cap), "the map is full, and it did not grow while it filled");
        mark();
        let before = (m.capacity(), m.bytes(), acc.reserved(), acc.late(), acc.forced());
        assert!(seen().over[TEST] <= 0 || seen().over[TEST] == isize::MIN);
        if forced {
            m.insert_forced(3, [1; 224]); // `Tables::make_plain` of an hour that has a table
        } else {
            m.insert(3, [1; 224], Why::Test).unwrap();
        }
        let s = seen();
        let after = (m.capacity(), m.bytes(), acc.reserved(), acc.late(), acc.forced());
        eprintln!(
            "R1 forced={forced}: (capacity, charged bytes, account reserved, late, forced) before {before:?} after {after:?}; the recorder: {} bytes of the phase in use, over the reservation by {}",
            s.ph_live[TEST], s.over[TEST]
        );
        assert_eq!(m.len(), cap, "no new key");
        // What the branch claims: no growth without a charge. What happens:
        assert!(after.0 > before.0, "std grew the table");
        assert_eq!((after.1, after.2, after.3, after.4), (before.1, before.2, before.3, before.4), "and nothing was charged, late or forced");
        assert!(s.over[TEST] > 0, "the phase holds more than its account reserves");
    }
}

/// R2a. The growth rule of `BVec` and `BString` when twice the room is refused: exactly the room needed. From there
/// on every push makes a whole new buffer and copies the old one, until the account refuses that too.
#[test]
fn r2a_a_buffer_near_the_limit_is_made_again_for_every_item() {
    let _one = one();
    // The account has room for the buffer and a second one of the same size, not for one of twice the size.
    let acc = Account::new("r2a", Phase::Test, 5 << 20);
    let mut v: BVec<u64> = BVec::new(&acc);
    let (mut pushed, mut copied) = (0u64, 0u64);
    let granted = |a: &Account| a.granted();
    // Fill to 2 MiB by doubling.
    while v.capacity() < (2 << 20) / 8 {
        v.room(1, Why::Test).unwrap();
        v.push(pushed);
        pushed += 1;
    }
    while v.len() < v.capacity() {
        v.push(pushed);
        pushed += 1;
    }
    let (g0, len0) = (granted(&acc), v.len());
    // Now twice (4 MiB, with the 2 MiB that exist: 6 MiB) is refused; exactly one more is admitted.
    let mut made = 0u64;
    loop {
        let cap = v.capacity();
        if v.room(1, Why::Test).is_err() {
            break;
        }
        if v.capacity() != cap {
            made += 1;
            copied += v.len() as u64 * 8;
        }
        v.push(pushed);
        pushed += 1;
    }
    eprintln!(
        "R2a: from {len0} items (2 MiB) the buffer took {} more items, and was made again {made} times ({} admissions), {:.1} GB copied; then refused",
        v.len() - len0,
        granted(&acc) - g0,
        copied as f64 / 1e9
    );
    assert_eq!(made as usize, v.len() - len0, "one new buffer for each item");
    let _ = BString::new(&acc);
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-review-g6w-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual(pieces: bool) -> Options {
    Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() }
}

fn open(d: &std::path::Path, o: Options) -> Result<(Store, Option<[std::sync::Arc<Account>; 2]>)> {
    pm::capture(true);
    let st = Store::open(d, o);
    let got = pm::captured();
    pm::capture(false);
    let st = st?;
    let w = got.iter().find(|a| a.name() == "writer").cloned();
    let words = got.iter().find(|a| a.name() == "words").cloned();
    Ok((st, w.zip(words).map(|(w, x)| [w, x])))
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// `n` different words of `len` bytes (lower-case letters and digits) and a space.
fn distinct_words(n: usize, len: usize) -> String {
    let mut s = String::with_capacity((len + 1) * n);
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for i in 0..n {
        let mut x = i as u64 + 36u64.pow(4);
        let mut h = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        for k in 0..len {
            if k < 5 {
                s.push(D[(x % 36) as usize] as char);
                x /= 36;
            } else {
                h ^= h << 13;
                h ^= h >> 7;
                h ^= h << 17;
                s.push(D[(h % 36) as usize] as char);
            }
        }
        s.push(' ');
    }
    s
}

struct Got {
    big: u64,
    big_bytes: usize,
    words_granted: u64,
    words_high: usize,
    own: u64,
    emptied: u64,
    late: u64,
    over: isize,
    secs: f64,
    count: u64,
}

/// One store: `calls` are written one after the other, then a commit. The large blocks asked for from the first
/// write to the end of the commit, and the counts of the word cache.
fn load(tag: &str, words_limit: Option<usize>, calls: &[Vec<Span>], find: &str) -> Result<Got> {
    let d = dir(tag);
    pm::set_test_limit("words", words_limit);
    let got = open(&d, manual(true));
    pm::set_test_limit("words", None);
    let (st, accounts) = got?;
    let [w, x] = accounts.expect("gate 6");
    mark();
    let (b0, y0, t0) = (BIG.load(Relaxed), BIG_BYTES.load(Relaxed), std::time::Instant::now());
    for c in calls {
        st.write(c.clone())?;
    }
    st.commit()?;
    let secs = t0.elapsed().as_secs_f64();
    let s = seen();
    let count = st.count(&Filter { text: Some(Text::words(find)), ..Default::default() })?;
    let out = Got {
        big: BIG.load(Relaxed) - b0,
        big_bytes: BIG_BYTES.load(Relaxed) - y0,
        words_granted: x.granted(),
        words_high: x.high(),
        own: w.notes()[2],
        emptied: w.notes()[4],
        late: w.late() + x.late(),
        over: s.over[Phase::Writer as usize],
        secs,
        count,
    };
    st.close()?;
    assert_eq!((w.reserved(), x.reserved()), (0, 0));
    std::fs::remove_dir_all(&d)?;
    eprintln!(
        "{tag} (words limit {:?}): blocks of 1 MiB or more asked for: {} ({:.2} GB); the word cache: {} admissions, high {}; texts own for room {}, caches emptied {}; late {}, over {}; count of the word {}; {:.1} s (for information)",
        words_limit, out.big, out.big_bytes as f64 / 1e9, out.words_granted, out.words_high, out.own, out.emptied, out.late, out.over, out.count, out.secs
    );
    Ok(out)
}

/// R2b. A store with pieces on gets ONE span whose output is its input (every piece of the output is a pointer, so
/// the plan reads the words of all of them through the word cache): a text of about 2 MB of different words. With
/// the default word cache (16 MiB) and with a large one (the control: the same calls, no pressure).
#[test]
#[ignore = "review probe: minutes of CPU"]
fn r2b_a_text_that_fills_the_word_cache_is_copied_for_every_word() -> Result<()> {
    let _one = one();
    for (tag, n, len) in [("w5", 345_000usize, 5usize), ("w31", 160_000, 31)] {
        let text = distinct_words(n, len);
        let first = text.split(' ').nth(7).unwrap().to_string();
        let calls = vec![vec![sp("big", "s", 1_000, &text, &text)]];
        eprintln!("{tag}: a text of {} bytes, {n} different words of {len} bytes", text.len());
        let control = load(&format!("r2b-{tag}-control"), Some(256 << 20), &calls, &first)?;
        let default = load(&format!("r2b-{tag}-default"), None, &calls, &first)?;
        assert_eq!(control.count, default.count, "the same answer");
        assert_eq!((default.late, control.late), (0, 0));
        eprintln!(
            "{tag}: large blocks: {} with the default word cache, {} with room; bytes {:.2} GB against {:.2} GB",
            default.big, control.big, default.big_bytes as f64 / 1e9, control.big_bytes as f64 / 1e9
        );
    }
    Ok(())
}

/// R2c. The same through the normal path of a chat: call 1 sends a large text (committed), call 2 sends the same
/// text and a question (its pieces are pointers to the text of call 1, loaded or cached).
#[test]
#[ignore = "review probe: minutes of CPU"]
fn r2c_a_chat_that_sends_a_large_text_again() -> Result<()> {
    let _one = one();
    let text = distinct_words(160_000, 31);
    let first = text.split(' ').nth(7).unwrap().to_string();
    let second = format!("{text} and now a question about it");
    let calls = vec![vec![sp("chat", "a", 1_000, &text, "an answer")], vec![sp("chat", "b", 2_000, &second, "another answer")]];
    let control = load("r2c-control", Some(256 << 20), &calls, &first)?;
    let default = load("r2c-default", None, &calls, &first)?;
    assert_eq!(control.count, default.count);
    eprintln!("R2c: large blocks: {} with the default word cache, {} with room; bytes {:.2} GB against {:.2} GB", default.big, control.big, default.big_bytes as f64 / 1e9, control.big_bytes as f64 / 1e9);
    Ok(())
}

/// Made-up words: `n` words with the tag.
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// R3. The commit for room: when the traces of ONE call hold three quarters of W, every call ends with a commit
/// (nothing can be evicted: they are all pending). A small W (the test hook) shows the rule; the numbers scale.
#[test]
fn r3_a_commit_for_room_after_every_call() -> Result<()> {
    let _one = one();
    let d = dir("r3");
    pm::set_test_limit("writer", Some(1 << 20));
    let got = open(&d, manual(true));
    pm::set_test_limit("writer", None);
    let (st, accounts) = got?;
    let [w, _] = accounts.expect("gate 6");
    let traces = 12;
    // Each trace gets about 250 KB of text of its own: its table holds a few hundred entries.
    let mut history: Vec<String> = (0..traces).map(|t| words(&format!("t{t}x"), 25_000)).collect();
    st.write((0..traces).map(|t| sp(&format!("t{t}"), "s0", 1_000, &history[t], "ok")).collect::<Vec<Span>>())?;
    st.commit()?;
    let base = w.notes();
    eprintln!("R3: after the first call and its commit W holds {} of {} ({} traces)", w.reserved(), w.limit(), traces);
    let calls = 25u64;
    for c in 0..calls {
        for (t, h) in history.iter_mut().enumerate() {
            h.push_str(&words(&format!("t{t}c{c}"), 40));
        }
        st.write((0..traces).map(|t| sp(&format!("t{t}"), &format!("s{}", c + 1), 2_000 + c as i64, &history[t], "ok")).collect::<Vec<Span>>())?;
        // The writer is asked for nothing else; wait until it applied the call.
        let _ = st.count(&Filter::default())?;
    }
    st.commit()?;
    let n = w.notes();
    eprintln!(
        "R3: {calls} calls to the same {traces} traces: commits asked for room {}, traces evicted for room {}, loads refused for room {}, tables stopped {}, texts whole for room {}; W {} of {}",
        n[9] - base[9], n[7] - base[7], n[6] - base[6], n[3] - base[3], n[0] - base[0], w.reserved(), w.limit()
    );
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

#[path = "shared/invariants.rs"]
mod invariants;

/// A chat: each call sends its whole history and a new message, and answers (as `tests/gate6_writer.rs`).
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

fn reads(st: &Store) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let text: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    out.push(("export".into(), lines.join("\n")));
    for t in [Text::words("r0q0w3"), Text::phrase("r0q0w5 r0q0w6 r0q0w7"), Text::phrase("r2a1w39 r2q2w0"), Text::contains("4a2w1"), Text::words("changed now"), Text::phrase("no such words")] {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        out.push((format!("count {t:?}"), format!("{:?}", st.count(&f).map_err(|e| e.to_string()))));
        out.push((format!("page {t:?}"), format!("{:?}", st.search_query(&SearchQuery { filter: f.clone(), limit: 1000, preview_chars: Some(300), ..Default::default() }).map_err(|e| e.to_string()))));
    }
    Ok(out)
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()))?;
        } else {
            std::fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// R5. A crash and a replay under pressure: calls that are in the log and not committed (the folder is copied while
/// the store is open) are applied again at the open of the copy, with a tiny W and with W refusing from its k-th
/// admission on. The open must work and every read must be the control's (pieces off, the same calls).
#[test]
fn r5_a_replay_under_pressure_opens_and_answers_the_same() -> Result<()> {
    let _one = one();
    let first: Vec<Span> = (0..6).flat_map(|t| chat(&format!("r{t}"), t as i64 * 100, 4, 40)).collect();
    let more: Vec<Vec<Span>> = vec![
        (0..6).flat_map(|t| chat(&format!("r{t}"), t as i64 * 100, 7, 40).split_off(4)).collect(),
        (6..10).flat_map(|t| chat(&format!("r{t}"), t as i64 * 100, 5, 40)).collect(),
    ];
    let same: Vec<Span> = first.iter().filter(|s| s.span_id.ends_with('3')).cloned().collect();
    let changed: Vec<Span> = first
        .iter()
        .filter(|s| s.span_id.ends_with('2'))
        .map(|s| {
            let mut s = s.clone();
            s.output.push_str(" changed now");
            s
        })
        .collect();
    let calls = |st: &Store| -> Result<()> {
        for b in &more {
            st.write(b.clone())?;
        }
        st.upsert(same.clone())?;
        st.upsert(changed.clone())?;
        st.delete_trace("r1")?;
        st.write(chat("r1", 100, 2, 40))?;
        Ok(())
    };
    // The control: pieces off.
    let dc = dir("r5-control");
    let c = Store::open(&dc, manual(false))?;
    c.write(first.clone())?;
    c.commit()?;
    calls(&c)?;
    c.commit()?;
    let want = reads(&c)?;
    c.close()?;
    std::fs::remove_dir_all(&dc)?;
    // The store that "crashes": the first call committed, the others in the log only.
    let d = dir("r5-live");
    let logged = || Options { durability: Durability::Os, ..manual(true) };
    let (st, _) = open(&d, logged())?;
    st.write(first.clone())?;
    st.commit()?;
    calls(&st)?;
    std::thread::sleep(std::time::Duration::from_millis(500)); // the writer applied them; nothing is committed
    let mut opened = 0;
    let mut notes_all = [0u64; 16];
    for (k, limit) in [(0u64, Some(224usize << 10)), (0, Some(64 << 10)), (1, None), (3, None), (10, None), (40, None), (150, None), (600, None)] {
        let copy = dir(&format!("r5-copy-{k}-{}", limit.unwrap_or(0)));
        copy_dir(&d, &copy).map_err(|e| Error::InvalidQuery(e.to_string()))?;
        pm::set_test_limit("writer", limit);
        if limit.is_some() {
            pm::set_test_limit("words", Some(48 << 10));
        }
        pm::set_test_refusal("writer", (k > 0).then_some((k, 0)));
        let got = open(&copy, logged());
        pm::set_test_limit("writer", None);
        pm::set_test_limit("words", None);
        pm::set_test_refusal("writer", None);
        let (st2, accounts) = got.unwrap_or_else(|e| panic!("the replay with W {limit:?}, refusals from {k}: the store did not open: {e}"));
        let [w, _] = accounts.expect("gate 6");
        w.refuse_from_now(0, 0);
        for (a, n) in notes_all.iter_mut().zip(w.notes()) {
            *a += n;
        }
        invariants::check(&st2).unwrap_or_else(|e| panic!("the replay with W {limit:?}, refusals from {k}: {e}"));
        let got = reads(&st2)?;
        for ((name, a), (_, b)) in got.iter().zip(&want) {
            assert!(a == b, "the replay with W {limit:?}, refusals from {k}: `{name}` differs ({} and {} bytes)", a.len(), b.len());
        }
        eprintln!("R5: replay with W {limit:?}, refusals from {k}: opened, reads the control's; notes {:?}, late {}, W high {}", &w.notes()[..10], w.late(), w.high());
        st2.close()?;
        assert_eq!(w.reserved(), 0);
        // And once more, a plain open of what the replay committed.
        let (st3, _) = open(&copy, logged())?;
        let again = reads(&st3)?;
        for ((name, a), (_, b)) in again.iter().zip(&want) {
            assert!(a == b, "after the replay with W {limit:?}, refusals from {k}, reopened: `{name}` differs");
        }
        st3.close()?;
        std::fs::remove_dir_all(&copy)?;
        opened += 1;
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    eprintln!("R5: {opened} replays under pressure opened and answered as the control; the counts of the budget over all: {notes_all:?}");
    assert!(notes_all[..6].iter().sum::<u64>() > 0, "the pressure did something in a replay: {notes_all:?}");
    Ok(())
}

/// R6. What W reserves for a small trace against what its tables hold: `traces` new traces in one hour, each one
/// span with a text of about 1.5 KB (a few pieces). The bytes of the phase `Writer` in use (the recorder) and the
/// bytes W reserves, after the calls and a commit (only tables are left: the word cache and the plans are gone).
#[test]
fn r6_what_w_reserves_for_a_small_trace() -> Result<()> {
    let _one = one();
    let d = dir("r6");
    let (st, accounts) = open(&d, manual(true))?;
    let [w, x] = accounts.expect("gate 6");
    let base = mark();
    let traces = 4_000usize;
    for chunk in (0..traces).collect::<Vec<_>>().chunks(500) {
        st.write(chunk.iter().map(|t| sp(&format!("small{t}"), "s", 1_000 + *t as i64, &words(&format!("s{t}x"), 150), "ok")).collect::<Vec<Span>>())?;
    }
    st.commit()?;
    let s = seen();
    let writer = Phase::Writer as usize;
    let in_use = s.ph_live[writer] - base.ph_live[writer];
    let pieces = testing::piece_counts(&st);
    eprintln!(
        "R6: {traces} small traces ({} texts planned, {} new pieces): W reserves {} ({} a trace), the phase holds {} ({} a trace): in use / reserved {:.2}; the word cache holds {}",
        pieces[0], pieces[2], w.reserved(), w.reserved() / traces, in_use, in_use as usize / traces, in_use as f64 / w.reserved() as f64, x.reserved()
    );
    eprintln!("R6: at this rate W ({} bytes) is at three quarters with {} such traces", w.limit(), w.limit() / 4 * 3 / (w.reserved() / traces));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
