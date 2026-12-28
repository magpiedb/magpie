//! The tight pack, gate 4: pages (ANU-157; docs/pack-design.md sections 7 and 13; docs/agent-pack-pages.md). Only in a
//! build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_pages -- --test-threads=4 --nocapture`
//!
//! Two things are held here. The WORK: a trace opens each of its frames once, a page opens at most one frame for each
//! row and none twice, and the frames that a reader keeps have a limit in bytes. The ANSWERS: pages with cursors over
//! packed and live spans are those of a control store with no pack, byte for byte.
//!
//! The tests print the counts of the tables of docs/agent-pack-pages.md. More seeds: `PACK_PAGES_SEEDS=16..200`.
#![cfg(feature = "test-next-format")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

// ---- the allocator that counts the bytes of the thread that reads (never the whole process: lessons.md) ----

struct Counting;
thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}
fn count(n: i64) {
    let _ = ON.try_with(|on| {
        if on.get() {
            LIVE.with(|l| l.set(l.get() + n));
            PEAK.with(|p| p.set(p.get().max(LIVE.with(Cell::get))));
        }
    });
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        count(new as i64 - l.size() as i64);
        unsafe { System.realloc(p, l, new) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

/// Runs `f`: its answer, and the most bytes that this thread held at once in it.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LIVE.with(|l| l.set(0));
    PEAK.with(|p| p.set(0));
    ON.with(|on| on.set(true));
    let out = f();
    ON.with(|on| on.set(false));
    (out, PEAK.with(Cell::get).max(0) as usize)
}

// ---- stores ----

/// A folder of this test alone, removed when the guard goes.
struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let d = std::env::temp_dir().join(format!("magpie-pack-pages-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rng(u64);
impl Rng {
    fn of(seed: u64) -> Rng {
        Rng(0x9E37_79B9_7F4A_7C15 ^ (seed + 1).wrapping_mul(0xD1B5_4A32_D192_ED03))
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

fn options() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// With 4 threads that build the index: the documents of a pack are dealt out to 4 segments, so their order is not the
/// order of the rows. (With one thread they lie as the rows do, and an order of the reads that is wrong costs nothing.)
fn dealt_out() -> Options {
    Options { indexing_threads: 4, ..options() }
}

/// The frames of the product (64 KiB of new text) with a quick compression: a frame has the same rows at any level.
fn product_shape() -> Shape {
    Shape { level: 3, ..SHAPE }
}

/// Made-up words, about `bytes` of them.
fn words(rng: &mut Rng, bytes: usize) -> String {
    let mut t = String::with_capacity(bytes + 16);
    while t.len() < bytes {
        t.push_str(&format!("w{:05} ", rng.below(100_000)));
        if rng.one_in(60) {
            t.push_str("caf\u{e9} \u{4f60}\u{597d} \u{1f600} ");
        }
    }
    t
}

/// An agent run: each step sends the whole history again and says something new of about `step` bytes, half of it a
/// message of the user and half the answer. Step `i` starts at `at + i * every`.
fn agent_run(rng: &mut Rng, trace: &str, steps: usize, step: usize, at: i64, every: i64) -> Vec<Span> {
    let mut history = words(rng, step);
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("{trace}-s{i:04}"), "model_generation", at + i as i64 * every);
            s.ended_at = Some(s.started_at + 5);
            s.name = format!("step{}", i % 4);
            s.parent_span_id = (i > 0).then(|| format!("{trace}-s0000"));
            history.push_str(&words(rng, step / 2));
            s.input = history.clone();
            s.output = words(rng, step / 2);
            history.push_str(&s.output);
            s
        })
        .collect()
}

/// A run of steps that share nothing, each with `bytes` of text. It lies in a frame for each MiB of it.
fn apart(rng: &mut Rng, trace: &str, steps: i64, bytes: usize, at: i64) -> Vec<Span> {
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("p{i:04}"), "tool_call", at + i * 1000);
            (s.input, s.output) = (words(rng, bytes / 2), words(rng, bytes / 2));
            s
        })
        .collect()
}

/// What a call did in the packs: the frames it unpacked, how many different ones, their plain bytes, the rows it read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Work {
    frames: usize,
    different: usize,
    plain: usize,
    rows: u64,
}

fn work<T>(st: &Store, f: impl FnOnce() -> T) -> (T, Work) {
    let before = (testing::pack_counts(st), testing::pack_unpacked_bytes(st));
    testing::FRAMES_OPENED.set(Some(Vec::new()));
    let out = f();
    let log = testing::FRAMES_OPENED.take().unwrap();
    let after = (testing::pack_counts(st), testing::pack_unpacked_bytes(st));
    let different: BTreeSet<(u64, usize)> = log.iter().map(|(pack, frame, _)| (*pack, *frame)).collect();
    let w = Work { frames: log.len(), different: different.len(), plain: log.iter().map(|x| x.2).sum(), rows: after.0[2] - before.0[2] };
    assert_eq!((w.frames as u64, w.plain as u64), (after.0[1] - before.0[1], after.1 - before.1), "a frame was unpacked on another thread");
    (out, w)
}

/// `PACK_PAGES_ONLY_COUNT=1`: the tests of the counts print and hold nothing, for the counts of a build before this gate.
fn only_count() -> bool {
    std::env::var_os("PACK_PAGES_ONLY_COUNT").is_some()
}

fn show(what: &str, w: Work) {
    println!("| {what} | {} | {} | {} | {} |", w.frames, w.different, w.rows, w.plain);
}

/// (a) One trace: every frame of it is opened once.
#[test]
fn a_trace_opens_each_of_its_frames_once() {
    let dir = Dir::new("trace");
    let st = Store::open(dir.0.join("s"), dealt_out()).unwrap();
    let mut rng = Rng::of(1);
    let sizes = [1usize, 10, 100, 1000];
    let mut all = Vec::new();
    for n in sizes {
        let spans = agent_run(&mut rng, &format!("t{n}"), n, 400, 0, 1000);
        // In several writes: the documents of the trace come from several commits.
        for part in spans.chunks(170) {
            st.write(part.to_vec()).unwrap();
            st.commit().unwrap();
        }
        all.push(spans);
    }
    testing::publish_packs(&st, &sizes.map(|n| format!("t{n}")), Some(product_shape())).unwrap();
    // A trace of several frames: 360 steps that share nothing, 20 KB each. A run is cut at 1 MiB.
    let many = apart(&mut rng, "parts", 360, 20_000, 0);
    st.write(many.clone()).unwrap();
    st.commit().unwrap();
    let done = testing::publish_packs(&st, &["parts".to_string()], Some(product_shape())).unwrap();
    assert_eq!((done.rows as usize, done.over), (many.len(), vec![]));
    all.push(many);
    println!("| read | frames unpacked | different frames | rows read | plain bytes |\n|---|---|---|---|---|");
    let mut works = Vec::new();
    for spans in &all {
        let (got, w) = work(&st, || st.get_trace(&spans[0].trace_id).unwrap());
        show(&format!("get_trace, {} spans ({})", spans.len(), spans[0].trace_id), w);
        assert!(got.len() == spans.len() && got.iter().zip(spans).all(|(g, s)| g.input == s.input && g.output == s.output), "{}: the texts", spans[0].trace_id);
        works.push(w);
    }
    if only_count() {
        return;
    }
    for (spans, w) in all.iter().zip(&works) {
        assert_eq!((w.frames, w.rows), (w.different, spans.len() as u64), "{}: each frame once, each row once", spans[0].trace_id);
    }
    assert!(works[4].frames > 5, "the test needs a trace with several frames: {works:?}");
    st.close().unwrap();
}

/// `traces` runs of `steps` steps. `gap`: ms between the starts of two runs; a step is a second. The runs are packed in
/// `packs` packs, dealt out like cards.
fn packed_store(dir: &Dir, seed: u64, traces: usize, steps: usize, step: usize, gap: i64, packs: usize) -> Store {
    let st = Store::open(dir.0.join("s"), options()).unwrap();
    let mut rng = Rng::of(seed);
    for t in 0..traces {
        st.write(agent_run(&mut rng, &format!("t{t:04}"), steps, step, t as i64 * gap, 1000)).unwrap();
        if t % 50 == 49 {
            st.commit().unwrap();
        }
    }
    st.commit().unwrap();
    for p in 0..packs {
        let ids: Vec<String> = (p..traces).step_by(packs).map(|t| format!("t{t:04}")).collect();
        let done = testing::publish_packs(&st, &ids, Some(product_shape())).unwrap();
        assert_eq!(done.traces.len(), ids.len());
    }
    st
}

/// (b) and (c): a page of 50 spans with previews, and an export of the whole store. The KB in a name are the plain bytes
/// of a run in its pack (its new text; an answer is there twice: as the output, and in the next input). `most`: the most plain bytes that
/// such a page may unpack here; `export`: the most frames that the export may unpack.
#[allow(clippy::too_many_arguments)]
fn page_and_export(name: &str, seed: u64, traces: usize, steps: usize, step: usize, gap: i64, packs: usize, most: usize, export: impl Fn(Work) -> bool) {
    let dir = Dir::new("page");
    let st = packed_store(&dir, seed, traces, steps, step, gap, packs);
    for sort in [Sort::Newest, Sort::Oldest] {
        for n in [200, 1000] {
            let q = SearchQuery { limit: 50, sort, preview_chars: Some(n), ..Default::default() };
            let ((page, w), held) = peak(|| work(&st, || st.search_query(&q).unwrap()));
            show(&format!("page of 50, {sort:?}, {n} characters: {name}, {packs} packs"), w);
            assert!(page.spans.len() == 50 && page.spans.iter().all(|s| s.input_preview.as_ref().unwrap().chars().count() == n));
            if only_count() {
                continue;
            }
            // (The first page opens the packs: their start texts stay in the store.)
            assert!((sort, n) == (Sort::Newest, 200) || held <= testing::KEPT_FRAMES[0] + 2 * MIB, "{name}: a page held {held} bytes");
            assert!(w.frames == w.different && w.frames <= 50, "{name}: a frame opened twice, or more frames than rows: {w:?}");
            assert_eq!(w.rows, 50, "{name}: each row is read once for both previews");
            assert!(w.plain <= most, "{name}: a page unpacked {} bytes", w.plain);
        }
    }
    let ((rows, w), held) = peak(|| work(&st, || st.export(&ExportQuery::default()).unwrap().map(|c| c.unwrap().lines().count()).sum::<usize>()));
    show(&format!("export: {name}, {packs} packs"), w);
    assert_eq!(rows, traces * steps);
    if only_count() {
        return;
    }
    assert!(held <= testing::KEPT_FRAMES[1] + 20 * MIB, "{name}: the export held {held} bytes");
    assert!(export(w), "{name}: the export unpacked {w:?}");
    st.close().unwrap();
}

const MIB: usize = 1 << 20;
/// Every frame of the store once: they fit in what an export keeps.
fn once(w: Work) -> bool {
    w.frames == w.different && w.frames > 100
}

#[test]
fn a_page_and_an_export_of_runs_one_after_the_other_1_pack() {
    page_and_export("400 runs of 30 KB one after the other", 0, 400, 10, 2000, 10_000, 1, 8 * MIB, once);
}
#[test]
fn a_page_and_an_export_of_runs_one_after_the_other_20_packs() {
    page_and_export("400 runs of 30 KB one after the other", 1, 400, 10, 2000, 10_000, 20, 8 * MIB, once);
}
#[test]
fn a_page_and_an_export_of_runs_at_the_same_time_1_pack() {
    page_and_export("400 runs of 30 KB at the same time", 2, 400, 10, 2000, 1, 1, 8 * MIB, once);
}
#[test]
fn a_page_and_an_export_of_runs_at_the_same_time_20_packs() {
    page_and_export("400 runs of 30 KB at the same time", 3, 400, 10, 2000, 1, 20, 8 * MIB, once);
}
#[test]
fn a_page_and_an_export_of_middle_runs_at_the_same_time_20_packs() {
    page_and_export("60 runs of 150 KB at the same time", 4, 60, 20, 5000, 1, 20, 8 * MIB, |w| w.frames == w.different);
}
/// About the new text of an average run of real-swe-smith (1.20 GB in 6,026 traces, docs/FINDINGS.md): over 8 MiB.
#[test]
fn a_page_and_an_export_of_runs_of_200_kb_at_the_same_time_20_packs() {
    page_and_export("60 runs of 200 KB at the same time", 6, 60, 20, 6600, 1, 20, 16 * MIB, |w| w.frames == w.different);
}
/// The case over the 8 MiB of the gate: each of the 50 rows is of another run, and a frame has its whole run (up to
/// 1 MiB). The export keeps fewer frames than there are runs at one time: it opens them again (the page says so).
#[test]
fn a_page_and_an_export_of_large_runs_at_the_same_time() {
    page_and_export("52 runs of 1,200 KB at the same time", 5, 52, 8, 100_000, 1, 4, 80 * MIB, |w| w.frames as u64 <= w.rows);
}

/// An export with more frames at one time than it keeps: 40 runs, each with one frame of 1 MB. Every chunk has rows of
/// all of them, and reads them frame by frame, every second chunk backwards: most frames of a chunk are still kept from
/// the chunk before.
#[test]
fn an_export_with_more_frames_than_it_keeps() {
    let dir = Dir::new("chunk");
    let st = Store::open(dir.0.join("s"), dealt_out()).unwrap();
    let mut rng = Rng::of(15);
    let ids: Vec<String> = (0..40).map(|t| format!("t{t:02}")).collect();
    for (t, id) in ids.iter().enumerate() {
        st.write(apart(&mut rng, id, 250, 4000, t as i64)).unwrap();
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &ids, Some(product_shape())).unwrap();
    let (chunks, w) = work(&st, || st.export(&ExportQuery::default()).unwrap().map(Result::unwrap).count());
    show(&format!("export: 40 runs of 1 MB at the same time, 250 spans each, {chunks} chunks"), w);
    assert!(w.different >= 40 && w.different * (1 << 20) > testing::KEPT_FRAMES[1], "the frames must not all have room: {w:?}");
    // A page of 100 of the same store: 2 or 3 rows of each frame, and the rows of one frame are far apart in the page.
    let (page, p) = work(&st, || st.search_query(&SearchQuery { limit: 100, preview_chars: Some(200), ..Default::default() }).unwrap());
    show("page of 100, Newest, 200 characters: 40 runs of 1 MB at the same time", p);
    assert_eq!(page.spans.len(), 100);
    assert!(only_count() || (p.frames == p.different && p.frames >= 40 && p.rows == 100), "{p:?}");
    // An order that is the same each time opens all 40 for each chunk.
    assert!(only_count() || w.frames <= w.different * chunks / 3, "{w:?} for {chunks} chunks");
    st.close().unwrap();
}

/// The readers of many chosen spans: the spans of a trace by id (MCP), the diff of two runs, a list of traces with
/// previews longer than a summary keeps. Each opens a frame once.
#[test]
fn the_other_lists_open_each_frame_once() {
    let dir = Dir::new("others");
    let st = Store::open(dir.0.join("s"), dealt_out()).unwrap();
    let mut rng = Rng::of(9);
    for t in ["a", "b"] {
        for part in apart(&mut rng, t, 200, 30_000, 0).chunks(40) {
            st.write(part.to_vec()).unwrap();
            st.commit().unwrap();
        }
    }
    // Two runs of one frame are far apart in the list of traces: more frames lie between them than a call keeps.
    for t in 0..120 {
        st.write(agent_run(&mut rng, &format!("t{t:03}"), 3, 10_000, 10_000_000 + t * 31 % 120, 1000)).unwrap();
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &["a".into(), "b".into()], Some(product_shape())).unwrap();
    for p in 0..2 {
        testing::publish_packs(&st, &(0..120).filter(|t| t % 2 == p).map(|t| format!("t{t:03}")).collect::<Vec<_>>(), Some(product_shape())).unwrap();
    }
    println!("| read | frames unpacked | different frames | rows read | plain bytes |\n|---|---|---|---|---|");
    let ids: Vec<String> = (0..200).map(|i| format!("p{i:04}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (_, map) = work(&st, || magpiedb::internals::map_spans(&st, "a", &ids, |s| s.input.len()).unwrap());
    show("map_spans of 200 spans", map);
    let (_, diff) = work(&st, || st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), ..Default::default() }).unwrap());
    show("diff of two runs of 200 spans", diff);
    let q = |n| TraceQuery { limit: 100, preview_chars: Some(n), ..Default::default() };
    let (_, short) = work(&st, || st.find_traces(&q(200)).unwrap());
    show("find_traces, 100 traces, 200 characters", short);
    let (_, long) = work(&st, || st.find_traces(&q(1000)).unwrap());
    show("find_traces, 100 traces, 1000 characters", long);
    if only_count() {
        return;
    }
    assert_eq!(short, Work::default(), "the summaries have the first 200 characters");
    for (what, w) in [("map_spans", map), ("diff", diff), ("find_traces", long)] {
        assert!(w.frames == w.different && w.frames >= 5, "{what}: {w:?}");
    }
    st.close().unwrap();
}

/// The limit of the kept frames, with the allocator. The rows of 56 frames (28 MB) are read in a random
/// order, with several limits. What the reader holds is never over the limit and the texts of one row; or it is one
/// frame alone, when that frame is larger than the limit.
#[test]
fn the_kept_frames_never_hold_more_than_their_limit() {
    let dir = Dir::new("memory");
    let st = Store::open(dir.0.join("s"), options()).unwrap();
    let mut rng = Rng::of(12);
    let mut ids = Vec::new();
    let mut most_text = 0;
    for t in 0..60 {
        // Runs of many sizes, and one with a row of 3 MB: its frame is over the limits below.
        let step = if t == 30 { 3 << 20 } else { 2_000 + rng.below(100_000) };
        let id = format!("t{t:02}");
        let spans = agent_run(&mut rng, &id, if t == 30 { 1 } else { 10 }, step / 2, t, 1000);
        most_text = spans.iter().map(|s| s.input.len() + s.output.len()).max().unwrap().max(most_text);
        st.write(spans).unwrap();
        ids.push(id);
    }
    st.commit().unwrap();
    let rows = u64::from(testing::publish_packs(&st, &ids, Some(product_shape())).unwrap().rows);
    let (pack, ..) = testing::packs(&st)[0];
    let mut order: Vec<(u64, u64)> = (0..2 * rows).map(|_| (pack, rng.next() % rows)).collect();
    testing::read_packed(&st, &order[..1], 0).unwrap(); // the start text and the directory stay in the store
    let mut before = usize::MAX;
    for limit in [0, testing::KEPT_FRAMES[0], 16 * MIB, 200 * MIB] {
        let ((read, w), held) = peak(|| work(&st, || testing::read_packed(&st, &order, limit).unwrap()));
        println!("limit {limit}: held {held} at most, {} frames unpacked, {} different, largest {}", w.frames, w.different, read.1);
        // The text of a row is there twice for a moment (`String` of the output, and the caller's); 64 KiB: the log of
        // this test, the tables of the kept frames.
        assert!(held <= limit.max(read.1) + most_text + (128 << 10), "limit {limit}: held {held}, and the largest frame needs {}", read.1);
        assert!(w.frames <= before, "more room, more frames unpacked");
        before = w.frames;
        if limit == 200 * MIB {
            assert_eq!(w.frames, w.different, "all frames have room: none is unpacked twice");
        } else {
            assert!(w.frames > w.different, "limit {limit} must push frames out, or it tests nothing");
        }
    }
    // Rows in order: one frame is enough.
    order.sort_unstable();
    let (_, w) = work(&st, || testing::read_packed(&st, &order, 0).unwrap());
    assert_eq!(w.frames, w.different);
    st.close().unwrap();
}

/// The same limit in the reads of a call that bring no frames of their own (finding 7 of review/pack-gate4.md): a
/// trace, chosen spans, a diff (the previews of traces and `why` have the same reader, `Texts::new`). Each reads at least 14 MB of frames
/// here. What it holds over its answer: the limit, one frame with its packed bytes, and small things.
#[test]
fn the_reads_of_a_call_keep_4_mib_of_frames() {
    let dir = Dir::new("calls");
    let st = Store::open(dir.0.join("s"), options()).unwrap();
    let mut rng = Rng::of(16);
    for t in ["a", "b"] {
        st.write(apart(&mut rng, t, 700, 20_000, 0)).unwrap();
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &["a".to_string(), "b".to_string()], Some(product_shape())).unwrap();
    st.get_span("a", "p0000").unwrap(); // the start text and the directory stay in the store
    let bound = testing::KEPT_FRAMES[0] + 4 * MIB;
    let ids: Vec<String> = (0..700).map(|i| format!("p{i:04}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let ((texts, w), held) = peak(|| work(&st, || magpiedb::internals::map_spans(&st, "a", &ids, |s| s.input.len() + s.output.len()).unwrap().into_iter().map(Option::unwrap).sum::<usize>()));
    println!("map_spans: held {held}, {w:?}");
    assert!(w.plain > 3 * testing::KEPT_FRAMES[0] && texts > 13_000_000, "the test needs more frames than are kept: {w:?}");
    assert!(held <= bound, "map_spans held {held} bytes");
    // The answer of `get_trace` is every text: what is over it is the reader's.
    let ((got, w), held) = peak(|| work(&st, || st.get_trace("a").unwrap()));
    let answer: usize = got.iter().map(|s| s.input.capacity() + s.output.capacity() + 1024).sum();
    println!("get_trace: held {held}, the answer {answer}, {w:?}");
    assert_eq!(got.len(), 700);
    assert!(held <= answer + bound, "get_trace held {held} bytes, and its answer has {answer}");
    let ((_, w), held) = peak(|| work(&st, || st.diff_traces(&DiffQuery { a: "a".into(), b: "b".into(), ..Default::default() }).unwrap()));
    println!("diff_traces: held {held}, {w:?}");
    assert!(w.plain > 3 * testing::KEPT_FRAMES[0], "the diff reads the frames: {w:?}");
    assert!(held <= bound, "diff_traces held {held} bytes");
    st.close().unwrap();
}

/// The frame used longest ago goes first: with room for two of three frames, A B A C A opens A once.
#[test]
fn the_frame_used_longest_ago_goes_first() {
    let dir = Dir::new("oldest");
    let st = Store::open(dir.0.join("s"), options()).unwrap();
    let mut rng = Rng::of(13);
    for t in 0..3 {
        st.write(agent_run(&mut rng, &format!("t{t}"), 1, 100_000, t, 1000)).unwrap();
    }
    st.commit().unwrap();
    testing::publish_packs(&st, &["t0".into(), "t1".into(), "t2".into()], Some(product_shape())).unwrap();
    let [a, b, c] = [(0, 0), (0, 1), (0, 2)];
    let (one, _) = work(&st, || testing::read_packed(&st, &[a, b, c], 0).unwrap().1);
    // `one` is a frame and its packed bytes. So there is room for two frames, and not for a third one with its packed bytes.
    let limit = 2 * one;
    let frames = |rows: &[(u64, u64)]| work(&st, || testing::read_packed(&st, rows, limit).unwrap()).1.frames;
    assert_eq!(frames(&[a, b, a, b]), 2);
    assert_eq!(frames(&[a, b, a, c, a]), 3, "B was used longest ago");
    assert_eq!(frames(&[a, b, a, c, b]), 4, "B went");
    st.close().unwrap();
}

/// Every page of a query, with its cursor, until the end: the pages of `st` as text.
fn pages(st: &Store, q: &SearchQuery) -> Vec<String> {
    let (mut q, mut out) = (q.clone(), Vec::new());
    loop {
        let page = st.search_query(&q).unwrap();
        out.push(format!("{page:?}"));
        assert!(out.len() < 2000, "a list that never ends");
        match page.next_cursor {
            Some(c) => q.cursor = Some(c),
            None => return out,
        }
    }
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_PAGES_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_PAGES_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..16,
    }
}

/// Pages with cursors over packed and live spans mixed: the pages of the control, byte for byte, the cursors too. With
/// spans written twice (one copy packed, one live, both packed), spans replaced after the pack, several packs, small
/// frames. And a pack that is published between two pages does not change the pages after it.
#[test]
fn pages_over_packed_and_live_spans_are_those_of_the_control() {
    let mut cases = [0usize; 5]; // pages, pages with both kinds, copies, frames, publishes between two pages
    for seed in seeds() {
        let mut rng = Rng::of(100 + seed);
        let dir = Dir::new("mixed");
        let opts = Options { pieces: seed % 3 != 0, ..options() };
        testing::CUT_ALL.set(seed % 2 == 0);
        let [st, control] = ["packed", "control"].map(|d| Store::open(dir.0.join(d), opts.clone()).unwrap());
        let both = |spans: Vec<Span>, again: bool| {
            for s in [&st, &control] {
                if again { s.upsert(spans.clone()) } else { s.write(spans.clone()) }.unwrap();
                s.commit().unwrap();
            }
        };
        let shape = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
        let mut all: Vec<Span> = Vec::new();
        for round in 0..3 {
            for t in 0..4 {
                let (steps, step, at) = (1 + rng.below(9), 100 + rng.below(900), rng.below(6) as i64 * 1000);
                let every = 1 + rng.below(2) as i64 * 999;
                let mut spans = agent_run(&mut rng, &format!("r{round}t{t}"), steps, step, at, every);
                if rng.one_in(3) {
                    spans[0].input.clear();
                }
                if rng.one_in(4) {
                    spans[0].output = "\u{1f600}\u{4f60}caf\u{e9}".repeat(80); // a cut inside a character
                }
                all.extend(spans.clone());
                both(spans, false);
            }
            // Copies with the same start (the copy order decides the page), and spans that are replaced.
            for _ in 0..4 {
                let i = rng.below(all.len());
                let mut s = all[i].clone();
                s.output = words(&mut rng, 200);
                let again = rng.one_in(3);
                cases[2] += usize::from(!again);
                both(vec![s], again);
            }
            let ids: BTreeSet<String> = all.iter().map(|s| s.trace_id.clone()).collect();
            let ids: Vec<String> = ids.into_iter().filter(|_| rng.one_in(2)).collect();
            testing::publish_packs(&st, &ids, Some(shape)).unwrap();
        }
        let rule = testing::pack_rule(&st).unwrap();
        let mixed = rule.packed > 0 && rule.packed < rule.documents;
        let ((), w) = work(&st, || {
            for sort in [Sort::Newest, Sort::Oldest] {
                for (limit, n) in [(1, 7), (3, 200), (7, 0), (7, 201), (50, 1000), (50, 1), (50, 1001), (7, 5000), (50, usize::MAX)] {
                    for filter in [Filter::default(), Filter { trace_id: Some("r1t1".into()), ..Default::default() }, Filter { from: Some(2000), ..Default::default() }] {
                        let q = SearchQuery { filter, sort, limit, preview_chars: Some(n), ..Default::default() };
                        let (got, want) = (pages(&st, &q), pages(&control, &q));
                        assert_eq!(got.len(), want.len(), "seed {seed}, {q:?}: pages");
                        for (page, (g, w)) in got.iter().zip(&want).enumerate() {
                            assert!(g == w, "seed {seed}, page {page} of {q:?}:\n{g}\n{w}");
                        }
                        cases[0] += got.len();
                        cases[1] += if mixed { got.len() } else { 0 };
                    }
                }
            }
        });
        cases[3] += w.frames;
        // The first page, then every trace is packed, then the other pages from its cursor.
        let mut q = SearchQuery { limit: 5, preview_chars: Some(300), ..Default::default() };
        let (first, first_control) = (st.search_query(&q).unwrap(), control.search_query(&q).unwrap());
        assert_eq!(format!("{first:?}"), format!("{first_control:?}"));
        let ids: BTreeSet<String> = all.iter().map(|s| s.trace_id.clone()).collect();
        cases[4] += usize::from(testing::publish_packs(&st, &ids.into_iter().collect::<Vec<_>>(), Some(shape)).unwrap().pack.is_some());
        q.cursor = first.next_cursor;
        assert_eq!(pages(&st, &q), pages(&control, &q), "seed {seed}: the pages after a publish");
        testing::CUT_ALL.set(false);
        st.close().unwrap();
        control.close().unwrap();
    }
    println!("pages {}, of stores with packed and live spans {}, copies {}, frames unpacked {}, packs between two pages {}", cases[0], cases[1], cases[2], cases[3], cases[4]);
    if seeds() == (0..16) {
        assert!(cases[1] > 2000 && cases[2] > 60 && cases[3] > 5000 && cases[4] > 8, "the test lost its cases: {cases:?}");
    }
}

/// A page whose rows are copies (two of each span, in two packs): the copy order reads both copies whole, and the
/// previews are read after it from the frames that were kept. No frame is opened twice.
#[test]
fn the_copies_of_a_page_and_its_previews_share_the_kept_frames() {
    let dir = Dir::new("copies");
    let st = Store::open(dir.0.join("s"), options()).unwrap();
    let mut rng = Rng::of(14);
    for copy in 0..2 {
        for t in 0..20 {
            let mut spans = agent_run(&mut rng, &format!("t{t:02}"), 2, 10_000, t, 1000);
            spans.iter_mut().for_each(|s| s.name = format!("copy{copy}"));
            st.write(spans).unwrap();
        }
        st.commit().unwrap();
        testing::publish_packs(&st, &(0..20).map(|t| format!("t{t:02}")).collect::<Vec<_>>(), Some(product_shape())).unwrap();
    }
    let (page, w) = work(&st, || st.search_query(&SearchQuery { limit: 50, preview_chars: Some(200), ..Default::default() }).unwrap());
    show("page of 50 with two copies of each span", w);
    assert_eq!(page.spans.len(), 50);
    assert!(only_count() || (w.frames == w.different && w.frames > 2), "{w:?}");
    st.close().unwrap();
}
