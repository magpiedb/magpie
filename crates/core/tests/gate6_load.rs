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
    // One span with a text of 4 MB that compresses to almost nothing (the same 80 words again and again: each
    // word is new to the cut, so the text is own pieces), and a span that points to it: a block small on disk and
    // large when unpacked.
    let unit = words("big", 80);
    let big = unit.repeat(4_000_000 / unit.len());
    let one_big = vec![vec![sp("t", "big", 1_000, &big, ""), sp("t", "p", 1_100, &format!("{big}{}", words("p", 20)), "")]];
    // The same trace written in 12 commits: 12 segments (or fewer after merges) hold it, each with its columns.
    let spread: Vec<Vec<Span>> = chat("t", 1_000, 24, 120).chunks(2).map(<[Span]>::to_vec).collect();
    vec![
        Shape { name: "chat of 40 calls", commits: vec![chat40] },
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
                phase_name(seen.over_phase)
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

/// A budget under what the first pass counts: refused, no stored document read, and nothing held over the
/// reservation (the columns of every segment are opened cold).
#[test]
fn a_load_under_its_first_pass_reads_no_document() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let shape = &shapes()[2];
    let d = make("first-pass", shape)?;
    let (r, seen, segments) = measured(&d, 4 << 10)?;
    eprintln!("{segments} segments: {r:?}, {seen:?}");
    assert_eq!((r.outcome, r.docs), ("limit", 0), "refused before a document was read");
    assert!(seen.over <= 0, "held {} bytes over its reservation (phase {})", seen.over, phase_name(seen.over_phase));
    std::fs::remove_dir_all(&d)?;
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
/// traces: one with a text of 4 MB that compresses to almost nothing (its block of the doc store is 4 MB unpacked),
/// one chat. A store with pieces off gets the same calls: every answer is the same.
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
