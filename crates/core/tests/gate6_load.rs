//! Gate 6, step 3 (the gate 6 design, 2.3 and 2.6): the reload of the piece table of a trace (gate 3d, `load.rs`)
//! under a byte budget. A load is refused BEFORE it allocates beyond what it reserved, and it reserves no more than
//! its budget: also for what the reader takes of its own (the columns it opens cold, the block of the doc store it
//! unpacks, the document it decodes).
//!
//! THE MEASURE: this binary has an allocator of its own (`rec`). Every allocation made on a thread while it runs a
//! load (`load_probe::current() != 0`) is tagged with the number of the load, and counts as live until it is freed,
//! on any thread. At each tagged allocation the allocator compares what the load holds with what it reserved at
//! that moment (`load_probe::reserved()`), and keeps the most it went over. Allocations of the C library of zstd
//! (its context) are not seen here: the load reserves them by a number from the source.
//!
//! The tests that measure take `ONE`: one load is measured at a time.

use magpiedb::*;
use std::sync::Mutex;

static ONE: Mutex<()> = Mutex::new(());

mod rec {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, AtomicU64, AtomicUsize, Ordering::Relaxed};

    /// The load measured now (its number << 8, 0: none) and what it holds, its peak, the most it held over what it
    /// reserved, and that phase.
    static GEN: AtomicU64 = AtomicU64::new(0);
    static LIVE: AtomicIsize = AtomicIsize::new(0);
    static PEAK: AtomicIsize = AtomicIsize::new(0);
    static OVER: AtomicIsize = AtomicIsize::new(isize::MIN);
    static OVER_PHASE: AtomicU64 = AtomicU64::new(0);
    static RESERVED_PEAK: AtomicUsize = AtomicUsize::new(0);
    /// Of all loads since `reset`: their count, the most any held, the most any went over (and its phase, its
    /// peak), the most any reserved.
    static LOADS: AtomicU64 = AtomicU64::new(0);
    static ALL_PEAK: AtomicIsize = AtomicIsize::new(0);
    static ALL_OVER: AtomicIsize = AtomicIsize::new(isize::MIN);
    static ALL_OVER_PHASE: AtomicU64 = AtomicU64::new(0);
    static ALL_RESERVED: AtomicUsize = AtomicUsize::new(0);

    fn fold() {
        if GEN.load(Relaxed) == 0 {
            return;
        }
        LOADS.fetch_add(1, Relaxed);
        ALL_PEAK.fetch_max(PEAK.load(Relaxed), Relaxed);
        let over = OVER.load(Relaxed);
        if over > ALL_OVER.load(Relaxed) {
            ALL_OVER.store(over, Relaxed);
            ALL_OVER_PHASE.store(OVER_PHASE.load(Relaxed), Relaxed);
        }
        ALL_RESERVED.fetch_max(RESERVED_PEAK.load(Relaxed), Relaxed);
    }

    fn header(l: &Layout) -> usize {
        l.align().max(16)
    }

    struct Rec;

    unsafe impl GlobalAlloc for Rec {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let h = header(&l);
            let Ok(big) = Layout::from_size_align(l.size() + h, l.align().max(16)) else { return std::ptr::null_mut() };
            let base = unsafe { System.alloc(big) };
            if base.is_null() {
                return base;
            }
            let p = unsafe { base.add(h) };
            let now = magpiedb::load_probe::current();
            let tag = if now == 0 {
                0
            } else {
                let (gen, phase) = (now & !0xff, now & 0xff);
                if GEN.load(Relaxed) != gen {
                    fold();
                    GEN.store(gen, Relaxed);
                    LIVE.store(0, Relaxed);
                    PEAK.store(0, Relaxed);
                    OVER.store(isize::MIN, Relaxed);
                    RESERVED_PEAK.store(0, Relaxed);
                }
                let live = LIVE.fetch_add(l.size() as isize, Relaxed) + l.size() as isize;
                PEAK.fetch_max(live, Relaxed);
                let reserved = magpiedb::load_probe::reserved();
                RESERVED_PEAK.fetch_max(reserved, Relaxed);
                let over = live - reserved as isize;
                if over > OVER.load(Relaxed) {
                    OVER.store(over, Relaxed);
                    OVER_PHASE.store(phase, Relaxed);
                }
                now
            };
            unsafe { (p.sub(8) as *mut u64).write(tag) };
            p
        }

        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            let h = header(&l);
            let tag = unsafe { (p.sub(8) as *const u64).read() };
            if tag != 0 && tag & !0xff == GEN.load(Relaxed) {
                LIVE.fetch_sub(l.size() as isize, Relaxed);
            }
            unsafe { System.dealloc(p.sub(h), Layout::from_size_align_unchecked(l.size() + h, l.align().max(16))) };
        }
    }

    #[global_allocator]
    static REC: Rec = Rec;

    /// What the loads since the last `reset` did.
    #[derive(Debug, Clone, Copy)]
    pub struct Seen {
        pub loads: u64,
        /// The most one load held at once (its own allocations).
        pub peak: isize,
        /// The most one load held over what it had reserved at that moment (<= 0: never over), and the phase.
        pub over: isize,
        pub over_phase: u64,
        /// The most one load reserved.
        pub reserved: usize,
    }

    pub fn reset() {
        GEN.store(0, Relaxed);
        for a in [&LIVE, &PEAK, &ALL_PEAK] {
            a.store(0, Relaxed);
        }
        OVER.store(isize::MIN, Relaxed);
        ALL_OVER.store(isize::MIN, Relaxed);
        RESERVED_PEAK.store(0, Relaxed);
        ALL_RESERVED.store(0, Relaxed);
        LOADS.store(0, Relaxed);
    }

    pub fn seen() -> Seen {
        fold();
        GEN.store(0, Relaxed);
        Seen {
            loads: LOADS.load(Relaxed),
            peak: ALL_PEAK.load(Relaxed),
            over: ALL_OVER.load(Relaxed),
            over_phase: ALL_OVER_PHASE.load(Relaxed),
            reserved: ALL_RESERVED.load(Relaxed),
        }
    }
}

/// The phases of a load (`load.rs`, `probe::set_phase`).
fn phase_name(p: u64) -> &'static str {
    ["none", "open", "first pass", "second pass", "identities", "recipes", "publication"].get(p as usize).copied().unwrap_or("?")
}

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-gate6-load-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Made-up words: `n` words with the tag (the cutter finds many places to cut).
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history and a new message, and answers.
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

/// The shapes of the tests: a trace and the commits it was written in.
struct Shape {
    name: &'static str,
    /// The spans, in commits.
    commits: Vec<Vec<Span>>,
}

fn shapes() -> Vec<Shape> {
    // A chat of 40 calls of 300 words each: its history makes stored documents of up to ~300 KB, blocks of 1 MiB.
    let chat40 = chat("t", 1_000, 40, 300);
    // One span with a text of 4 MB that compresses to almost nothing (the same 80 words again and again), and a
    // span that points to it: blocks of the doc store small on disk and large when unpacked.
    let unit = words("big", 80);
    let big = unit.repeat(4_000_000 / unit.len());
    let one_big = vec![vec![sp("t", "big", 1_000, &big, ""), sp("t", "p", 1_100, &format!("{big}{}", words("p", 20)), "")]];
    // The same trace written in 12 commits: 12 segments (or fewer after merges) hold it, each with its columns.
    let spread: Vec<Vec<Span>> = chat("t", 1_000, 24, 120).chunks(2).map(<[Span]>::to_vec).collect();
    // 40 texts of 200 KB of words that do not repeat (own pieces, stored): 8 MB, blocks of 1 MiB one after another
    // in one segment (a read unpacks a new block while the reader's cached one is still held).
    let own: Vec<Span> = (0..40).map(|i| sp("t", &format!("o{i:02}"), 1_000 + i, &words(&format!("o{i}x"), 20_000), "")).collect();
    vec![
        Shape { name: "chat of 40 calls", commits: vec![chat40] },
        Shape { name: "40 texts of 200 KB", commits: vec![own] },
        Shape { name: "one big text", commits: one_big },
        Shape { name: "12 commits", commits: spread },
    ]
}

/// A store of `shape` (pieces on), closed. Its folder.
fn make(tag: &str, shape: &Shape) -> Result<std::path::PathBuf> {
    let d = dir(tag);
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    for c in &shape.commits {
        st.write(c.clone())?;
        st.commit()?;
    }
    st.close()?;
    Ok(d)
}

/// A load of the trace `t` of the store in `d` under `budget`, on a reader opened just for it (cold: no column, no
/// block of the doc store in its caches), measured.
fn measured(d: &std::path::Path, budget: usize) -> Result<(load_probe::Report, rec::Seen, usize)> {
    let st = Store::open(d, Options { read_only: true, ..Default::default() })?;
    let segments = st.segments()?.iter().filter(|s| s.index == "spans").count();
    rec::reset();
    let r = load_probe::reload(&st, "t", budget);
    let seen = rec::seen();
    drop(st);
    Ok((r, seen, segments))
}

/// THE RULE (failing first on the load of gate 3d): under every budget, from a few KiB to the default 32 MiB, a load
/// never holds more than it has reserved, and never reserves more than its budget. Cold readers: each load opens its
/// own. The budgets are chosen around the shapes: under the first pass, between the counts of phase A and the block
/// of the doc store, and over everything.
#[test]
fn a_load_never_holds_more_than_it_reserved() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut failed = Vec::new();
    for (k, shape) in shapes().iter().enumerate() {
        let d = make(&format!("budgets-{k}"), shape)?;
        for budget in [16 << 10, 64 << 10, 256 << 10, 1 << 20, 4 << 20, 32 << 20] {
            let (r, seen, segments) = measured(&d, budget)?;
            eprintln!(
                "{:<18} {segments:>2} segments, budget {budget:>9}: {:<6} docs read {:>3}, held at most {:>9}, reserved at most {:>9}, over {:>9} (phase {})",
                shape.name,
                r.outcome,
                r.docs,
                seen.peak,
                seen.reserved,
                seen.over.max(0),
                if seen.over > 0 { phase_name(seen.over_phase) } else { "-" }
            );
            assert!(r.outcome == "loaded" || r.outcome == "limit", "{}: {r:?}", shape.name);
            if seen.over > 0 || seen.reserved > budget {
                failed.push(format!("{} under {budget}: held {} bytes over its reservation (phase {}), reserved {}", shape.name, seen.over, phase_name(seen.over_phase), seen.reserved));
            }
        }
        std::fs::remove_dir_all(&d)?;
    }
    assert!(failed.is_empty(), "loads held more than they reserved:\n{}", failed.join("\n"));
    Ok(())
}

/// Budgets from 192 KiB up, in steps of 2 KiB or 1/32 of the budget, until a load is admitted, then the budget it reserved, one byte
/// less, and one byte more: a load is refused at the step that would pass its budget (the open, the first pass, the
/// second pass, the identities), in that order as the budget grows; a refusal before the identities reads no
/// document; some budget is refused in the first pass, and for some shape after the first pass looked at a span
/// (the room for the projection as it grows, D-g6l-2); the budget a load reserved admits it again, one byte less
/// does not. Never over what it reserved. Cold readers.
#[test]
fn each_budget_is_refused_at_its_step_or_admitted() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut projection = false;
    for (k, shape) in shapes().iter().enumerate() {
        let d = make(&format!("sweep-{k}"), shape)?;
        let (mut last_phase, mut first_pass, mut admitted) = (0u64, false, None);
        let mut budget = 192usize << 10;
        while budget < 32 << 20 {
            let (r, seen, _) = measured(&d, budget)?;
            assert!(seen.over <= 0 && r.reserved_peak <= budget, "{} under {budget}: {r:?} {seen:?}", shape.name);
            if r.outcome == "loaded" {
                admitted = Some(r.reserved_peak);
                break;
            }
            assert_eq!(r.outcome, "limit", "{} under {budget}", shape.name);
            assert!(r.phase >= last_phase, "{} under {budget}: refused in phase {}, a smaller budget got to phase {last_phase}", shape.name, r.phase);
            assert!(r.phase >= 4 || r.docs == 0, "{} under {budget}: a refusal before the identities read {} documents", shape.name, r.docs);
            first_pass |= r.phase == 2;
            projection |= r.phase == 2 && r.visited > 0;
            last_phase = r.phase;
            budget += (2 << 10).max(budget / 32);
        }
        let reserved = admitted.unwrap_or_else(|| panic!("{}: no budget under 32 MiB admits it", shape.name));
        for (budget, want) in [(reserved - 1, "limit"), (reserved, "loaded"), (reserved + 1, "loaded")] {
            let (r, seen, _) = measured(&d, budget)?;
            assert_eq!(r.outcome, want, "{} under {budget} (it reserved {reserved})", shape.name);
            assert!(seen.over <= 0, "{} under {budget}: over by {}", shape.name, seen.over);
        }
        eprintln!("{}: refused up to phase {last_phase}, admitted at {reserved} bytes", shape.name);
        assert!(first_pass, "{}: no budget was refused in the first pass", shape.name);
        std::fs::remove_dir_all(&d)?;
    }
    assert!(projection, "no budget was refused in the first pass after it looked at a span: the projection is not reserved as it grows");
    Ok(())
}

/// The lines of an export, sorted (copies with one start come in no promised order, D144).
fn lines(e: Export) -> Result<String> {
    let text: String = e.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    Ok(lines.join("\n"))
}

/// What a store answers: its export, each trace, and text queries (counts and pages).
fn answers(st: &Store, finds: &[Text]) -> Result<Vec<(String, String)>> {
    let mut out = vec![("export".to_string(), lines(st.export(&ExportQuery::default())?)?)];
    for t in ["t", "u"] {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
    }
    for t in finds {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        out.push((format!("count {t:?}"), format!("{:?}", st.count(&f).map_err(|e| e.to_string()))));
        out.push((format!("page {t:?}"), format!("{:?}", st.search_query(&SearchQuery { filter: f, limit: 1000, preview_chars: Some(300), ..Default::default() }).map_err(|e| e.to_string()))));
    }
    Ok(out)
}

fn same(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes)", a.len(), b.len());
        }
    }
    assert_eq!(got.len(), want.len(), "{when}");
}

/// The writer's loads (gate 3d: the first write of a commit to a trace after a reopen), under the default byte limit
/// and under 512 KiB (`testing::LOAD_LIMITS`): every load holds no more than it reserved, through its publication. Two
/// traces: one with a text of 4 MB that compresses to almost nothing, one chat. A store with pieces off gets the same calls: every answer is the same.
#[test]
fn the_writer_loads_inside_their_reservation() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let unit = words("big", 80);
    let big = unit.repeat(4_000_000 / unit.len());
    let first: Vec<Span> = [sp("t", "big", 1_000, &big, ""), sp("t", "p", 1_100, &format!("{big}{}", words("p", 20)), "")].into_iter().chain(chat("u", 2_000, 12, 200)).collect();
    let again = vec![sp("t", "q", 1_200, &format!("{big}{}", words("q", 20)), ""), sp("u", "c99", 3_000, &words("uq0w", 30), "fresh")];
    let finds = [Text::words("bigw7"), Text::phrase("bigw79 bigw0"), Text::words("qw3"), Text::phrase("uq3w5 uq3w6"), Text::words("fresh")];
    for (limit, name) in [(0u64, "default"), (512 << 10, "512 KiB")] {
        let dirs = [dir(&format!("writer-{name}-on")), dir(&format!("writer-{name}-off"))];
        let opts = |pieces: bool| Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() };
        for (d, pieces) in dirs.iter().zip([true, false]) {
            let st = Store::open(d, opts(pieces))?;
            st.write(first.clone())?;
            st.commit()?;
            st.close()?;
        }
        testing::LOAD_LIMITS.set([0, limit, 0, 0]);
        let stores = [Store::open(&dirs[0], opts(true))?, Store::open(&dirs[1], opts(false))?];
        testing::LOAD_LIMITS.set([0; 4]);
        rec::reset();
        stores[0].upsert(again.clone())?;
        stores[0].commit()?;
        let seen = rec::seen();
        stores[1].upsert(again.clone())?;
        stores[1].commit()?;
        let c = testing::piece_counts(&stores[0]);
        eprintln!("limit {name}: {} loads seen, loaded {}, refused {} (limit) {} (doubt); held at most {}, reserved at most {}, over {} (phase {})", seen.loads, c[24], c[25], c[26], seen.peak, seen.reserved, seen.over.max(0), phase_name(seen.over_phase));
        assert!(c[24] + c[25] + c[26] >= 2, "both traces tried a load: {c:?}");
        assert!(seen.over <= 0, "limit {name}: a load held {} bytes over its reservation (phase {})", seen.over, phase_name(seen.over_phase));
        same(&format!("limit {name}"), &answers(&stores[0], &finds)?, &answers(&stores[1], &finds)?);
        for (st, d) in stores.into_iter().zip(&dirs) {
            st.close()?;
            std::fs::remove_dir_all(d)?;
        }
    }
    Ok(())
}

/// The publication handoff (D-g6l-3): after the writer's loads, the reload sublimit holds nothing (each published
/// lease left it for W, the account of the cache), W holds the published loads while the cache holds them, and gives
/// them back when the cache forgets the traces (a delete).
#[test]
fn a_published_load_leaves_the_sublimit_for_w() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("handoff");
    let opts = Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() };
    let st = Store::open(&d, opts.clone())?;
    for t in 0..3 {
        st.write(chat(&format!("t{t}"), t * 10_000, 10, 120))?;
    }
    st.commit()?;
    st.close()?;
    let st = Store::open(&d, opts)?;
    assert_eq!(testing::reload_accounts(&st), [0; 4], "nothing reserved at open");
    st.upsert((0..3).map(|t| sp(&format!("t{t}"), "new", t * 10_000 + 500, &words(&format!("t{t}n"), 50), "")).collect::<Vec<_>>())?;
    st.commit()?;
    let [w, w_peak, reload, reload_peak] = testing::reload_accounts(&st);
    let c = testing::piece_counts(&st);
    eprintln!("3 loads (loaded {}): W holds {w} (peak {w_peak}), the reload sublimit {reload} (peak {reload_peak})", c[24]);
    assert_eq!(c[24], 3, "three loads: {c:?}");
    assert_eq!(reload, 0, "every published lease left the reload sublimit");
    assert!(w > 0 && reload_peak >= w / 3, "W holds the published loads ({w}); each was reserved in the sublimit first ({reload_peak})");
    st.delete_traces(&DeleteTraces::TraceIds((0..3).map(|t| format!("t{t}")).collect()))?;
    st.commit()?;
    assert_eq!(testing::reload_accounts(&st)[0], 0, "the cache forgot the deleted traces: their leases went with them");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A string of a column of facts over `MAX_TERM` (a tag of 64 KiB: a rare input, D-g6l-7): the load is refused (in
/// its first pass, before any document is read). It reads that string before it can see its length: what it held over
/// its reservation then is printed, not asserted (the known limit).
#[test]
fn a_string_over_its_limit_refuses_the_load() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut spans = chat("t", 1_000, 6, 120);
    spans[3].tags = vec!["x".repeat(64 << 10)];
    let d = make("long-tag", &Shape { name: "a long tag", commits: vec![spans] })?;
    let (r, seen, _) = measured(&d, 32 << 20)?;
    eprintln!("a tag of 64 KiB: {r:?}; held {} over its reservation", seen.over.max(0));
    assert_eq!((r.outcome, r.docs, r.phase), ("limit", 0, 2), "refused in the first pass");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A span line of the bench's data sets (`bench/magpie/src/main.rs` `In`, `to_span`: the complete version).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct In {
    trace_id: String,
    user_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    name: String,
    span_type: String,
    model: Option<String>,
    started_at: i64,
    ended_at: i64,
    input_tokens: u64,
    output_tokens: u64,
    error: Option<String>,
    input: String,
    output: String,
}

fn to_span(i: In) -> Span {
    let mut s = Span::new(i.trace_id, i.span_id, i.span_type, i.started_at);
    (s.parent_span_id, s.name, s.model, s.user_id, s.input) = (i.parent_span_id, i.name, i.model, Some(i.user_id), i.input);
    (s.ended_at, s.input_tokens, s.output_tokens, s.error, s.output) = (Some(i.ended_at), i.input_tokens, i.output_tokens, i.error, i.output);
    s
}

/// The lines of `spans.ndjson` in time order (`magpie-bench reimport`: D53, the calls of `magpie-server import`):
/// (start, offset, length) of each line, sorted by start; the lines are read again by offset (the data set is not
/// held in memory).
fn time_order(file: &std::path::Path) -> Result<Vec<(i64, u64, u32)>> {
    use std::io::BufRead;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct At {
        started_at: i64,
    }
    let mut r = std::io::BufReader::with_capacity(8 << 20, std::fs::File::open(file)?);
    let (mut out, mut at, mut line) = (Vec::new(), 0u64, String::new());
    loop {
        line.clear();
        let n = r.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let a: At = serde_json::from_str(&line).expect("a span line");
        out.push((a.started_at, at, n as u32));
        at += n as u64;
    }
    out.sort_by_key(|x| x.0);
    Ok(out)
}

/// A hash of an export that does not depend on the order of its lines: the count, and the sum and the xor of the
/// SHA-256 (first 16 bytes) of each line.
fn export_hash(st: &Store) -> Result<(u64, u128, u128)> {
    let (mut n, mut sum, mut xor) = (0u64, 0u128, 0u128);
    for chunk in st.export(&ExportQuery::default())? {
        for line in chunk?.lines() {
            let d = ring::digest::digest(&ring::digest::SHA256, line.as_bytes());
            let h = u128::from_le_bytes(d.as_ref()[..16].try_into().unwrap());
            (n, sum, xor) = (n + 1, sum.wrapping_add(h), xor ^ h);
        }
    }
    Ok((n, sum, xor))
}

/// REAL DATA, the gate 3d scenarios of F79 (`magpie-bench reimport`): every span of the data set upserted in time
/// order in batches of 1,000 (pieces on), the store closed and opened again, and every span again: a second import,
/// where every trace loads. With the allocator of this file: EVERY load of the second import holds no more than it
/// reserved, through its publication. A store with pieces off gets the same calls: the same export (a hash of its
/// lines), the same counts for words taken from the data at run time (not printed). Prints counts only.
///
/// `MAGPIE_G6_DATA=<data/small or data/real-lmcache> cargo test --release -p magpiedb --test gate6_load real_data -- --ignored --nocapture`
#[test]
#[ignore]
fn real_data_reopen_and_second_import() -> Result<()> {
    use std::os::unix::fs::FileExt;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::path::PathBuf::from(std::env::var("MAGPIE_G6_DATA").expect("MAGPIE_G6_DATA: a data folder with spans.ndjson"));
    let file = data.join("spans.ndjson");
    let order = time_order(&file)?;
    let f = std::fs::File::open(&file)?;
    let batch = |from: usize| -> Result<Vec<Span>> {
        order[from..(from + 1_000).min(order.len())]
            .iter()
            .map(|&(_, at, n)| {
                let mut b = vec![0u8; n as usize];
                f.read_exact_at(&mut b, at)?;
                Ok(to_span(serde_json::from_slice(&b).expect("a span line")))
            })
            .collect()
    };
    // Words to count, taken from the data at run time (never printed): the 3rd word of the input of a span in each
    // seventeenth of the spans in time order.
    let mut finds = Vec::new();
    for k in (0..order.len()).step_by((order.len() / 17).max(1)) {
        if let Some(w) = batch(k)?[0].input.split_whitespace().nth(2).filter(|w| w.chars().all(char::is_alphanumeric)) {
            finds.push(Text::words(w));
        }
    }
    let mut results = Vec::new();
    for pieces in [true, false] {
        let d = dir(&format!("real-{}", if pieces { "on" } else { "off" }));
        let opts = Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() };
        let mut seen = None;
        for pass in 0..2 {
            let st = Store::open(&d, opts.clone())?;
            if pass == 1 {
                rec::reset();
            }
            for from in (0..order.len()).step_by(1_000) {
                st.upsert(batch(from)?)?;
            }
            st.commit()?;
            if pass == 1 {
                let s = rec::seen();
                let (c, acc) = (testing::piece_counts(&st), testing::reload_accounts(&st));
                eprintln!(
                    "pieces {pieces}, second import: {} loads seen; loaded {}, refused {} (limit) {} (doubt); documents read {}; rebuilt hours {}; held at most {} bytes, reserved at most {}, over {} (phase {}); W used {} peak {}, reload used {} peak {}",
                    s.loads, c[24], c[25], c[26], c[27], testing::rebuild_counts(&st)[1], s.peak, s.reserved, s.over.max(0), phase_name(s.over_phase), acc[0], acc[1], acc[2], acc[3]
                );
                seen = Some((s, c, acc));
            }
            st.close()?;
        }
        let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
        let counts: Vec<u64> = finds.iter().map(|t| ro.count(&Filter { text: Some(t.clone()), ..Default::default() })).collect::<Result<_>>()?;
        let hash = export_hash(&ro)?;
        eprintln!("pieces {pieces}: {} spans exported, {} word counts", hash.0, counts.len());
        results.push((hash, counts, seen));
        drop(ro);
        std::fs::remove_dir_all(&d)?;
    }
    let (s, c, _) = results[0].2.expect("the second import with pieces on");
    assert!(c[24] > 0 && s.loads >= c[24], "the second import loaded traces: {c:?}");
    assert!(s.over <= 0, "a load held {} bytes over its reservation (phase {})", s.over, phase_name(s.over_phase));
    assert_eq!(results[0].0, results[1].0, "the export with pieces on is the export with pieces off");
    assert_eq!(results[0].1, results[1].1, "the word counts with pieces on are those with pieces off");
    Ok(())
}

/// A load of the trace `trace` of the store in `d` under `budget` (a reader opened for it), measured, and the counts of
/// the store's packed reader before and after it.
fn measured_trace(d: &std::path::Path, trace: &str, budget: usize) -> Result<(load_probe::Report, rec::Seen, [testing::PackedCounts; 2])> {
    let st = Store::open(d, Options { read_only: true, ..Default::default() })?;
    let before = testing::packed_counts(&st);
    rec::reset();
    let r = load_probe::reload(&st, trace, budget);
    let seen = rec::seen();
    let after = testing::packed_counts(&st);
    drop(st);
    Ok((r, seen, [before, after]))
}

/// M1 of the review of `b3fa5b3`: since store 14 the postings (`.idx`) are packed in blocks of 16 KiB (`packed.rs`).
/// The first open of the word list of a reader reads 8 bytes, and the packed reader unpacks a whole block for them; a
/// list over several blocks is put together in a new buffer of its length. One trace of about 450,000 small spans,
/// mixed with 3,000 others, in 2 large segments (its list of documents covers several blocks of each) and 6 small
/// ones (6 more cold word lists). Under every budget the load holds no more than it reserved, and a read of the
/// list was put together from several blocks (the packed reader's own count).
#[test]
fn a_packed_read_is_reserved_before_it_is_made() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("packed");
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, writer_heap_bytes: 1 << 30, indexing_threads: 1, ..Default::default() })?;
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut mine = 0usize;
    for half in 0..2 {
        let mut batch = Vec::with_capacity(20_000);
        for i in half * 300_000..(half + 1) * 300_000usize {
            let r = next();
            batch.push(if r % 4 != 0 {
                mine += 1;
                Span::new("t", format!("s{i:06}"), "tool_call", i as i64)
            } else {
                Span::new(format!("f{}", r % 3_000), format!("s{i:06}"), "tool_call", i as i64)
            });
            if batch.len() == 20_000 {
                st.write(std::mem::take(&mut batch))?;
            }
        }
        st.write(batch)?;
        st.commit()?;
    }
    for k in 0..6 {
        st.write(chat("t", 700_000 + k * 100, 2, 50))?;
        st.commit()?;
    }
    let segments = st.segments()?.iter().filter(|s| s.index == "spans").count();
    st.close()?;
    let (mut assembled, mut failed) = (false, Vec::new());
    for budget in [64usize << 10, 256 << 10, 1 << 20, 32 << 20] {
        let (r, seen, [before, after]) = measured_trace(&d, "t", budget)?;
        eprintln!(
            "{mine} spans of t in {segments} segments, budget {budget:>9}: {:<6} visited {:>6} phase {} | held at most {:>9}, reserved at most {:>9}, over {:>7} (phase {}) | packed blocks unpacked {}, reads put together {}",
            r.outcome,
            r.visited,
            r.phase,
            seen.peak,
            seen.reserved,
            seen.over.max(0),
            if seen.over > 0 { phase_name(seen.over_phase) } else { "-" },
            after.unpacked - before.unpacked,
            after.assembled - before.assembled
        );
        assembled |= after.assembled > before.assembled;
        if seen.over > 0 || r.reserved_peak > budget {
            failed.push(format!("under {budget}: held {} bytes over its reservation (phase {}), reserved {}", seen.over, phase_name(seen.over_phase), r.reserved_peak));
        }
    }
    std::fs::remove_dir_all(&d)?;
    assert!(segments >= 3, "{segments} segments: the shape does not cover several cold word lists");
    assert!(failed.is_empty(), "loads held more than they reserved:\n{}", failed.join("\n"));
    assert!(assembled, "no read of the list was put together from several packed blocks: the shape does not cover a long list");
    Ok(())
}

/// S2 of the review of `b3fa5b3` (its test R1): a long string (a span name, a span id, a tag) of ANOTHER trace in the
/// same block of a column's dictionary as the strings of the loaded trace. The load unpacks that block too, and is
/// not refused when it does not walk to that string. This holds because Tantivy cuts a string of a column at 65,535
/// bytes (`tantivy-stacker-0.27.0/src/shared_arena_hashmap.rs` 312-313; `preflight::COLUMN_STRING`): a Tantivy that
/// stops cutting makes a block of 4 MB, and this test fails.
#[test]
fn a_long_string_of_another_trace_stays_inside_the_reservation() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut failed = Vec::new();
    for which in ["name", "span_id", "tag"] {
        for n in [8usize << 10, 64 << 10, 1 << 20, 4 << 20] {
            let mut spans = chat("t", 1_000, 6, 120);
            for s in spans.iter_mut() {
                s.name = "a-name".to_string();
                s.tags = vec!["a-tag".to_string()];
            }
            let mut other = sp("u", "d-other", 5_000, "hello other", "");
            other.name = "b-name".to_string();
            match which {
                "name" => other.name = format!("b{}", "x".repeat(n)),
                "span_id" => other.span_id = format!("d{}", "x".repeat(n)),
                _ => other.tags = vec![format!("b{}", "x".repeat(n))],
            }
            spans.push(other);
            let d = make(&format!("long-{which}-{n}"), &Shape { name: "long", commits: vec![spans] })?;
            for budget in [700usize << 10, 32 << 20] {
                let (r, seen, _) = measured_trace(&d, "t", budget)?;
                eprintln!(
                    "another trace's {which} of {n:>8} bytes, budget {budget:>9}: {:<6} docs {:>2} phase {} | held at most {:>9}, reserved at most {:>9}, over {:>7}",
                    r.outcome,
                    r.docs,
                    r.phase,
                    seen.peak,
                    seen.reserved,
                    seen.over.max(0)
                );
                assert!(r.outcome == "loaded" || r.outcome == "limit", "{which} {n} under {budget}: {r:?}");
                if seen.over > 0 || r.reserved_peak > budget {
                    failed.push(format!("{which} of {n} bytes under {budget}: over by {} (phase {})", seen.over, phase_name(seen.over_phase)));
                }
            }
            std::fs::remove_dir_all(&d)?;
        }
    }
    assert!(failed.is_empty(), "loads held more than they reserved:\n{}", failed.join("\n"));
    Ok(())
}
