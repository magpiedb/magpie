//! `get_trace` with `Options::pieces` on needs about as much memory as with pieces off (D611, F159): the most bytes
//! that the call has allocated at one time, on the same spans, with the same answer.
//!
//! The allocator counts the thread that asks, and only while it asks: the store is open for reads only, and
//! `get_trace` reads its documents on the thread of the caller. It counts what the program asked for; a block that
//! grows counts by its growth.
//!
//! The table of F159, one JSON line for each store, with the other reads of big answers:
//! `TRACE_SPANS=100000 cargo test --release -p magpiedb --test trace_memory -- --nocapture` (`TRACE_ONLY=Twice`: one
//! trace). With `TRACE_SPANS` the answers are checked and the bytes are not: the test without it checks both. With
//! 100,000 spans `Twice` and `OwnersLast` have no pointer (see `pieces_kept`): take 25,000 for these two.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::Path;

use magpiedb::*;

struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The bytes allocated now, the most at one time, and all that was asked for, since the count began.
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static ALL: Cell<usize> = const { Cell::new(0) };
}

fn change(asked: usize, by: isize) {
    if ON.try_with(Cell::get).unwrap_or(false) {
        LIVE.set(LIVE.get() + by);
        PEAK.set(PEAK.get().max(LIVE.get()));
        ALL.set(ALL.get() + asked);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        change(layout.size(), layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        change(0, -(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        change(new_size, new_size as isize - layout.size() as isize);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// What `f` gives, the most bytes it had at one time, and all the bytes it asked for.
fn count<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    for x in [&LIVE, &PEAK] {
        x.set(0);
    }
    ALL.set(0);
    ON.set(true);
    let out = f();
    ON.set(false);
    (out, PEAK.get().max(0) as usize, ALL.get())
}

/// The next number of a made-up row (xorshift).
fn next(mut x: u64) -> u64 {
    x ^= x << 13;
    x ^= x >> 7;
    x ^ (x << 17)
}

/// About `bytes` of words from a small list, as many other spans have them too: message `n`.
fn common(bytes: usize, n: u64) -> String {
    const WORDS: [&str; 12] = ["refund ", "order ", "customer ", "invoice ", "search ", "query ", "agent ", "latency ", "retry ", "timeout ", "payment ", "ticket "];
    let mut s = format!("u{n} ");
    let mut x = (n % 16 + 1).wrapping_mul(0x9E3779B97F4A7C15);
    while s.len() < bytes {
        x = next(x);
        s.push_str(WORDS[(x % 12) as usize]);
    }
    s + "\n"
}

/// About `bytes` of words that no other message has: message `n`.
fn own(bytes: usize, n: u64) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes + 16);
    let mut x = (n + 1).wrapping_mul(0x9E3779B97F4A7C15);
    while s.len() < bytes {
        x = next(x);
        let _ = write!(s, "{:x} ", x >> 24);
    }
    s
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Trace {
    /// Each span sends the message of its parent again, then its own.
    Repeated,
    /// Every text is new, but that of the last span: the text of the first one again.
    OnePointer,
    /// Every text is in two spans (an agent and the model call in it): each piece is one that another span needs.
    Twice,
    /// The same, and the first of each two spans is written again at the end: the owner comes after its user.
    OwnersLast,
    /// No text is in two spans.
    New,
    /// A chat: each span sends every message before it again.
    Chat,
    /// Few spans, 1 MB of text in each, and each text in two spans.
    BigTexts,
}

fn span(t: Trace, n: u64, i: u64, ended: bool) -> Span {
    let mut s = Span::new("big", format!("s{i:06}"), "model_generation", 1_700_000_500_000 + (i / 2) as i64);
    s.parent_span_id = (i > 0).then(|| format!("s{:06}", (i - 1) / 4));
    (s.name, s.user_id, s.model) = (format!("step{}", i % 7), Some("user1".into()), Some("gpt-x".into()));
    s.input = match t {
        Trace::Repeated if i > 0 => common(2048, (i - 1) / 4) + &common(2048, i),
        Trace::Repeated => common(2048, i),
        Trace::Twice | Trace::OwnersLast => own(4096, i / 2),
        Trace::OnePointer if i == n - 1 => own(4096, 0),
        Trace::OnePointer | Trace::New => own(4096, i),
        Trace::Chat => (0..=i).map(|k| own(700, k)).collect(),
        Trace::BigTexts => own(1 << 20, i / 2),
    };
    if ended {
        (s.ended_at, s.output) = (Some(s.started_at + 5), format!("result {i}"));
    }
    s
}

/// As a live agent writes it: batches of 100 by `upsert`, every 4th span when it starts and again when it ends.
fn write(dir: &Path, pieces: bool, t: Trace, n: u64) -> Result<()> {
    let st = Store::open(dir, Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let mut open: Vec<u64> = Vec::new();
    for b in 0..n.div_ceil(100) {
        let mut spans: Vec<Span> = open.drain(..).map(|i| span(t, n, i, true)).collect();
        for i in b * 100..((b + 1) * 100).min(n) {
            let last = t == Trace::OwnersLast && i % 2 == 0;
            spans.push(span(t, n, i, i % 4 != 0 && !last));
            if i % 4 == 0 && !last {
                open.push(i);
            }
        }
        st.upsert(spans)?;
        if b % 5 == 4 {
            st.commit()?;
        }
    }
    st.upsert(open.drain(..).map(|i| span(t, n, i, true)).collect::<Vec<_>>())?;
    st.commit()?;
    if t == Trace::OwnersLast {
        st.upsert((0..n).step_by(2).map(|i| span(t, n, i, true)).collect::<Vec<_>>())?;
    }
    st.close()
}

/// The answers that are read in other ways, each with the most bytes it had at one time: `get_span` of the last span,
/// the export, a page of 1,000 spans with previews of 3,000 characters, the diff of the trace with itself.
fn others(st: &Store, n: u64) -> Result<[usize; 4]> {
    let one = count(|| st.get_span("big", &format!("s{:06}", n - 1)).map(|s| s.map(|s| s.input.len())));
    assert!(one.0?.is_some());
    let export = count(|| -> Result<usize> {
        let mut bytes = 0;
        for chunk in st.export(&ExportQuery::default())? {
            bytes += chunk?.len();
        }
        Ok(bytes)
    });
    assert!(export.0? > 0);
    let page = count(|| st.search_query(&SearchQuery { limit: 1_000, preview_chars: Some(3_000), ..Default::default() }).map(|p| p.spans.len()));
    assert_eq!(page.0? as u64, n.min(1_000));
    let diff = count(|| st.diff_traces(&DiffQuery { a: "big".into(), b: "big".into(), max_steps: Some(2_000), ..Default::default() }).map(|_| ()));
    diff.0?;
    Ok([one.1, export.1, page.1, diff.1])
}

/// One trace, written with pieces off and on, and read back.
fn check(t: Trace, big: Option<u64>) -> Result<()> {
    let n = match t {
        Trace::Chat => 100,
        Trace::BigTexts => 8,
        _ => big.unwrap_or(4_000),
    };
    let mut bytes = Vec::new();
    for pieces in [false, true] {
        magpiedb::testing::CUT_ALL.set(true); // a trace with pieces, whatever repeats in it
        let dir = std::env::temp_dir().join(format!("magpie-trace-memory-{t:?}-{pieces}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir, pieces, t, n)?;
        let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
        testing::TRACE_KEPT.set(0);
        let (spans, peak, asked) = count(|| st.get_trace("big"));
        let (spans, kept) = (spans?, testing::TRACE_KEPT.get());
        assert_eq!(spans.len() as u64, n);
        for (i, s) in spans.iter().enumerate() {
            assert!(*s == span(t, n, i as u64, true), "{t:?}, pieces {pieces}: span {i} is not what was written");
        }
        let text: usize = spans.iter().map(|s| s.input.len() + s.output.len()).sum();
        let room: usize = spans.iter().map(|s| s.input.capacity() + s.output.capacity()).sum();
        assert!(big.is_some() || room == text, "{t:?}, pieces {pieces}: texts of {text} bytes in strings of {room}");
        assert!(big.is_some() || (kept > 0) == (pieces && t != Trace::New), "{t:?}, pieces {pieces}: {kept} pieces kept for other documents");
        drop(spans);
        let mut row = serde_json::json!({"trace": format!("{t:?}"), "spans": n, "pieces": pieces, "text_bytes": text, "strings_bytes": room, "peak_bytes": peak, "asked_bytes": asked, "pieces_kept": kept});
        if big.is_some() {
            let [one, export, page, diff] = others(&st, n)?;
            row["other_peaks"] = serde_json::json!({"get_span": one, "export": export, "page_of_1000_previews": page, "diff": diff});
        }
        eprintln!("{row}");
        bytes.push((peak, asked));
        drop(st);
        std::fs::remove_dir_all(&dir)?;
    }
    if big.is_none() {
        let [(off, off_asked), (on, on_asked)] = bytes[..] else { unreachable!("a store with pieces off and one with pieces on") };
        // Before D611: 1.34 to 2.08 times (but Chat); now 1.09 at most (OwnersLast).
        assert!(on * 5 <= off * 6, "{t:?}: get_trace took {on} bytes with pieces and {off} without");
        // The same for all the bytes that it asked for, also those that it let go: 1.58 before, 1.22 now (Repeated).
        assert!(on_asked * 10 <= off_asked * 13, "{t:?}: get_trace asked for {on_asked} bytes with pieces and {off_asked} without");
    }
    Ok(())
}

#[test]
fn get_trace_with_pieces_needs_the_memory_of_the_answer() -> Result<()> {
    let big: Option<u64> = std::env::var("TRACE_SPANS").ok().map(|v| v.parse().unwrap());
    let only = std::env::var("TRACE_ONLY").ok();
    let mut traces = vec![Trace::Repeated, Trace::OnePointer, Trace::Twice, Trace::OwnersLast, Trace::New, Trace::Chat, Trace::BigTexts];
    traces.retain(|t| only.as_ref().is_none_or(|o| *o == format!("{t:?}")));
    // Side by side (each thread counts for itself), but the big ones: they take about 1 GB each.
    for some in traces.chunks(if big.is_some() { 1 } else { 7 }) {
        std::thread::scope(|s| {
            let runs: Vec<_> = some.iter().map(|t| s.spawn(move || check(*t, big))).collect();
            runs.into_iter().try_for_each(|r| r.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        })?;
    }
    Ok(())
}
