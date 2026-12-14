//! Gate 6, step 2 (D-g6w-2 to D-g6w-6; the design of gate 6, 2.2): the writer's pieces under a byte budget, W.
//!
//! Every test here has the recorder of `gate6_support` (every block of the process, tagged with the phase of its
//! thread and the kind of thread that made it). The counters are of the process: the tests take one lock and run one
//! at a time.
//!
//! - The F69 cases (the review of D170): one text of 30 MB with five million different words, and many pieces with
//!   few words. Measured as the bytes that the WRITER THREAD holds at its most, a store with pieces against the same
//!   calls with pieces off: they need no hook of the code, so they ran on the code before the fix too, and failed
//!   there (`docs/FINDINGS.md`, F101). Heavy: `--ignored`.
//! - An error inside `apply` keeps no cache of its batch (F69's limits): also through the writer thread alone.
//! - A tiny W: every allocation of the phase `Writer` was reserved before it was made (`over` at most 0), W never
//!   passed its limit, the pressure transitions all happened, and every read is the control's (pieces off), after a
//!   reopen too, with the invariants of pieces holding on what the index says.
//! - A refusal at every reservation of W, one at a time and from there on: no accepted write fails, every read is the
//!   control's, after a reopen too.
//! - Real loads (`small`, `real-lmcache`; `GATE6_REAL`, `--ignored`): the peaks, against W.

mod gate6_support;
#[path = "shared/invariants.rs"]
mod invariants;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use gate6_support::{mark, mb, seen, Recorder, Seen};
use magpiedb::piece_memory::{self as pm, Account, Phase};
use magpiedb::*;

#[global_allocator]
static A: Recorder = Recorder;

static ONE: Mutex<()> = Mutex::new(());

/// W and its word cache (`plan::budget::WRITER_BYTES`, `WORD_BYTES`): the test checks them against the accounts of
/// a store that has them.
const W_BYTES: usize = 128 << 20;
const WORD_BYTES: usize = 16 << 20;
/// What the writer thread may hold more with pieces on than with pieces off, besides W and the documents it makes
/// for the index (counted apart, phase `Docs`): the references of pending spans and the facts of the batch.
const SLACK: isize = 32 << 20;
const WRITER: usize = Phase::Writer as usize;
/// The kind of the writer thread in the recorder.
const WRITER_THREAD: usize = 1;
/// Tantivy's threads (`thrd-tantivy-*`: its indexing threads) and every other thread (the callers of the test,
/// Tantivy's merge threads).
const TANTIVY_THREADS: usize = 2;
const OTHER_THREADS: usize = 0;

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new folder. And every store that this thread opens cuts every long text, also one that nothing repeats: these tests
/// are about what comes after the cut (which texts are cut: `src/seen.rs`, `tests/repeated.rs`).
fn dir(tag: &str) -> PathBuf {
    testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-gate6w-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual(pieces: bool) -> Options {
    Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// The options of the workload of the budget tests: a cache of 40 spans, so that traces leave it at the commits and
/// their next writes load their tables (gate 3d): the load's window and its publication are under W too.
fn small_cache(pieces: bool) -> Options {
    Options { trace_cache_spans: 40, ..manual(pieces) }
}

/// A store opened on this thread, and the accounts its writer made (none in a build before gate 6).
fn open(d: &Path, o: Options) -> Result<(Store, Option<[std::sync::Arc<Account>; 2]>)> {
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

/// The lines of an export, sorted (copies with one start come in no promised order, D144), as one digest and a
/// count: the compare of two exports of many MB without holding both.
fn export_digest(st: &Store) -> Result<(u64, usize, usize)> {
    let mut hashes: Vec<u64> = Vec::new();
    let mut bytes = 0;
    for chunk in st.export(&ExportQuery::default())? {
        let chunk = chunk?;
        bytes += chunk.len();
        hashes.extend(chunk.lines().map(fnv));
    }
    hashes.sort_unstable();
    let digest = hashes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ x).wrapping_mul(0x0000_0100_0000_01b3));
    Ok((digest, hashes.len(), bytes))
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// What one load of a case did: the writer thread's most (from the mark), the same without the documents it made
/// for the index (phase `Docs`) and of those documents alone, the process's most, and, in a build with gate 6, W's
/// high water, the most by which the phase `Writer` passed its reservation, W's late charges and the counts of the
/// budget.
///
/// The documents are counted apart because how many of them are in use at once depends on the speed of Tantivy's
/// threads, which free them when they have indexed them: with pieces on the writer thread makes them (`put_texts`),
/// with pieces off the caller's thread does. With them, the writer thread's most in `f69_many_pieces_with_few_words`
/// went from 128.6 to 298.6 MB over 12 runs on three commits with the same W high water, 181.2 to 298.6 MB over the 4
/// runs of one commit, on a busy machine (`results/gate6-writer/review-fix-f69-repeat.txt`).
#[derive(Debug)]
struct Load {
    writer_peak: isize,
    pieces_peak: isize,
    docs_peak: isize,
    process_peak: isize,
    /// The most of the blocks that Tantivy's threads made, and of the blocks of every other thread (the callers:
    /// the texts and, with pieces off, the documents).
    tantivy_peak: isize,
    others_peak: isize,
    w_high: Option<usize>,
    words_high: Option<usize>,
    over: isize,
    late: u64,
    notes: Vec<u64>,
    export: (u64, usize, usize),
    counts: Vec<usize>,
}

/// One load of a case in a fresh store: `write` makes its calls, then a commit; then the reads to compare.
fn load(tag: &str, pieces: bool, write: &dyn Fn(&Store) -> Result<()>, finds: &[Text]) -> Result<Load> {
    let d = dir(&format!("{tag}-{}", if pieces { "on" } else { "off" }));
    let (st, accounts) = open(&d, manual(pieces))?;
    if let Some([w, _]) = &accounts {
        assert_eq!(w.limit(), W_BYTES, "the test's W is the writer's");
    }
    let base = mark();
    write(&st)?;
    st.commit()?;
    let s = seen();
    let run = |s: &Seen, base: &Seen| Load {
        writer_peak: s.th_peak[WRITER_THREAD] - base.th_live[WRITER_THREAD],
        pieces_peak: s.th_nd_peak[WRITER_THREAD] - base.th_nd_live[WRITER_THREAD],
        docs_peak: s.th_d_peak[WRITER_THREAD] - base.th_d_live[WRITER_THREAD],
        process_peak: s.peak - base.live,
        tantivy_peak: s.th_peak[TANTIVY_THREADS] - base.th_live[TANTIVY_THREADS],
        others_peak: s.th_peak[OTHER_THREADS] - base.th_live[OTHER_THREADS],
        w_high: accounts.as_ref().map(|[w, _]| w.high()),
        words_high: accounts.as_ref().map(|[_, x]| x.high()),
        over: s.over[WRITER],
        late: accounts.as_ref().map_or(0, |[w, x]| w.late() + x.late()),
        notes: accounts.as_ref().map_or(vec![], |[w, _]| w.notes().to_vec()),
        export: (0, 0, 0),
        counts: vec![],
    };
    let mut out = run(&s, &base);
    out.export = export_digest(&st)?;
    out.counts = finds.iter().map(|t| st.count(&Filter { text: Some(t.clone()), ..Default::default() }).map(|n| n as usize)).collect::<Result<_>>()?;
    st.close()?;
    if let Some([w, x]) = &accounts {
        assert_eq!((w.reserved(), x.reserved()), (0, 0), "{tag}: every byte of W went back when the store closed");
    }
    std::fs::remove_dir_all(&d)?;
    eprintln!(
        "{tag} pieces {pieces}: writer thread {} MB at its most ({} MB without the documents for the index, {} MB of them), process {} MB (the blocks of Tantivy's threads {} MB at their most, of the other threads {} MB), W high {:?}, words high {:?}, over {}, late {}, notes {:?}, export {:?}, counts {:?}",
        mb(out.writer_peak as f64),
        mb(out.pieces_peak as f64),
        mb(out.docs_peak as f64),
        mb(out.process_peak as f64),
        mb(out.tantivy_peak as f64),
        mb(out.others_peak as f64),
        out.w_high,
        out.words_high,
        out.over,
        out.late,
        out.notes,
        out.export,
        out.counts
    );
    Ok(out)
}

/// The F69 assertion: with pieces on, the writer thread holds at most W (and the slack) more than with pieces off,
/// besides the documents it makes for the index (`Load`); the answers and the export are the same; in a build with
/// gate 6, every allocation of its pieces was reserved before it was made, and W and its word cache stayed in their
/// limits.
fn within_w(case: &str, on: &Load, off: &Load) {
    assert_eq!((on.export, &on.counts), (off.export, &off.counts), "{case}: the export and the answers with pieces on are those with pieces off");
    let more = on.pieces_peak - off.pieces_peak;
    assert!(
        more <= W_BYTES as isize + SLACK,
        "{case}: with pieces on the writer thread held {} MB more than with pieces off (the documents for the index apart), over W ({} MB) and the slack ({} MB)",
        mb(more as f64),
        mb(W_BYTES as f64),
        mb(SLACK as f64)
    );
    if let (Some(w), Some(x)) = (on.w_high, on.words_high) {
        assert!(w <= W_BYTES && x <= WORD_BYTES, "{case}: W {w} and the words {x} stay in their limits");
        assert!(on.over <= 0, "{case}: an allocation of the writer's pieces took them {} bytes over what W reserved", on.over);
        assert_eq!(on.late, 0, "{case}: no buffer came out larger than its charge");
    }
}

/// `n` different words of 5 bytes and a space (base 36 from 36^4 on): 6n bytes.
fn distinct_words(n: usize) -> String {
    let mut s = String::with_capacity(6 * n);
    const D: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for i in 0..n {
        let mut x = i + 36usize.pow(4);
        let mut w = [0u8; 5];
        for k in (0..5).rev() {
            w[k] = D[x % 36];
            x /= 36;
        }
        s.push_str(std::str::from_utf8(&w).unwrap());
        s.push(' ');
    }
    s
}

/// F69, case 1 (the review of D170: 629 MB of live allocations of the word cache): one span whose input is a text of
/// 30 MB with five million different words, and whose output is the same text: every piece of the output is a
/// pointer, and the plan of the output reads the words of all of them.
#[test]
#[ignore = "heavy: 2 x 60 MB of text with 5 million words; run with --ignored"]
fn f69_one_text_of_five_million_words() -> Result<()> {
    let _one = one();
    let text = distinct_words(5_000_000);
    assert_eq!(text.len(), 30_000_000);
    let write = |st: &Store| st.write(vec![sp("big", "s", 1_000, &text, &text)]).map(|_| ());
    let finds = [Text::words("100000"), Text::phrase("100001 100002 100003"), Text::words("2zzzz"), Text::phrase("no such words")];
    let off = load("f69-one", false, &write, &finds)?;
    let on = load("f69-one", true, &write, &finds)?;
    within_w("one text of five million words", &on, &off);
    Ok(())
}

/// A marker of short words whose last 32 bytes the cutter's hash cuts after (its top bits zero): a piece of a text
/// made of a filler of 230 bytes and this marker ends at the marker. Found by asking the cutter itself.
fn marker() -> String {
    let filler = |seed: u64, bytes: usize| {
        let mut x = seed | 1;
        let mut s = String::new();
        while s.len() < bytes {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            s.push_str(&format!("k{} ", x % 24));
        }
        s
    };
    let before = filler(7, 260);
    let after = filler(9, 400);
    for seed in 1..1_000_000u64 {
        let m = filler(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 36);
        let probe = format!("{before}{m}{after}");
        let cut = internals::Cutter::new(internals::TARGET).cut(&probe);
        if cut.pieces.first().is_some_and(|p| p.0 == before.len() + m.len()) {
            return m;
        }
    }
    panic!("no marker");
}

/// A text of about `bytes` bytes of pieces of about 270 bytes, each with few different words (24 in all): a filler
/// of random words and the marker.
fn small_pieces(seed: u64, bytes: usize, m: &str) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut s = String::with_capacity(bytes + 512);
    while s.len() < bytes {
        let start = s.len();
        while s.len() - start < 230 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            s.push_str(&format!("k{} ", x % 24));
        }
        s.push_str(m);
    }
    s
}

/// F69, case 2 (the review of D170: 616 MB over 31 texts of few different words: the count of words never reaches
/// its threshold, and a record for each piece stays): 100 traces in one batch, each a span whose input is 1.2 MB of
/// small pieces with few words and whose output is the same text (all pointers).
#[test]
#[ignore = "heavy: 2 x 240 MB of text; run with --ignored"]
fn f69_many_pieces_with_few_words() -> Result<()> {
    let _one = one();
    let m = marker();
    let texts: Vec<String> = (0..100).map(|t| small_pieces(t + 1, 1_200_000, &m)).collect();
    let pieces = internals::Cutter::new(internals::TARGET).cut(&texts[0]).pieces.len();
    eprintln!("a text of {} bytes has {pieces} pieces", texts[0].len());
    assert!(pieces > 3_500, "small pieces: {pieces}");
    let write = |st: &Store| st.write(texts.iter().enumerate().map(|(t, x)| sp(&format!("t{t}"), "s", 1_000 + t as i64, x, x)).collect::<Vec<Span>>()).map(|_| ());
    let finds = [Text::words("k3"), Text::phrase(m.trim()), Text::phrase("k1 k2 k3"), Text::phrase("no such words")];
    let off = load("f69-many", false, &write, &finds)?;
    let on = load("f69-many", true, &write, &finds)?;
    within_w("many pieces with few words", &on, &off);
    Ok(())
}

/// F69's limits: after an error inside `apply` the word cache of that batch stayed until the store was closed. The
/// first span of the batch is a text of 200,000 different words that points to itself (its output is its input),
/// then the writer gets an error (`testing::FAIL_APPLY`): what the writer thread holds after the store failed is
/// compared with what it held before the write. The cache of the batch (about 20 MB on the code before) must be gone;
/// the table of the trace (a few hundred entries) may stay.
#[test]
fn f69_an_error_keeps_no_cache() -> Result<()> {
    let _one = one();
    let d = dir("error");
    testing::FAIL_APPLY.set(true);
    let got = open(&d, manual(true));
    testing::FAIL_APPLY.set(false);
    let (st, accounts) = got?;
    let text = distinct_words(200_000);
    let base = mark();
    st.write(vec![sp("e", "s", 1_000, &text, &text), sp("e", "t", 1_001, "after", "it")])?;
    let start = std::time::Instant::now();
    while st.write(vec![sp("probe", "p", 9, "probe", "")]).is_ok() {
        assert!(start.elapsed().as_secs() < 120, "the store did not fail");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let s = seen();
    let held = s.th_live[WRITER_THREAD] - base.th_live[WRITER_THREAD];
    let most = s.th_peak[WRITER_THREAD] - base.th_live[WRITER_THREAD];
    eprintln!("after the error the writer thread holds {} MB more than before the write (at its most {} MB)", mb(held as f64), mb(most as f64));
    assert!(most > 4 << 20 || accounts.is_some(), "the case made the cache: {most}");
    assert!(held < 8 << 20, "after an error the writer thread still holds {} MB of the batch", mb(held as f64));
    if let Some([w, words]) = &accounts {
        assert_eq!(words.reserved(), 0, "the word cache gave its bytes back");
        assert!(w.reserved() < 1 << 20, "W holds the table of the trace only: {}", w.reserved());
    }
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Made-up words: `n` words with the tag.
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// A chat: each call sends its whole history and a new message, and answers (as `tests/pointers.rs`).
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

/// The calls of the workload of the budget tests, in order, each a batch: chats in two hours and many traces (some
/// batches with many traces at once), a call that is its own pointer, upserts that send the same texts again (3.6:
/// they keep their part) and upserts that change them, a delete, and commits between.
enum Call {
    Write(Vec<Span>),
    Upsert(Vec<Span>),
    Delete(String),
    Commit,
}

fn workload() -> Vec<Call> {
    let mut calls = Vec::new();
    let mut all: Vec<Span> = Vec::new();
    for round in 0..3 {
        let mut batch = Vec::new();
        for t in 0..6 {
            let at = (t % 2) as i64 * 3_600_000 + round * 100;
            let spans = chat(&format!("r{round}t{t}"), at, 6, 40);
            batch.extend(spans);
        }
        all.extend(batch.iter().cloned());
        calls.push(Call::Write(batch));
        let big = distinct_words(20_000);
        calls.push(Call::Write(vec![sp(&format!("self{round}"), "s", 5_000 + round, &big, &big)]));
        calls.push(Call::Commit);
    }
    // The same texts again (kept), then changed ones, in batches of their own.
    calls.push(Call::Upsert(all.iter().filter(|s| s.span_id.ends_with('3')).cloned().collect()));
    calls.push(Call::Commit);
    calls.push(Call::Upsert(
        all.iter()
            .filter(|s| s.span_id.ends_with('2'))
            .map(|s| {
                let mut s = s.clone();
                s.output.push_str(" changed now");
                s
            })
            .collect(),
    ));
    calls.push(Call::Delete("r1t1".into()));
    calls.push(Call::Commit);
    // A trace that left the cache (a reopen comes later in the tests): its chat goes on.
    calls.push(Call::Write(chat("r0t0", 50, 9, 40).split_off(6)));
    calls.push(Call::Commit);
    calls
}

/// The workload, and then 600 traces that are open at the same time (two calls of a chat, a commit, the next call): their
/// tables (about 400 bytes each, D676) do not fit in a tiny W.
fn crowded() -> Vec<Call> {
    let chats: Vec<Vec<Span>> = (0..600).map(|t| chat(&format!("crowd{t}"), 10_000 + t, 3, 40)).collect();
    let mut calls = workload();
    for c in chats.chunks(100) {
        calls.push(Call::Write(c.iter().flat_map(|c| c[..2].to_vec()).collect()));
    }
    calls.push(Call::Commit);
    for c in chats.chunks(100) {
        calls.push(Call::Upsert(c.iter().map(|c| c[2].clone()).collect()));
    }
    calls.push(Call::Commit);
    calls
}

fn run(st: &Store, calls: &[Call]) -> Result<()> {
    for c in calls {
        match c {
            Call::Write(s) => drop(st.write(s.clone())?),
            Call::Upsert(s) => drop(st.upsert(s.clone())?),
            Call::Delete(t) => st.delete_trace(t)?,
            Call::Commit => drop(st.commit()?),
        }
    }
    Ok(())
}

fn finds() -> Vec<Text> {
    vec![
        Text::words("r0t0q0w3"),
        Text::phrase("r0t0q0w5 r0t0q0w6 r0t0q0w7"),
        Text::phrase("r2t3a1w39 r2t3q2w0"), // over a seam: the end of an answer and the next question
        Text::contains("t4a2w1"),
        Text::prefix("r1t2q4"),
        Text::words("changed now"),
        Text::phrase("100001 100002 100003"),
        Text::phrase("no such words"),
    ]
}

/// Every read that gives a text or answers a text condition (as `tests/pointers.rs`, with fewer page sizes).
fn reads(st: &Store) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let text: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    let spans: Vec<Span> = lines.iter().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), lines.join("\n")));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
    }
    for s in spans.iter().step_by(7) {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    for n in [150, KEPT_PREVIEW_CHARS + 1] {
        out.push((format!("search_query {n}"), format!("{:?}", st.search_query(&SearchQuery { limit: 1000, sort: Sort::Newest, preview_chars: Some(n), ..Default::default() })?)));
    }
    for t in finds() {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        out.push((format!("count {t:?}"), format!("{:?}", st.count(&f).map_err(|e| e.to_string()))));
        out.push((format!("page {t:?}"), format!("{:?}", st.search_query(&SearchQuery { filter: f.clone(), limit: 1000, preview_chars: Some(300), ..Default::default() }).map_err(|e| e.to_string()))));
    }
    Ok(out)
}

fn same_reads(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the reads");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(80)..(at + 80).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes): {:?} and {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

/// The reads of the workload on a control store (pieces off), and again after a reopen.
fn control(tag: &str, calls: &[Call]) -> Result<[Vec<(String, String)>; 2]> {
    let d = dir(&format!("{tag}-control"));
    let st = Store::open(&d, small_cache(false))?;
    run(&st, calls)?;
    let first = reads(&st)?;
    st.close()?;
    let st = Store::open(&d, small_cache(false))?;
    let again = reads(&st)?;
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok([first, again])
}

/// A tiny W (224 KiB, its words 48 KiB; the default cache of facts): the workload makes the transitions under
/// pressure (texts own, the cache emptied, traces evicted for room; their next write cannot load, the window of a
/// load (32 MiB) is more than W: refused for room). The eviction keeps the tables in room here: a table that stops
/// learning is made by `pressure_at_every_reserve_point`. And still:
/// - every allocation of the writer's pieces was reserved before it was made, and W never passed its limit;
/// - every read is the control's, and the invariants of pieces hold, after the workload and after a reopen.
#[test]
fn a_tiny_budget_holds_and_answers_the_same() -> Result<()> {
    let _one = one();
    let want = control("tiny", &crowded())?;
    let d = dir("tiny");
    pm::set_test_limit("writer", Some(224 << 10));
    pm::set_test_limit("words", Some(48 << 10));
    let got = open(&d, manual(true));
    pm::set_test_limit("writer", None);
    pm::set_test_limit("words", None);
    let (st, accounts) = got?;
    let [w, words] = accounts.expect("a writer with gate 6 has its accounts");
    mark();
    run(&st, &crowded())?;
    let s = seen();
    eprintln!("tiny: W high {} of {}, words high {}, notes {:?}, refusals {:?}, recorder over {} peak {}", w.high(), w.limit(), words.high(), w.notes(), w.refusals(), s.over[WRITER], s.ph_peak[WRITER]);
    assert!(s.over[WRITER] <= 0, "an allocation of the writer's pieces took them {} bytes over what W reserved", s.over[WRITER]);
    assert!(s.ph_peak[WRITER] > 0, "the phase was seen");
    assert!(w.high() <= w.limit() && words.high() <= words.limit());
    assert_eq!(w.late() + words.late(), 0);
    let n = w.notes();
    assert!(n[2] > 0 && n[4] > 0 && n[7] > 0 && n[6] > 0, "texts own, the cache emptied, traces evicted for room, loads refused for room: {n:?}");
    let seen_inv = invariants::check(&st).map_err(Error::InvalidQuery)?;
    assert!(seen_inv[1] > 10, "texts with a pointer: {seen_inv:?}");
    same_reads("a tiny W", &reads(&st)?, &want[0]);
    st.close()?;
    assert_eq!((w.reserved(), words.reserved()), (0, 0), "every byte of W went back when the store closed");
    let (st, _) = open(&d, manual(true))?;
    invariants::check(&st).map_err(Error::InvalidQuery)?;
    same_reads("a tiny W, reopened", &reads(&st)?, &want[1]);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The hidden W of the gate 6 window (`testing::WRITER_BYTES`, rows F3 and F4 of `docs/gate6/acceptance.md`; never an
/// option: D357) and the ledger of the window (`testing::ledger`, G6-BUDGET). A store opened on a thread with the
/// hook has that W, its word cache an eighth of it and its reload sublimit a quarter; the hook is taken at the open,
/// so a store opened after it is set back has the constants. Under the small W the workload loses sharing the way
/// the window's rows measure (traces evicted for room), and still every allocation of the
/// writer's pieces was reserved first, W never passed its limit, nothing was charged late or forced, and every read
/// is the control's. The ledger says the same as the accounts: limits, high water, counts; and R and S after a text
/// search on a store with pointers.
#[test]
fn the_hidden_w_of_the_window_and_its_ledger() -> Result<()> {
    let _one = one();
    let want = control("hiddenw", &crowded())?;
    let d = dir("hiddenw");
    testing::WRITER_BYTES.set(224 << 10);
    let got = open(&d, manual(true));
    testing::WRITER_BYTES.set(0);
    let (st, accounts) = got?;
    let [w, words] = accounts.expect("a writer with gate 6 has its accounts");
    assert_eq!((w.limit(), words.limit()), (224 << 10, 28 << 10), "W from the hook, its word cache an eighth of it");
    mark();
    run(&st, &crowded())?;
    let s = seen();
    assert!(s.over[WRITER] <= 0, "an allocation of the writer's pieces took them {} bytes over what W reserved", s.over[WRITER]);
    let n = w.notes();
    assert!(n[7] > 0, "traces evicted for room under the small W: {n:?}");
    let l = testing::ledger(&st);
    eprintln!("hidden W ledger: {l}");
    assert_eq!(l["schema"], "magpie-budget-ledger/1");
    assert_eq!((l["w"]["limit"].as_u64(), l["words"]["limit"].as_u64(), l["reload"]["limit"].as_u64()), (Some(224 << 10), Some(28 << 10), Some(56 << 10)));
    assert_eq!(l["w"]["high"].as_u64(), Some(w.high() as u64));
    assert!(l["w"]["high"].as_u64().unwrap() <= 224 << 10 && l["w"]["high"].as_u64().unwrap() > 0);
    for a in ["w", "words", "reload"] {
        assert_eq!((l[a]["late"].as_u64(), l[a]["forced"].as_u64()), (Some(0), Some(0)), "{a}: nothing charged late or forced");
        assert!(l[a]["high"].as_u64().unwrap() <= l[a]["limit"].as_u64().unwrap(), "{a}: under its limit");
    }
    assert_eq!(l["w"]["counts"]["cached traces evicted for room"].as_u64(), Some(n[7]));
    assert_eq!(l["w"]["counts"]["loads refused: no room in W or its reload sublimit"].as_u64(), Some(n[6]));
    let refused = |a: &str| l[a]["refusals"].as_object().unwrap().values().map(|v| v.as_u64().unwrap()).sum::<u64>();
    assert!(refused("w") + refused("words") + refused("reload") > 0, "W or a sublimit of it refused under pressure");
    same_reads("the hidden W", &reads(&st)?, &want[0]);
    // R and S after the reads (text searches on a store with pointers): R reserved its parts, its high water at
    // least what it holds now; S has its constant.
    let l = testing::ledger(&st);
    assert!(l["r"]["high"].as_u64().unwrap() > 0 && l["r"]["high"].as_u64() >= l["r"]["reserved"].as_u64(), "R: {}", l["r"]);
    assert_eq!(l["r"]["limit"].as_u64(), Some(64 << 20));
    assert_eq!(l["s"]["limit"].as_u64(), Some(64 << 20));
    assert!(l["s"]["high"].as_u64() <= l["s"]["limit"].as_u64());
    st.close()?;
    // The hook was set back before this open: the constants.
    let (st, accounts) = open(&d, manual(true))?;
    let [w, words] = accounts.expect("accounts");
    assert_eq!((w.limit(), words.limit()), (W_BYTES, WORD_BYTES));
    let l = testing::ledger(&st);
    assert_eq!((l["w"]["limit"].as_u64(), l["reload"]["limit"].as_u64()), (Some(W_BYTES as u64), Some(32 << 20)));
    same_reads("the hidden W, reopened with the constants", &reads(&st)?, &want[1]);
    st.close()?;
    // A read-only store has no writer: no W in its ledger, R and S as any store.
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    let l = testing::ledger(&ro);
    assert!(l["w"].is_null() && l["words"].is_null() && l["reload"].is_null() && l["r"]["limit"].as_u64() == Some(64 << 20));
    drop(ro);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The count of W that row F4 of the window needs (G6-D26): a table that stopped because its trace ALONE did
/// not fit in W (its own tables and the growth it was refused are more than W), not because many traces filled W
/// together. The review of the gate 6 branch (2026-12-11): "tables stopped" also counts the second case, and the
/// bulk load of `heavy` at 8 MiB had 56 stops with no trace near 8 MiB.
const STOPPED_ALONE: &str = "tables stopped: the trace alone did not fit in W (its tables and the growth it was refused)";

/// Span `i` of one long trace: the message of span i - 1 again (a pointer), then a new message of its own (its
/// pieces are new: the trace's table grows with every span).
fn grow(trace: &str, i: usize) -> Span {
    let msg = |k: usize| words(&format!("{trace}m{k}x"), 200);
    let input = if i == 0 { msg(0) } else { format!("{}{}", msg(i - 1), msg(i)) };
    sp(trace, &format!("s{i:05}"), 10_000 + i as i64, &input, "ok")
}

/// Row F4's premise told from F3's: one trace that grows (each batch holds it, so no eviction takes it) stops its
/// table because it alone outgrows W; many traces in one batch fill W together and stop tables that are small, and
/// that is not counted as alone. The ledger gives the count and the largest tables of one trace (at a stop, and
/// after any text).
#[test]
fn a_trace_that_alone_outgrows_w_is_told_from_many_that_fill_it() -> Result<()> {
    let _one = one();
    let ledger_of = |tag: &str, w: usize, write: &dyn Fn(&Store) -> Result<()>| -> Result<serde_json::Value> {
        let d = dir(tag);
        testing::WRITER_BYTES.set(w);
        let got = open(&d, manual(true));
        testing::WRITER_BYTES.set(0);
        let (st, _) = got?;
        write(&st)?;
        st.commit()?;
        let l = testing::ledger(&st);
        eprintln!("{tag} (W {w}): counts {} tables {}", l["w"]["counts"], l["w"]["tables"]);
        for a in ["w", "words", "reload"] {
            assert_eq!((l[a]["late"].as_u64(), l[a]["forced"].as_u64()), (Some(0), Some(0)), "{tag} {a}: nothing late or forced");
        }
        st.close()?;
        std::fs::remove_dir_all(&d)?;
        Ok(l)
    };
    let count = |l: &serde_json::Value, name: &str| l["w"]["counts"][name].as_u64().unwrap_or_else(|| panic!("no count {name:?} in {}", l["w"]["counts"]));
    let tables = |l: &serde_json::Value, name: &str| l["w"]["tables"][name].as_u64().unwrap_or_else(|| panic!("no {name:?} in {}", l["w"]["tables"]));
    // One trace of 3,000 spans, 20 to a batch, no commit asked.
    let one_w = 512 << 10;
    let one = ledger_of("alone", one_w, &|st| {
        for b in 0..150 {
            st.write((b * 20..(b + 1) * 20).map(|i| grow("long", i)).collect::<Vec<Span>>())?;
        }
        Ok(())
    })?;
    assert!(count(&one, STOPPED_ALONE) >= 1, "one trace that grows over W stops its table alone: {}", one["w"]["counts"]);
    assert!(tables(&one, "largest_at_a_stop") > (one_w / 4) as u64 && tables(&one, "largest") >= tables(&one, "largest_at_a_stop"));
    // 400 traces of 4 calls in ONE batch: they fill W together; each table is small.
    let many_w = 256 << 10;
    let many = ledger_of("many", many_w, &|st| {
        st.write((0..400).flat_map(|t| chat(&format!("m{t}"), 20_000 + t as i64 * 10, 4, 40)).collect::<Vec<Span>>())?;
        Ok(())
    })?;
    assert!(count(&many, "tables stopped: no room for what they learn") > 0, "many traces filled W: {}", many["w"]["counts"]);
    assert_eq!(count(&many, STOPPED_ALONE), 0, "no trace of the many outgrew W alone");
    assert!(tables(&many, "largest_at_a_stop") < (many_w / 8) as u64, "the tables that stopped were small: {}", many["w"]["tables"]);
    Ok(())
}

/// The design (2.2): "force pressure at every reserve point". The workload with W refusing its k-th admission
/// (once; and, at one place in four, from there on): the first 40 admissions and one in 97 after them by default,
/// the first 120 and one in 29 with `GATE6_EVERY=sample`, every one with `GATE6_EVERY=all` (half an hour on a busy
/// machine): no accepted write fails, every read is the control's, the
/// invariants hold, after a reopen too, the bytes in use never passed the bytes reserved, and every byte of W went
/// back at the close.
#[test]
fn pressure_at_every_reserve_point() -> Result<()> {
    let _one = one();
    let want = control("every", &workload())?;
    // The admissions of the workload with no refusal.
    let d = dir("every-count");
    let (st, accounts) = open(&d, small_cache(true))?;
    let [w, _] = accounts.expect("a writer with gate 6 has its accounts");
    run(&st, &workload())?;
    let total = w.granted() + w.refusals().iter().sum::<u64>();
    assert!(testing::piece_counts(&st)[24] > 0, "the workload loads tables (gate 3d)");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    let ks: Vec<u64> = match std::env::var("GATE6_EVERY").as_deref() {
        Ok("all") => (1..=total).collect(),
        Ok("sample") => (1..=total.min(120)).chain((121..=total).step_by(29)).collect(),
        _ => (1..=total.min(40)).chain((41..=total).step_by(97)).collect(),
    };
    eprintln!("the workload asks W {total} times; refusals at {} places, once and from there on", ks.len());
    let mut fallbacks = [0u64; 16];
    for (i, k) in ks.iter().enumerate() {
        for all in [false, true] {
            if all && i % 4 != 0 {
                continue;
            }
            let d = dir(&format!("every-{k}-{all}"));
            pm::set_test_refusal("writer", Some((*k, if all { 0 } else { 1 })));
            let got = open(&d, small_cache(true));
            pm::set_test_refusal("writer", None);
            let (st, accounts) = got?;
            let [w, _] = accounts.expect("accounts");
            mark();
            run(&st, &workload()).unwrap_or_else(|e| panic!("refusal at {k} (all {all}): an accepted call failed: {e}"));
            let s = seen();
            assert!(s.over[WRITER] <= 0, "refusal at {k} (all {all}): {} bytes over the reservation", s.over[WRITER]);
            assert_eq!(w.late(), 0, "refusal at {k} (all {all}): a charge after its allocation");
            for (f, n) in fallbacks.iter_mut().zip(w.notes()) {
                *f += n;
            }
            invariants::check(&st).unwrap_or_else(|e| panic!("refusal at {k} (all {all}): {e}"));
            same_reads(&format!("refusal at {k} (all {all})"), &reads(&st)?, &want[0]);
            st.close()?;
            assert_eq!(w.reserved(), 0, "refusal at {k} (all {all}): every byte of W went back when the store closed");
            let (st, _) = open(&d, small_cache(true))?;
            same_reads(&format!("refusal at {k} (all {all}), reopened"), &reads(&st)?, &want[1]);
            st.close()?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    eprintln!("the counts of the budget over all runs: {fallbacks:?}");
    for i in [0, 1, 2, 3, 5, 6] {
        assert!(fallbacks[i] > 0, "the transition {i} happened in some run: {fallbacks:?}");
    }
    Ok(())
}

/// Gate 6 (D-g6w-5): a trial of 3.6 whose words get no room fails, and its text is a changed text (row 1, or a
/// dirty hour and its rebuild). Chats are written with room; then their calls are sent again, the same texts (each
/// could keep its part), while the word cache refuses every admission. Every read is the control's, the invariants
/// hold (W and the stitches of every text with a pointer), after a reopen too.
#[test]
fn a_refused_trial_is_a_changed_text() -> Result<()> {
    let _one = one();
    let spans: Vec<Span> = (0..3).flat_map(|t| chat(&format!("k{t}"), t as i64 * 100, 6, 40)).collect();
    let again: Vec<Span> = spans.iter().filter(|s| s.span_id.ends_with('4') || s.span_id.ends_with('5')).cloned().collect();
    let calls = |st: &Store, before: &dyn Fn()| -> Result<()> {
        st.write(spans.clone())?;
        st.commit()?;
        before();
        st.upsert(again.clone())?;
        st.commit()?;
        Ok(())
    };
    let dc = dir("trial-control");
    let c = Store::open(&dc, manual(false))?;
    calls(&c, &|| {})?;
    let want = reads(&c)?;
    c.close()?;
    std::fs::remove_dir_all(&dc)?;
    let d = dir("trial");
    let (st, accounts) = open(&d, manual(true))?;
    let [w, words] = accounts.expect("a writer with gate 6 has its accounts");
    mark();
    calls(&st, &|| words.refuse_from_now(1, 0))?;
    let s = seen();
    words.refuse_from_now(0, 0);
    let n = w.notes();
    eprintln!("refused trials: notes {n:?}, piece counts {:?}", &testing::piece_counts(&st)[15..24]);
    assert!(n[5] > 0, "trials failed for room: {n:?}");
    assert!(s.over[WRITER] <= 0, "{} bytes over the reservation", s.over[WRITER]);
    assert_eq!(w.late() + words.late(), 0, "a charge after its allocation");
    invariants::check(&st).map_err(Error::InvalidQuery)?;
    same_reads("a refused trial", &reads(&st)?, &want);
    st.close()?;
    assert_eq!(w.reserved(), 0, "every byte of W went back when the store closed");
    let (st, _) = open(&d, manual(true))?;
    invariants::check(&st).map_err(Error::InvalidQuery)?;
    same_reads("a refused trial, reopened", &reads(&st)?, &want);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Gate 6 (D-g6w-4): one refusal of the word cache at each of its admissions in turn, and two and four in a row, inside one
/// batch of two chats and a trace made for it.
/// A text whose words are refused becomes own text (the first text with a pointer finds the cache empty: no second
/// try) and the cache forgets the records of its numbers, which move; or the cache is emptied and asked again. The
/// later calls of the chat point to that text: a stale record of a moved number would give them wrong W and stitches
/// (I2, I3). Every read is the control's, and the invariants hold.
#[test]
fn a_refusal_inside_the_words_of_one_batch() -> Result<()> {
    let _one = one();
    // Two chats, and a trace shaped so that a refusal can leave a record under a number that moves: span 1's text is
    // pointers to span 0's input, then a new block of a few pieces, then pointers to span 0's output; a refusal while
    // the words of the second run of pointers are made (its pieces are not cached yet) turns the text to own text,
    // and its numbers move (the first run takes the numbers the new block had). Span 2 points to span 1.
    let (a, b, c, d) = (words("ga", 400), words("gb", 400), words("gc", 400), words("gd", 100));
    let mut batch = vec![
        sp("g", "s0", 10, &a, &b),
        sp("g", "s1", 11, &format!("{a}{c}{b}"), ""),
        sp("g", "s2", 12, &format!("{a}{c}{b}{d}"), ""),
    ];
    batch.extend((0..2).flat_map(|t| chat(&format!("b{t}"), t as i64 * 50, 7, 30)));
    let dc = dir("words-control");
    let c = Store::open(&dc, manual(false))?;
    c.write(batch.clone())?;
    c.commit()?;
    let want = reads(&c)?;
    c.close()?;
    std::fs::remove_dir_all(&dc)?;
    // The admissions of the word cache in this batch, with no refusal.
    let d = dir("words-count");
    let (st, accounts) = open(&d, manual(true))?;
    let [_, words] = accounts.expect("accounts");
    st.write(batch.clone())?;
    st.commit()?;
    let total = words.granted() + words.refusals().iter().sum::<u64>();
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    let mut fallbacks = [0u64; 16];
    // One refusal, two in a row, and four in a row (a growth of a buffer and every smaller step of it refused:
    // `piece_memory::grow_by_steps`).
    for (k, count) in (1..=total.min(400)).flat_map(|k| [(k, 1), (k, 2), (k, 4)]) {
        let d = dir(&format!("words-{k}-{count}"));
        pm::set_test_refusal("words", Some((k, count)));
        let got = open(&d, manual(true));
        pm::set_test_refusal("words", None);
        let (st, accounts) = got?;
        let [w, _] = accounts.expect("accounts");
        mark();
        st.write(batch.clone()).unwrap_or_else(|e| panic!("refusal at {k} ({count}): {e}"));
        st.commit()?;
        let s = seen();
        assert!(s.over[WRITER] <= 0, "refusal at {k} ({count}): {} bytes over the reservation", s.over[WRITER]);
        assert_eq!(w.late(), 0, "refusal at {k} ({count}): a charge after its allocation");
        for (f, n) in fallbacks.iter_mut().zip(w.notes()) {
            *f += n;
        }
        invariants::check(&st).unwrap_or_else(|e| panic!("refusal at {k} ({count}): {e}"));
        same_reads(&format!("refusal of the words at {k} ({count})"), &reads(&st)?, &want);
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    eprintln!("the word cache is asked {total} times in the batch; the counts over all runs: {fallbacks:?}");
    assert!(fallbacks[2] > 0 && fallbacks[4] > 0, "texts own and the cache emptied, in some run: {fallbacks:?}");
    Ok(())
}

/// Gate 6: the parts of a plan that are largest for their text are charged before they are made. A text whose every
/// pair of pieces is a seam (its pieces are the pieces of two earlier texts, one from each in turn: every pair is two
/// pointers that do not follow each other), so its stitches are as many as they can be; and a text with a pointer and
/// a word of 200,000 letters (no index keeps it, but the analyzer's buffers hold it while the word cache tokenizes its
/// piece). No allocation of the writer's pieces passed what W reserved, nothing was charged late, every read is the
/// control's and the invariants hold.
#[test]
fn seams_everywhere_and_a_long_word_are_charged_first() -> Result<()> {
    let _one = one();
    let m = marker();
    let a: Vec<String> = (0..24).map(|i| small_pieces(1_000 + i, 200, &m)).collect();
    let b: Vec<String> = (0..24).map(|i| small_pieces(2_000 + i, 200, &m)).collect();
    let (ta, tb): (String, String) = (a.concat(), b.concat());
    let mixed: String = a.iter().zip(&b).map(|(x, y)| format!("{x}{y}")).collect();
    // A block of 2,500 words before the long word and again after it: its pieces after its first cut are the same
    // pieces again, so the text has pointers, and the plan tokenizes every piece of it, the long word's too.
    let block: String = (0..2_500).map(|i| format!("lw{i} ")).collect();
    let long = format!("{block}{} {block}", "x".repeat(200_000));
    let spans = vec![sp("s", "a", 1_000, &ta, ""), sp("s", "b", 1_001, &tb, ""), sp("s", "c", 1_002, &mixed, ""), sp("l", "a", 2_000, &long, "")];
    let dc = dir("seams-control");
    let c = Store::open(&dc, manual(false))?;
    c.write(spans.clone())?;
    c.commit()?;
    let want = reads(&c)?;
    c.close()?;
    std::fs::remove_dir_all(&dc)?;
    let d = dir("seams");
    let (st, accounts) = open(&d, manual(true))?;
    let [w, words] = accounts.expect("a writer with gate 6 has its accounts");
    mark();
    st.write(spans)?;
    st.commit()?;
    let s = seen();
    let seen_inv = invariants::check(&st).map_err(Error::InvalidQuery)?;
    eprintln!("seams: invariants saw {seen_inv:?}; W high {} late {}, words high {}; over {}", w.high(), w.late(), words.high(), s.over[WRITER]);
    assert!(seen_inv[4] >= 30, "the mixed text has a stitch at almost every seam: {seen_inv:?}");
    assert!(seen_inv[1] >= 2, "the mixed text and the text with the long word have pointers: {seen_inv:?}");
    assert!(words.high() > 1_000_000, "the word cache took room for the analyzer's buffers of the long word: {}", words.high());
    assert!(s.over[WRITER] <= 0, "{} bytes over the reservation", s.over[WRITER]);
    assert_eq!(w.late() + words.late(), 0, "nothing was charged after its allocation");
    same_reads("seams everywhere and a long word", &reads(&st)?, &want);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The filler of the markers: random short words of a set of 24, at least `bytes` bytes.
fn filler(seed: u64, bytes: usize) -> String {
    let mut x = seed | 1;
    let mut s = String::new();
    while s.len() < bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(&format!("k{} ", x % 24));
    }
    s
}

/// 3.6 under gate 6 (D-g6w-5): the trial makes the seams as `keep` finds them, also where a kept text's pointers run
/// from the last piece of one text of its owner into the first piece of the next (two numbers that follow each
/// other and are not glued: they are of two texts). Span 0's input is one piece that ends where the cutter must cut
/// (a filler and a marker found by asking the cutter), its output follows; span 1's text is the two and a new part, so
/// its recipe is n, n + 1, ... with a stitch at that seam; then span 1 is sent again, the same text (kept). Every read is the
/// control's and the invariants hold (I3: the stitch of every seam).
#[test]
fn a_kept_text_keeps_the_seam_between_two_texts() -> Result<()> {
    let _one = one();
    let before = filler(7, 400);
    let after = filler(9, 3_000);
    let m = (1..1_000_000u64)
        .map(|seed| filler(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 36).trim_end().to_string())
        .find(|m| internals::Cutter::new(internals::TARGET).cut(&format!("{before}{m} {after}")).pieces.first().is_some_and(|p| p.0 == before.len() + m.len()))
        .expect("a marker");
    // Span 1's text is the two and a new part (own pieces: only a text with own pieces is kept, 3.6).
    let (a, b, c) = (format!("{before}{m}"), format!(" {after}"), words("kc", 300));
    let text = format!("{a}{b}{c}");
    let calls = |st: &Store| -> Result<()> {
        st.write(vec![sp("k", "s0", 10, &a, &b), sp("k", "s1", 11, &text, "")])?;
        st.commit()?;
        st.upsert(vec![sp("k", "s1", 11, &text, "")])?;
        st.commit()?;
        Ok(())
    };
    let dc = dir("seam-control");
    let c = Store::open(&dc, manual(false))?;
    calls(&c)?;
    let want = reads(&c)?;
    c.close()?;
    std::fs::remove_dir_all(&dc)?;
    let d = dir("seam");
    let (st, _) = open(&d, manual(true))?;
    calls(&st)?;
    let kept = testing::piece_counts(&st)[20];
    let seen_inv = invariants::check(&st).map_err(Error::InvalidQuery)?;
    eprintln!("a kept seam: texts kept {kept}, invariants saw {seen_inv:?}");
    assert!(kept >= 1 && seen_inv[4] >= 1, "the text was kept, and it has a stitch: kept {kept}, {seen_inv:?}");
    same_reads("a kept text with a seam between two texts", &reads(&st)?, &want);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Gate 6 integration (D350): a load reserves what it needs, as it needs it (step 3's lease in the reload
/// sublimit), never a fixed part of W. A store whose W is far under the sublimit of 32 MiB still loads a trace and
/// shares with it (failing first: step 2 took 32 MiB of W before each load, so with W at 4 MiB every load was refused
/// for room: loaded 0, refused 1).
#[test]
fn a_store_with_a_small_w_still_loads() -> Result<()> {
    let _one = one();
    let (d, dc) = (dir("small-w"), dir("small-w-control"));
    for (dir, pieces) in [(&d, true), (&dc, false)] {
        let st = Store::open(dir, manual(pieces))?;
        st.write(chat("t", 1_000, 8, 120))?;
        st.commit()?;
        st.close()?;
    }
    pm::set_test_limit("writer", Some(4 << 20));
    let opened = open(&d, manual(true));
    pm::set_test_limit("writer", None);
    let (st, accounts) = opened?;
    let [w, _] = accounts.expect("a writer with gate 6 has its accounts");
    assert_eq!(w.limit(), 4 << 20);
    // The ninth call of the chat: the history of the eight and a new message.
    let next = chat("t", 1_000, 9, 120).pop().expect("nine calls");
    mark();
    st.upsert(vec![next.clone()])?;
    st.commit()?;
    let (s, c, acc) = (seen(), testing::piece_counts(&st), testing::reload_accounts(&st));
    eprintln!("a small W: loaded {}, refused {} (limit) {} (doubt), pointer pieces {}; W now {} at the most {} of {}, the reload sublimit at the most {}", c[24], c[25], c[26], c[3], acc[0], acc[1], w.limit(), acc[3]);
    assert_eq!((c[24], c[25], c[26]), (1, 0, 0), "the trace loaded its tables with W at 4 MiB");
    assert!(c[3] > 0, "and the next text points into them: {c:?}");
    assert_eq!(testing::budget_counts(&st)[6], 0, "no load refused for room");
    assert!(acc[1] <= w.limit() && acc[3] > 0 && acc[2] == 0, "{acc:?}");
    assert!(s.over[WRITER] <= 0 && w.late() == 0, "{} bytes over the reservation, {} late charges", s.over[WRITER], w.late());
    let control = Store::open(&dc, manual(false))?;
    control.upsert(vec![next])?;
    control.commit()?;
    invariants::check(&st).map_err(Error::InvalidQuery)?;
    same_reads("a small W", &reads(&st)?, &reads(&control)?);
    st.close()?;
    control.close()?;
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&dc)?;
    Ok(())
}

/// A span with long strings in its facts (name, model, user, session: 4 x `n` bytes) and no long text.
fn fat(trace: &str, id: &str, at: i64, n: usize) -> Span {
    let mut s = sp(trace, id, at, "", "");
    let pad = |tag: &str| format!("{tag}-{id}-{}", "x".repeat(n));
    (s.name, s.model, s.user_id, s.session_id) = (pad("name"), Some(pad("model")), Some(pad("user")), Some(pad("session")));
    s
}

/// Gate 6 integration (D349): ONE owner of what a load publishes. Its tables are in W once, paid by their own maps
/// from their birth; its facts are the cache's, outside W, as every cached fact is (`trace_cache_spans` bounds them).
/// Failing first on the join of steps 2 and 3 as they were: two accounts named W, the tables charged in both (by
/// their maps in one, in the lease of the facts in the other) and the facts in the second only; and the blocks of
/// the tables had the tag of the load, so no check compared them with W.
///
/// The trace: 200 spans with 2,000 bytes of strings each (400,000 bytes of facts at least) and a chat of 10 calls
/// (the tables: a few hundred entries).
#[test]
fn the_tables_of_a_load_are_in_w_once_and_its_facts_are_not() -> Result<()> {
    let _one = one();
    let d = dir("one-owner");
    let st = Store::open(&d, manual(true))?;
    st.write((0..200).map(|i| fat("t", &format!("f{i:03}"), 500 + i, 500)).collect::<Vec<_>>())?;
    st.write(chat("t", 1_000, 10, 120))?;
    st.commit()?;
    st.close()?;
    let (st, accounts) = open(&d, manual(true))?;
    let [w, words] = accounts.expect("a writer with gate 6 has its accounts");
    let before = mark();
    // The next call of the chat: its text repeats, so the trace loads (D678).
    st.upsert(vec![chat("t", 1_000, 11, 120).pop().expect("eleven calls")])?;
    st.commit()?;
    let (s, c, acc) = (seen(), testing::piece_counts(&st), testing::reload_accounts(&st));
    // The blocks of the phase `Writer` in use now are the tables (the word cache and the plans went with the batch).
    let tables = s.ph_live[WRITER] - before.ph_live[WRITER];
    eprintln!("one owner: loaded {}; W holds {} bytes (at the most {}), the blocks of its tables are {tables} bytes; the reload sublimit holds {} (at the most {})", c[24], acc[0], acc[1], acc[2], acc[3]);
    assert_eq!((c[24], c[25], c[26]), (1, 0, 0), "one load: {c:?}");
    assert_eq!(acc[0], w.reserved(), "one account W: the store's and the one its tables pay");
    assert_eq!((acc[2], words.reserved()), (0, 0), "the load is over and the batch is done: only the tables are left in W");
    assert!(tables > 0 && w.reserved() as isize >= tables, "W pays for every block of the tables: {} for {tables}", w.reserved());
    assert!((w.reserved() as isize) <= 2 * tables + (64 << 10), "W holds the tables once, and no fact: {} bytes for tables of {tables}", w.reserved());
    assert!(w.reserved() < 200_000, "the facts (400,000 bytes of strings at least) are not in W: it holds {}", w.reserved());
    assert!(acc[3] >= 400_000, "the load held the facts in its lease while it made them: at the most {}", acc[3]);
    assert!(s.over[WRITER] <= 0 && w.late() + w.forced() == 0, "{} bytes of the phase Writer over W's reservation", s.over[WRITER]);
    // The cache forgets the trace: W gives back all it held for it.
    st.delete_traces(&DeleteTraces::TraceIds(vec!["t".into()]))?;
    st.commit()?;
    assert_eq!(testing::reload_accounts(&st)[0], 0, "a deleted trace leaves nothing in W");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A copy of a closed store folder.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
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

/// Gate 6 integration (D347): a load is refused whole or published whole. W refuses every admission from its k-th
/// on, for every k up to one more than a load asks for (each time on a fresh copy of the same store, so each load
/// asks the same): under each, the load is refused for room and leaves nothing (W and the sublimit at 0), and with k
/// one more than the load's admissions it is published though W admits nothing more: the handoff of its tables and
/// the publication ask no account (a move that asks W again, as the first interface's `move_to`, is refused there).
/// The reads are the control's every time.
#[test]
fn a_load_is_refused_whole_or_published_whole_at_every_refusal_of_w() -> Result<()> {
    let _one = one();
    let (base, dc) = (dir("handoff-sweep-base"), dir("handoff-sweep-control"));
    for (dir, pieces) in [(&base, true), (&dc, false)] {
        let st = Store::open(dir, manual(pieces))?;
        st.write(chat("t", 1_000, 8, 120))?;
        st.commit()?;
        st.close()?;
    }
    // The next call of the chat: its text repeats, so the trace loads (D678), and after the load the text is planned.
    let new = chat("t", 1_000, 9, 120).pop().expect("nine calls");
    let control = Store::open(&dc, manual(false))?;
    control.upsert(vec![new.clone()])?;
    control.commit()?;
    let want = reads(&control)?;
    control.close()?;
    std::fs::remove_dir_all(&dc)?;
    // `at`: W refuses every admission from this one on (0: none). Returns [loaded, refused for a limit], the
    // admissions granted by W and by the sublimit, and what W and the sublimit hold after the commit.
    let step = |at: u64| -> Result<([u64; 2], [u64; 2], [usize; 4])> {
        let d = dir("handoff-sweep");
        copy_dir(&base, &d)?;
        pm::capture(true);
        let st = Store::open(&d, manual(true));
        let made = pm::captured();
        pm::capture(false);
        let st = st?;
        let account = |name: &str| made.iter().find(|a| a.name() == name).cloned().expect("a writer with gate 6 has its accounts");
        let (w, reload) = (account("writer"), account("reload"));
        if at > 0 {
            w.refuse_from_now(at, 0);
        }
        st.upsert(vec![new.clone()])?;
        st.commit()?;
        let (c, acc) = (testing::piece_counts(&st), testing::reload_accounts(&st));
        assert_eq!(c[26], 0, "refusal from {at}: no doubt");
        assert_eq!(w.late() + w.forced(), 0, "refusal from {at}: a charge after its allocation, or past the limit");
        invariants::check(&st).map_err(Error::InvalidQuery)?;
        same_reads(&format!("refusal from {at}"), &reads(&st)?, &want);
        let granted = [w.granted(), reload.granted()];
        st.close()?;
        assert_eq!(w.reserved(), 0, "refusal from {at}: every byte of W went back when the store closed");
        std::fs::remove_dir_all(&d)?;
        Ok(([c[24], c[25]], granted, acc))
    };
    // (`asked`: the admissions of the load, all through its sublimit. The plan of the text asks W after them.)
    let (free, [all, asked], held) = step(0)?;
    assert_eq!(free, [1, 0], "with room the trace loads");
    assert!(asked > 3 && all > asked && held[0] > 0 && held[2] == 0, "a load asks W as it needs: {asked} admissions of {all}; W keeps its tables ({held:?})");
    for k in 1..=asked + 1 {
        let (got, [granted, _], held) = step(k)?;
        if k <= asked {
            assert_eq!(got, [0, 1], "W refuses from its admission {k} of {asked}: the load is refused for room");
            assert_eq!((held[0], held[2], granted), (0, 0, k - 1), "a refused load leaves nothing in W or its sublimit (refusal from {k})");
        } else {
            assert_eq!(got, [1, 0], "W admitted all {asked} the load asked for and nothing after: published whole");
            assert!(granted == asked && held[0] > 0 && held[2] == 0, "{granted} admissions, {held:?}");
        }
    }
    eprintln!("a load asks W {asked} times, every time through its sublimit; refused whole at each of them, published whole with W closed after the last");
    std::fs::remove_dir_all(&base)?;
    Ok(())
}

/// W counts what the tables of a SMALL trace hold (the review of gate 6 steps 1 and 2, M3, its probe R6): 1,000 new
/// traces, each one span with a text of about 1 KB (one or two pieces). The first tables were three hash maps that W
/// counted too high (7,552 bytes a trace for 3,264), then 1,865 for 1,657; the compact table (D676) takes 256 for 224.
/// The test: at most 320 bytes a trace, the blocks of the writer's phase at least three quarters of what W reserves and
/// never more.
#[test]
fn w_counts_what_the_tables_of_a_small_trace_hold() -> Result<()> {
    let _one = one();
    let d = dir("small-traces");
    let (st, accounts) = open(&d, manual(true))?;
    let [w, _] = accounts.expect("a writer with gate 6 has its accounts");
    let base = mark();
    let traces = 1_000usize;
    for chunk in (0..traces).collect::<Vec<_>>().chunks(250) {
        st.write(chunk.iter().map(|t| sp(&format!("small{t}"), "s", 1_000 + *t as i64, &words(&format!("s{t}x"), 150), "ok")).collect::<Vec<Span>>())?;
    }
    st.commit()?;
    let s = seen();
    let in_use = (s.ph_live[WRITER] - base.ph_live[WRITER]) as usize;
    let c = testing::piece_counts(&st);
    eprintln!("{traces} small traces ({} texts planned, {} new pieces): W reserves {} ({} a trace), the phase holds {in_use} ({} a trace): in use / reserved {:.2}", c[0], c[2], w.reserved(), w.reserved() / traces, in_use / traces, in_use as f64 / w.reserved() as f64);
    assert!(c[0] == traces as u64 && c[2] >= traces as u64, "each text is planned and has a piece or more: {c:?}");
    assert!(s.over[WRITER] <= 0 && w.late() == 0 && w.forced() == 0, "{} bytes over the reservation, {} late and {} forced charges", s.over[WRITER], w.late(), w.forced());
    assert!(w.reserved() / traces <= 320, "W reserves {} bytes for the tables of a trace of one small span", w.reserved() / traces);
    assert!(in_use * 4 >= w.reserved() * 3, "the tables hold {in_use} bytes and W counts {}: W is full with less than three quarters of it in use", w.reserved());
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A span line of the data sets (`bench/magpie/src/main.rs`, `In`).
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
    s.parent_span_id = i.parent_span_id;
    s.name = i.name;
    s.model = i.model;
    s.user_id = Some(i.user_id);
    s.input = i.input;
    s.ended_at = Some(i.ended_at);
    s.input_tokens = i.input_tokens;
    s.output_tokens = i.output_tokens;
    s.error = i.error;
    s.output = i.output;
    s
}

/// A real load, as `magpie-bench ingest` makes it (batches of 1,000 spans in file order, a commit per 64 MiB of input
/// and one at the end, `Durability::None`, the default doc store `zstd9-b1048576`), with pieces on or off, in a
/// process of its own: `GATE6_REAL=<data folder>:<on|off>:<store folder>:<result file>`. The result (JSON, counts and
/// bytes only: no text of the data set) has the writer thread's most, the process's most (the recorder's blocks, and
/// `phys_footprint`), W's high water and its counts, the most by which the writer's pieces passed their reservation,
/// and the digest of the export. The store stays for `real_compare`. CPU seconds only: not a timed run.
#[test]
#[ignore = "a real load: GATE6_REAL=<data>:<on|off>:<store>:<result>"]
fn real_load() -> Result<()> {
    use std::io::BufRead;
    let _one = one();
    let Ok(spec) = std::env::var("GATE6_REAL") else { return Ok(()) };
    let parts: Vec<&str> = spec.split(':').collect();
    let (data, pieces, store, result) = (Path::new(parts[0]), parts[1] == "on", Path::new(parts[2]), Path::new(parts[3]));
    assert!(!store.exists(), "the store folder must not exist: {store:?}");
    let raw = std::fs::metadata(data.join("spans.ndjson"))?.len();
    let (st, accounts) = open(store, manual(pieces))?;
    let base = mark();
    let mut r = std::io::BufReader::with_capacity(8 << 20, std::fs::File::open(data.join("spans.ndjson"))?);
    let (mut spans, mut commits, mut uncommitted, mut line, mut batch) = (0u64, 0u64, 0u64, String::new(), Vec::with_capacity(1000));
    let mut sample: Vec<(u64, String)> = Vec::new(); // (span number, a word of its input), for the compare
    while r.read_line(&mut line)? > 0 {
        uncommitted += line.len() as u64;
        let i: In = serde_json::from_str(&line).expect("a span line");
        line.clear();
        if spans % 997 == 0 {
            if let Some(w) = i.input.split_whitespace().nth(3).filter(|w| w.len() > 3 && w.chars().all(char::is_alphanumeric)) {
                sample.push((spans, w.to_string()));
            }
        }
        batch.push(to_span(i));
        spans += 1;
        if batch.len() == 1000 {
            st.write(std::mem::take(&mut batch))?;
            if uncommitted >= 64 << 20 {
                st.commit()?;
                (commits, uncommitted) = (commits + 1, 0);
            }
        }
    }
    st.write(batch)?;
    st.commit()?;
    let s = seen();
    let (fp_now, fp_max, resident) = gate6_support::footprint();
    let counts = testing::piece_counts(&st);
    st.close()?;
    let w = accounts.as_ref().map(|[w, x]| serde_json::json!({
        "limit": w.limit(), "high": w.high(), "reserved_at_close": w.reserved(), "late": w.late(), "forced": w.forced(),
        "refusals": w.refusals(), "notes": w.notes(), "words_limit": x.limit(), "words_high": x.high(), "words_refusals": x.refusals(),
    }));
    let out = serde_json::json!({
        "data": data.file_name().map(|f| f.to_string_lossy().to_string()), "raw_bytes": raw, "pieces": pieces, "spans": spans, "commits": commits + 1,
        "writer_thread_peak_bytes": s.th_peak[WRITER_THREAD] - base.th_live[WRITER_THREAD],
        "writer_thread_peak_bytes_without_docs": s.th_nd_peak[WRITER_THREAD] - base.th_nd_live[WRITER_THREAD],
        "writer_thread_docs_peak_bytes": s.th_d_peak[WRITER_THREAD] - base.th_d_live[WRITER_THREAD],
        "tantivy_threads_peak_bytes": s.th_peak[2] - base.th_live[2],
        "process_peak_bytes_recorder": s.peak - base.live,
        "phase_writer_peak_bytes": s.ph_peak[WRITER], "phase_writer_over_reserved_bytes": s.over[WRITER],
        "phase_load_peak_bytes": s.ph_peak[Phase::Load as usize],
        "phys_footprint_now": fp_now, "phys_footprint_lifetime_max": fp_max, "resident_now": resident,
        "w": w, "piece_counts": counts.to_vec(),
        "note": "recorder blocks have a 16-byte header each; phys_footprint includes it. Not a timed run.",
    });
    std::fs::write(result, serde_json::to_string_pretty(&out).unwrap())?;
    std::fs::write(result.with_extension("sample"), sample.iter().map(|(n, w)| format!("{n}\t{w}\n")).collect::<String>())?;
    eprintln!("{out}");
    if pieces {
        assert!(s.over[WRITER] <= 0, "the writer's pieces passed their reservation by {} bytes", s.over[WRITER]);
        let w = accounts.expect("accounts");
        assert!(w[0].high() <= w[0].limit() && w[0].late() == 0);
    }
    Ok(())
}

/// The compare of two real loads (`real_load`): `GATE6_REAL_COMPARE=<store on>:<store off>:<sample file>:<result>`.
/// The digests of the two exports, and the counts and newest pages of 16 words taken from the inputs, of 4 phrases of
/// two of them, and of 4 `contains` of their middles. The result has digests and counts only.
#[test]
#[ignore = "GATE6_REAL_COMPARE=<store on>:<store off>:<sample>:<result>"]
fn real_compare() -> Result<()> {
    let Ok(spec) = std::env::var("GATE6_REAL_COMPARE") else { return Ok(()) };
    let parts: Vec<&str> = spec.split(':').collect();
    let ro = |p: &str| Store::open(p, Options { read_only: true, ..Default::default() });
    let (on, off) = (ro(parts[0])?, ro(parts[1])?);
    // 16 words, 4 phrases of two of them, 4 `contains` of their middles: a text query over the texts with a pointer
    // is a scan on this code (no fast search before gate 4), so a few hundred would take hours.
    let all: Vec<String> = std::fs::read_to_string(parts[2])?.lines().filter_map(|l| l.split('\t').nth(1).map(str::to_string)).collect();
    let words: Vec<&String> = all.iter().step_by((all.len() / 16).max(1)).take(16).collect();
    let mut texts: Vec<Text> = words.iter().map(|w| Text::words(w.as_str())).collect();
    texts.extend(words.chunks(2).take(4).filter(|p| p.len() == 2).map(|p| Text::phrase(&format!("{} {}", p[0], p[1]))));
    texts.extend(words.iter().filter(|w| w.len() > 5).take(4).map(|w| Text::contains(&w[1..w.len() - 1])));
    let (mut same, mut differ) = (0, Vec::new());
    for (k, t) in texts.iter().enumerate() {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        let page = |st: &Store| st.search_query(&SearchQuery { filter: f.clone(), limit: 50, sort: Sort::Newest, preview_chars: Some(300), ..Default::default() }).map(|p| format!("{p:?}")).map_err(|e| e.to_string());
        let a = (on.count(&f).map_err(|e| e.to_string()), page(&on));
        let b = (off.count(&f).map_err(|e| e.to_string()), page(&off));
        if a == b {
            same += 1;
        } else {
            differ.push(k);
        }
    }
    let (ea, eb) = (export_digest(&on)?, export_digest(&off)?);
    let out = serde_json::json!({
        "queries": texts.len(), "same": same, "differ_at": differ, "export_on": [ea.0.to_string(), ea.1, ea.2], "export_off": [eb.0.to_string(), eb.1, eb.2],
        "export_same": ea == eb,
    });
    std::fs::write(parts[3], serde_json::to_string_pretty(&out).unwrap())?;
    eprintln!("{out}");
    assert!(differ.is_empty() && ea == eb, "pieces on and off differ: {out}");
    Ok(())
}

/// The trial of a text that replaces an earlier one (`plan::trial`) holds its list of pieces until the text is written,
/// so its part of W is held that long too (D-g6w-2: nothing of the writer is over what it reserved).
#[test]
fn the_trial_of_a_text_is_counted_until_it_is_written() -> Result<()> {
    let _one = one();
    let d = dir("trial");
    testing::CUT_ALL.set(false);
    let (st, accounts) = open(&d, Options { load_memory_bytes: Some(0), ..manual(true) })?;
    let [w, _] = accounts.unwrap();
    let text = words("r", 10_000);
    let first = sp("t", "s", 10, &text, "");
    st.write([first.clone(), sp("t", "child", 11, &text, "")])?;
    st.commit()?;
    mark();
    st.upsert([first])?;
    st.commit()?;
    let (s, n) = (seen(), testing::piece_counts(&st));
    assert!(n[20] > 0, "the text did not keep its part: {n:?}");
    assert!(s.over[WRITER] <= 0, "{} bytes over the account ({} reserved)", s.over[WRITER], w.reserved());
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
