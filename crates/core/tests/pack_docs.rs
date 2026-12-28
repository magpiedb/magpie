//! The tight pack, gate 3: reading documents (ANU-157; docs/pack-design.md sections 4, 6, 7 and 13;
//! docs/agent-pack-docs.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_docs`
//!
//! THE RULE OF THESE TESTS: a control store gets the same writes and never a pack. After the test-only publish
//! (`testing::publish_packs`) every read that gives a text is the same in both, byte for byte. The stop rule of the
//! gate is one empty or wrong text. A lost or a damaged pack file is an error with words of its own, never a text.
//!
//! More seeds: `PACK_DOCS_SEEDS=24..400`.
#![cfg(feature = "test-next-format")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

const HOUR: i64 = 3_600_000;

/// A folder of this test alone, removed when the guard goes.
struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let d = std::env::temp_dir().join(format!("magpie-pack-docs-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rng(u64);
impl Rng {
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

fn options(pieces: bool) -> Options {
    Options { commit_interval: None, durability: Durability::None, pieces, ..Default::default() }
}

/// Small frames and short runs: a small store has many frames and cut runs, and a trace lies in several of them.
fn small_shape() -> Shape {
    Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE }
}

/// Made-up words, each with a number: a text that the cutter cuts often, and that shares only what a test repeats.
fn words(rng: &mut Rng, tag: &str, n: usize) -> String {
    let mut t = String::new();
    for i in 0..n {
        match rng.below(40) {
            0 => t.push_str("Stra\u{df}e \u{130}stanbul \u{212a}elvin "), // the three bits of a frame's mask
            1 => t.push_str("\u{4f60}\u{597d}\u{4e16}\u{754c} caf\u{e9} \u{1f600} "),
            2 => t.push_str(&format!("{{\"k{i}\": \"line\\nnext\\ttab\"}} ")),
            3 => t.push_str(&format!("{} ", "x".repeat(300))), // a word too long to index
            4 => t.push('\n'),
            _ => t.push_str(&format!("{tag}w{} ", rng.below(5000))),
        }
    }
    t
}

/// What the test knows of the store: the live copies of each span, as they were written.
#[derive(Default, Clone)]
struct Model {
    spans: BTreeMap<(String, String), Vec<Span>>,
}

impl Model {
    fn traces(&self) -> Vec<String> {
        self.spans.keys().map(|k| k.0.clone()).collect::<BTreeSet<_>>().into_iter().collect()
    }
}

/// One store with packs and its control: both get every call.
struct Pair {
    stores: Option<[Store; 2]>,
    dirs: [PathBuf; 2],
    opts: Options,
    model: Model,
    _dir: Dir,
}

impl Pair {
    fn new(tag: &str, pieces: bool, cut_all: bool) -> Pair {
        let dir = Dir::new(tag);
        let dirs = [dir.join("packed"), dir.join("control")];
        let opts = options(pieces);
        testing::CUT_ALL.set(cut_all);
        let stores = dirs.clone().map(|d| Store::open(d, opts.clone()).unwrap());
        Pair { stores: Some(stores), dirs, opts, model: Model::default(), _dir: dir }
    }
    fn packed(&self) -> &Store {
        &self.stores.as_ref().unwrap()[0]
    }
    fn control(&self) -> &Store {
        &self.stores.as_ref().unwrap()[1]
    }
    fn write(&mut self, spans: Vec<Span>, upsert: bool) {
        for st in self.stores.as_ref().unwrap() {
            if upsert { st.upsert(spans.clone()) } else { st.write(spans.clone()) }.unwrap();
        }
        for s in spans {
            let copies = self.model.spans.entry((s.trace_id.clone(), s.span_id.clone())).or_default();
            if upsert {
                copies.clear();
            }
            copies.push(s);
        }
    }
    fn delete(&mut self, trace: &str) {
        for st in self.stores.as_ref().unwrap() {
            st.delete_trace(trace).unwrap();
        }
        self.model.spans.retain(|k, _| k.0 != trace);
    }
    fn commit(&self) {
        for st in self.stores.as_ref().unwrap() {
            st.commit().unwrap();
        }
    }
    fn reopen(&mut self) {
        for st in self.stores.take().unwrap() {
            st.close().unwrap();
        }
        self.stores = Some(self.dirs.clone().map(|d| Store::open(d, self.opts.clone()).unwrap()));
    }
    /// The test-only publish of these traces, in the store with packs alone.
    fn publish(&self, traces: &[String]) -> testing::Published {
        self.commit();
        testing::publish_packs(self.packed(), traces, Some(small_shape())).unwrap()
    }
    /// Rule I4 holds, and every read of the store with packs is the read of the control and what was written.
    fn same(&self, when: &str) -> testing::PackRule {
        let rule = testing::pack_rule(self.packed()).unwrap_or_else(|e| panic!("{when}: {e}"));
        same_reads(when, &reads(self.packed(), &self.model), &reads(self.control(), &self.model));
        as_written(when, self.packed(), &self.model);
        rule
    }
}

/// The lines of an export, sorted: copies with one start come in no promised order (D144).
fn lines(e: Export) -> String {
    let text: String = e.collect::<Result<_>>().unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    lines.join("\n")
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

/// EVERY read path that gives a text of a span, each with a name (docs/agent-pack-docs.md, the readers of 7.2).
fn reads(st: &Store, model: &Model) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let traces = model.traces();
    // 9: the export, whole, by trace, from a time on.
    out.push(("export".into(), lines(st.export(&ExportQuery::default()).unwrap())));
    for t in &traces {
        // 2: a whole trace.
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t).unwrap())));
        let by_trace = Filter { trace_id: Some(t.clone()), ..Default::default() };
        out.push((format!("export of {t}"), lines(st.export(&ExportQuery { filter: by_trace.clone() }).unwrap())));
        out.push((format!("export of {t} from hour 1"), lines(st.export(&ExportQuery { filter: Filter { from: Some(HOUR), ..by_trace.clone() } }).unwrap())));
        // 7: the spans of a trace, page by page, and the reader of chosen spans (MCP).
        let mut cursor = None;
        for page in 0.. {
            let list = st.trace_spans(&TraceSpansQuery { trace_id: t.clone(), limit: 7, cursor: cursor.take() }).unwrap();
            out.push((format!("trace_spans of {t}, page {page}"), json(&list)));
            match list.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        let ids: Vec<&str> = model.spans.keys().filter(|k| &k.0 == t).map(|k| k.1.as_str()).collect();
        let mapped = magpiedb::internals::map_spans(st, t, &ids, |s| format!("{s:?}")).unwrap();
        out.push((format!("map_spans of {t}"), format!("{mapped:?}")));
        // 3 and 4: pages of the spans of a trace with previews, with a small limit: the copy order decides a page.
        for n in [0, 40, KEPT_PREVIEW_CHARS + 1] {
            let (mut cursor, mut page) = (None, 0);
            loop {
                let q = SearchQuery { filter: by_trace.clone(), sort: Sort::Oldest, limit: 3, cursor: cursor.take(), preview_chars: Some(n) };
                let list = st.search_query(&q).unwrap();
                out.push((format!("search_query of {t} with {n} characters, page {page}"), format!("{:?}", list.spans)));
                match list.next_cursor {
                    Some(c) => (cursor, page) = (Some(c), page + 1),
                    None => break,
                }
            }
        }
    }
    // 1: one span.
    for (t, s) in model.spans.keys() {
        out.push((format!("get_span {t} {s}"), format!("{:?}", st.get_span(t, s).unwrap())));
    }
    for n in [0, 1, 5, 199, KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1, 1000] {
        // 3: previews of a page of spans.
        for sort in [Sort::Oldest, Sort::Newest] {
            let page = st.search_query(&SearchQuery { limit: 1000, sort, preview_chars: Some(n), ..Default::default() }).unwrap();
            out.push((format!("search_query with {n} characters, {sort:?}"), format!("{page:?}")));
        }
        // 5: previews of traces, longer than a summary keeps.
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() }).unwrap())));
    }
    // A filter of facts finds a packed span as before, and its row has its text.
    for kind in ["model_generation", "tool_call"] {
        let filter = Filter { kind: Some(kind.into()), ..Default::default() };
        out.push((format!("count of {kind}"), st.count(&filter).unwrap().to_string()));
        let page = st.search_query(&SearchQuery { filter, limit: 1000, preview_chars: Some(60), ..Default::default() }).unwrap();
        out.push((format!("search_query of {kind}"), format!("{page:?}")));
    }
    // Sessions: the texts of their first and last trace.
    out.push(("find_sessions".into(), json(&st.find_sessions(&SessionQuery { limit: 1000, ..Default::default() }).unwrap())));
    for session in ["s0", "s1", "s2"] {
        out.push((format!("get_session {session}"), json(&st.get_session(session).unwrap())));
    }
    // 8: the diff of two runs reads every step whole.
    for pair in traces.windows(2).take(6) {
        let q = DiffQuery { a: pair[0].clone(), b: pair[1].clone(), preview_chars: Some(300), ..Default::default() };
        out.push((format!("diff of {} and {}", pair[0], pair[1]), json(&st.diff_traces(&q).unwrap())));
    }
    // 10: `why` reads the texts of the runs of both groups. Its work part has a clock in it.
    if traces.len() >= 4 {
        let (a, b) = traces.split_at(traces.len() / 2);
        let q = WhyQuery { a: WhyGroup { trace_ids: Some(a.to_vec()), ..Default::default() }, b: Some(WhyGroup { trace_ids: Some(b.to_vec()), ..Default::default() }), compare: WhyCompare::Whole, ..Default::default() };
        let mut answer = serde_json::to_value(st.why_traces(&q).unwrap()).unwrap();
        answer.as_object_mut().unwrap().remove("work");
        out.push(("why".into(), answer.to_string()));
    }
    out
}

/// Stops at the first read that differs, and shows a few bytes of it.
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

/// Not only "as the control": every span comes back with a text that was written for it. A control that is wrong in
/// the same way would hide an empty text.
fn as_written(when: &str, st: &Store, model: &Model) {
    for ((t, s), copies) in &model.spans {
        let got = st.get_span(t, s).unwrap().unwrap_or_else(|| panic!("{when}: span {s} of {t} is gone"));
        assert!(copies.iter().any(|c| c.input == got.input && c.output == got.output), "{when}: span {s} of {t} has a text that nobody wrote ({} and {} bytes)", got.input.len(), got.output.len());
    }
    for t in model.traces() {
        let spans = st.get_trace(&t).unwrap();
        let want: usize = model.spans.iter().filter(|(k, _)| k.0 == t).map(|(_, c)| c.len()).sum();
        assert_eq!(spans.len(), want, "{when}: the spans of {t}");
        for got in spans {
            let copies = &model.spans[&(t.clone(), got.span_id.clone())];
            assert!(copies.iter().any(|c| c.input == got.input && c.output == got.output), "{when}: get_trace of {t}: span {} has a text that nobody wrote", got.span_id);
        }
    }
}

/// The spans of one run: a chat that grows (each step sends its whole history again), tool calls with their own
/// outputs, spans with no input, no output or no text, in one hour or over an hour line.
fn run(rng: &mut Rng, trace: &str, steps: usize, at: i64) -> Vec<Span> {
    let n = 40 + rng.below(400);
    let system = words(rng, "sys", n);
    let over_hours = rng.one_in(3);
    let mut history = system.clone();
    let mut out = Vec::new();
    for i in 0..steps {
        let start = at + i as i64 * if over_hours { HOUR / 3 } else { 1_000 } + rng.below(3) as i64;
        let kind = if i % 3 == 2 { "tool_call" } else { "model_generation" };
        let mut s = Span::new(trace, format!("{trace}-s{i:02}"), kind, start);
        s.ended_at = Some(start + 5 + rng.below(50) as i64);
        s.name = format!("step{}", i % 4);
        s.parent_span_id = (i > 0).then(|| format!("{trace}-s00"));
        s.session_id = Some(format!("s{}", rng.below(3)));
        s.user_id = Some(format!("u{}", rng.below(2)));
        (s.input_tokens, s.output_tokens) = (rng.below(900) as u64, rng.below(90) as u64);
        if rng.one_in(9) {
            (s.status, s.error) = (Status::Error, Some(format!("failed with code {}", rng.below(7))));
        }
        let n = 3 + rng.below(120);
        let said = words(rng, &format!("{trace}m{i}"), n);
        match rng.below(12) {
            0 => {}                       // no text at all
            1 => s.output = said.clone(), // no input
            2 => s.input = history.clone(),
            3 => (s.input, s.output) = ("short".into(), "ok".into()),
            _ => (s.input, s.output) = (history.clone(), said.clone()),
        }
        if kind == "model_generation" {
            history.push_str(&said);
        }
        s.attributes = rng.one_in(4).then(|| serde_json::json!({"tool": format!("t{}", rng.below(5)), "n": i}));
        out.push(s);
    }
    out
}

/// Random writes into both stores: runs, a span replaced (with the same text, another, none), a span written twice,
/// a deleted trace, commits in between.
fn traffic(p: &mut Pair, rng: &mut Rng, tag: &str, traces: usize) {
    for t in 0..traces {
        let trace = format!("{tag}t{t:02}");
        let steps = 1 + rng.below(9);
        let at = (t as i64 % 4) * HOUR + rng.below(1000) as i64 * 1_000;
        let spans = run(rng, &trace, steps, at);
        // In one write, or step by step with commits between: then a first copy is whole and a later one points.
        if rng.one_in(2) {
            p.write(spans, false);
        } else {
            for s in spans {
                p.write(vec![s], false);
                if rng.one_in(3) {
                    p.commit();
                }
            }
        }
        if rng.one_in(3) {
            p.commit();
        }
    }
    p.commit();
    let known: Vec<(String, String)> = p.model.spans.keys().cloned().collect();
    for _ in 0..traces {
        let (t, s) = known[rng.below(known.len())].clone();
        let Some(copies) = p.model.spans.get(&(t.clone(), s.clone())) else { continue };
        let mut span = copies[0].clone();
        match rng.below(7) {
            0 => p.write(vec![span], true), // the same span again
            1 => {
                span.input.push_str(&words(rng, "again", 30));
                p.write(vec![span], true);
            }
            2 => {
                (span.input, span.output) = (String::new(), String::new());
                p.write(vec![span], true);
            }
            3 => {
                span.output = words(rng, "copy", 20);
                p.write(vec![span], false); // a second copy of the span id, with the same start
            }
            4 => {
                span.started_at += 7;
                span.ended_at = span.ended_at.map(|t| t + 7);
                p.write(vec![span], false); // a second copy that starts later
            }
            5 => p.delete(&t),
            _ => {}
        }
        if rng.one_in(2) {
            p.commit();
        }
    }
    p.commit();
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_DOCS_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_DOCS_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..24,
    }
}

/// The property test of the gate. Random writes with pieces on and off, the test-only publish of some traces, then
/// every read path against the control; a reopen; writes to packed traces (late spans, replaced packed spans, deleted
/// packed traces); a second pack; a reopen; a read-only store. Rule I4 after each step.
#[test]
fn every_reader_gives_the_bytes_of_the_control() {
    let mut totals = [0u64; 8];
    let mut totals_merged = 0;
    for seed in seeds() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (seed + 1).wrapping_mul(0xD1B5_4A32_D192_ED03));
        let (pieces, cut_all) = (seed % 3 != 0, seed % 2 == 0);
        let mut p = Pair::new(&format!("prop{seed}"), pieces, cut_all);
        let traces = 5 + rng.below(8);
        traffic(&mut p, &mut rng, "a", traces);
        p.same(&format!("seed {seed}, before a pack"));
        assert_eq!(testing::pack_counts(p.packed()), [0; 4], "seed {seed}: a store with no pack reads no pack");

        // The first pack: some traces, or all.
        let all = p.model.traces();
        let chosen: Vec<String> = all.iter().filter(|_| !rng.one_in(3)).cloned().collect();
        let first = p.publish(&chosen);
        let rule = p.same(&format!("seed {seed}, after the first pack"));
        assert_eq!(rule.packed, u64::from(first.rows), "seed {seed}: each row of a new pack has its document");
        assert_eq!((rule.dead_rows, rule.packs), (0, u64::from(first.pack.is_some())), "seed {seed}");
        assert!(first.over.is_empty(), "seed {seed}: no trace of this test is over a limit: {:?}", first.over);
        p.reopen();
        p.same(&format!("seed {seed}, the first pack after a reopen"));

        // Writes to packed traces: late spans, replaced and copied packed spans, deleted packed traces. A commit that
        // touches a packed trace can need an old preview again (reader 6).
        traffic(&mut p, &mut rng, "b", 3);
        let alive: Vec<String> = chosen.iter().filter(|t| p.model.spans.keys().any(|k| &k.0 == *t)).take(4).cloned().collect();
        for t in &alive {
            let late = run(&mut rng, t, 2, 9 * HOUR).into_iter().map(|mut s| {
                s.span_id = format!("late-{}", s.span_id);
                s
            });
            p.write(late.collect(), false);
            // A span before every other one of the trace: now it gives the preview of the trace.
            let mut early = Span::new(t.clone(), format!("{t}-early"), "model_generation", -5 * HOUR);
            (early.input, early.output) = (words(&mut rng, "early", 90), words(&mut rng, "early", 90));
            p.write(vec![early], false);
            p.commit();
        }
        let rule = p.same(&format!("seed {seed}, after writes to packed traces"));
        totals[0] += rule.packed;
        totals[1] += rule.dead_rows;

        // The second pack: every trace. A trace of the first pack with new live spans gets rows in the second one.
        let second = p.publish(&p.model.traces());
        let rule = p.same(&format!("seed {seed}, after the second pack"));
        assert_eq!(rule.packed, rule.documents, "seed {seed}: every live span is packed now");
        assert_eq!(rule.packs, u64::from(first.pack.is_some()) + u64::from(second.pack.is_some()), "seed {seed}");
        p.reopen();
        // Every third seed: the segments with a deleted document are written again (a merge). The two numbers of a
        // packed span go with it, and nothing else of it comes back.
        if seed % 3 == 1 {
            for st in p.stores.as_ref().unwrap() {
                st.purge_deleted().unwrap();
            }
            totals_merged += 1;
        }
        let rule = p.same(&format!("seed {seed}, both packs after a reopen"));
        totals[2] += rule.packed;
        totals[3] += rule.rows;
        totals[4] += rule.dead_rows;
        totals[5] += rule.packs;
        let counts = testing::pack_counts(p.packed());
        totals[6] += counts[1];
        totals[7] += counts[2];

        // A read-only store on the same folder, while the writer is open: the same reads.
        let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
        same_reads(&format!("seed {seed}, a read-only store"), &reads(&reader, &p.model), &reads(p.control(), &p.model));
        testing::pack_rule(&reader).unwrap();
        drop(reader);
        testing::CUT_ALL.set(false);
    }
    println!("pack_docs: packed documents after the late writes {}, dead rows then {}; at the end: packed documents {}, rows {}, dead rows {}, packs {}, frames unpacked {}, rows read {}", totals[0], totals[1], totals[2], totals[3], totals[4], totals[5], totals[6], totals[7]);
    assert!(totals_merged > 0 || seeds() != (0..24));
    if seeds() == (0..24) {
        // The cases must be there: a test with no dead row, or with one frame for each pack, tests less than it says.
        assert!(totals[2] >= 500 && totals[4] >= 20 && totals[5] >= 40 && totals[6] >= 5 * totals[5], "the property test lost its cases: {totals:?}");
    }
}

/// A fixed store for the tests below: 6 runs of 8 steps with texts that grow, all packed, with many frames.
fn fixed(tag: &str, pieces: bool) -> (Pair, testing::Published) {
    let mut p = Pair::new(tag, pieces, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    let done = p.publish(&p.model.traces());
    assert_eq!(done.traces.len(), 6);
    (p, done)
}

fn pack_path(p: &Pair, file: &str) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs").join(file)
}

/// Section 4: what a packed document is. Both numbers, no text and no field of pieces (rule I4 reads every word list),
/// the facts as they were. And the payload names the pack: id, generation, file name, length.
#[test]
fn a_packed_document_has_its_two_numbers_and_no_text() {
    for pieces in [true, false] {
        let (p, done) = fixed(&format!("doc{pieces}"), pieces);
        let rule = p.same("all packed");
        assert_eq!((rule.packed, rule.documents, rule.dead_rows, rule.packs), (48, 48, 0, 1));
        assert_eq!(rule.rows, u64::from(done.rows));
        // The file is in `packs/`, with the name and the length that the commit names.
        let named = testing::packs(p.packed());
        assert_eq!(named.len(), 1);
        let (id, generation, file, len) = named[0].clone();
        assert_eq!((id, generation, &file), (done.pack.unwrap(), 0, &done.file));
        assert_eq!(std::fs::metadata(pack_path(&p, &file)).unwrap().len(), len);
        assert_eq!(len, done.bytes);
        let hex = file.strip_prefix("0-0-").and_then(|r| r.strip_suffix(".pack")).expect("the form of section 4");
        assert!(hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()), "{file}");
        // A filter of facts and the sums see a packed span as before.
        for kind in ["model_generation", "tool_call"] {
            let f = Filter { kind: Some(kind.into()), ..Default::default() };
            assert_eq!(p.packed().count(&f).unwrap(), p.control().count(&f).unwrap());
        }
        let sums = |st: &Store| json(&st.aggregate(&Filter::default(), GroupBy::Field(StrField::Kind), &[Metric::InputTokens, Metric::OutputTokens, Metric::DurationMs]).unwrap());
        assert_eq!(sums(p.packed()), sums(p.control()));
        // The text left the index: the documents of the control hold it, these do not.
        // (`documents` reads a packed span whole, through `Texts`: each text is one value then.)
        let stored = |st: &Store| -> usize { testing::documents(st).unwrap().iter().map(|d| ["input", "output"].iter().filter(|name| d.stored.iter().any(|(n, _)| n == *name)).count()).sum() };
        assert!(stored(p.control()) > 40);
        assert_eq!(stored(p.packed()), stored(p.control()));
    }
}

/// The payload: a later commit carries the list on (section 4), also a commit that changes only the traces index
/// first, a merge, and an open that applies a log.
#[test]
fn every_later_commit_names_the_packs() {
    let (mut p, done) = fixed("carry", true);
    let named = testing::packs(p.packed());
    let mut rng = Rng(5);
    for round in 0..4 {
        p.write(run(&mut rng, &format!("new{round}"), 3, 20 * HOUR), false);
        p.commit();
        assert_eq!(testing::packs(p.packed()), named, "round {round}");
    }
    p.reopen();
    assert_eq!(testing::packs(p.packed()), named, "after a reopen");
    p.delete("t0");
    p.commit();
    assert_eq!(testing::packs(p.packed()), named, "after a delete");
    let rule = p.same("after later commits");
    assert_eq!(rule.dead_rows, 8, "the rows of the deleted trace are dead: no live document names them");
    // The next pack gets the next id, never an old one.
    let next = p.publish(&p.model.traces());
    assert_eq!(next.pack, Some(done.pack.unwrap() + 1));
    assert_eq!(testing::packs(p.packed()).len(), 2);
    p.same("after the next pack");
}

/// Packs off: a store that never published has no folder `packs/`, and its payloads have no word of a pack.
#[test]
fn a_store_with_no_pack_has_no_new_file_and_no_new_byte_in_its_payload() {
    let mut p = Pair::new("off", true, true);
    let mut rng = Rng(3);
    traffic(&mut p, &mut rng, "x", 6);
    p.reopen();
    let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    assert!(!live.join("packs").exists());
    for meta in [live.join("meta.json"), live.join("traces").join("meta.json")] {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload = meta["payload"].as_str().expect("a commit of the store");
        assert!(!payload.contains("pack"), "{payload}");
    }
    assert_eq!(testing::packs(p.packed()), vec![]);
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert_eq!((rule.packed, rule.packs, rule.rows), (0, 0, 0));
    // A publish of no trace, and of a trace that is not there, changes nothing.
    let none = testing::publish_packs(p.packed(), &["no such trace".to_string()], None).unwrap();
    assert_eq!((none.pack, none.rows), (None, 0));
    assert!(!live.join("packs").join("x").exists() && testing::packs(p.packed()).is_empty());
}

/// Reader 12 and step 8 of 6.2: an hour that is written again (a rebuild) has packed and live spans. The packed ones
/// stay as they are; before the condition "has no `pk_row`" they came back with an empty text.
#[test]
fn a_rebuild_of_an_hour_leaves_its_packed_spans() {
    let (mut p, _) = fixed("rebuild", true);
    let before = testing::pack_rule(p.packed()).unwrap();
    // From now on every write marks its hour dirty: the commit writes the hour again.
    p.commit();
    testing::dirty(p.packed(), 1);
    let mut rng = Rng(11);
    for t in 0..6 {
        let late = run(&mut rng, &format!("t{t}"), 3, t as i64 * HOUR / 2 + 100).into_iter().map(|mut s| {
            s.span_id = format!("late-{}", s.span_id);
            s
        });
        p.write(late.collect(), false);
    }
    p.commit();
    assert!(testing::rebuild_counts(p.packed())[1] >= 6, "the test must rebuild hours: {:?}", testing::rebuild_counts(p.packed()));
    let after = p.same("after the rebuild of hours with packed spans");
    assert_eq!((after.packed, after.dead_rows), (before.packed, 0), "every packed document is still there, and still packed");
    assert_eq!(after.documents, before.documents + 18);
    testing::dirty(p.packed(), 0);
    p.reopen();
    p.same("the rebuilt hours after a reopen");
}

/// Reader 11 and step 7 of 6.2: a packed span is replaced, with the same text, with another text, with none. The old
/// document goes, its row is dead, and the new document is live and owns its text.
#[test]
fn a_packed_span_that_is_replaced() {
    for pieces in [true, false] {
        let (mut p, _) = fixed(&format!("replace{pieces}"), pieces);
        let pick = |p: &Pair, t: &str, i: usize| p.model.spans[&(t.to_string(), format!("{t}-s{i:02}"))][0].clone();
        let same = pick(&p, "t1", 4);
        let mut other = pick(&p, "t2", 5);
        other.input = format!("{} and more words at its end", other.input);
        let mut none = pick(&p, "t3", 6);
        (none.input, none.output) = (String::new(), String::new());
        p.write(vec![same, other, none], true);
        p.commit();
        let rule = p.same("after the replaced spans");
        assert_eq!((rule.dead_rows, rule.packed, rule.documents), (3, 45, 48));
        p.reopen();
        p.same("the replaced spans after a reopen");
    }
}

/// Step 5 of 6.2: right after the publish the writer knows nothing of the packed traces. A span with the old prompt
/// owns its text: a pointer into a pack would be a lost text.
#[test]
fn a_span_with_the_old_prompt_right_after_the_publish_owns_its_text() {
    let (mut p, _) = fixed("prompt", true);
    for t in ["t0", "t4"] {
        let mut again = p.model.spans[&(t.to_string(), format!("{t}-s06"))][0].clone();
        again.span_id = format!("{t}-again");
        again.started_at += 1;
        p.write(vec![again.clone()], false); // no commit and no reopen between the publish and this write
        let mut second = again;
        second.span_id = format!("{t}-again2");
        p.write(vec![second], false);
    }
    p.commit();
    p.same("spans with the old prompt after the publish");
    p.reopen();
    p.same("the same after a reopen");
}

/// Section 7.1: a snapshot is a searcher and its packs. A read-only store that was open before the publish follows
/// it: after its reload every span has its text, and the pack it reads is the one of its own commit.
#[test]
fn a_reader_that_follows_the_writer_gets_the_packs_of_its_commit() {
    let mut p = Pair::new("follow", true, true);
    let mut rng = Rng(21);
    for t in 0..5 {
        p.write(run(&mut rng, &format!("t{t}"), 6, t as i64 * HOUR), false);
    }
    p.commit();
    let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
    same_reads("a reader before the pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    assert!(testing::packs(&reader).is_empty());
    let done = p.publish(&p.model.traces()[..3]);
    reader.refresh().unwrap();
    assert_eq!(testing::packs(&reader).len(), 1);
    same_reads("a reader after the first pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    assert_eq!(testing::pack_rule(&reader).unwrap().packed, u64::from(done.rows));
    p.write(run(&mut rng, "t9", 4, 3 * HOUR), false);
    p.publish(&p.model.traces());
    reader.refresh().unwrap();
    assert_eq!(testing::packs(&reader).len(), 2);
    same_reads("a reader after the second pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    let rule = testing::pack_rule(&reader).unwrap();
    assert_eq!(rule.packed, rule.documents);
}

/// Section 7.1, in the writer's own store: a read that began before a publish ends with the texts of its snapshot. An
/// export that was opened before the first pack reads the old documents; one that was opened after it holds that
/// pack, also when the next pack is published and the segments are written again while it runs.
#[test]
fn an_export_that_is_open_over_a_publish_gives_its_snapshot() {
    let mut p = Pair::new("open", true, true);
    let mut rng = Rng(31);
    for t in 0..6 {
        p.write(run(&mut rng, &format!("t{t}"), 7, t as i64 * HOUR), false);
        p.commit();
    }
    let want = lines(p.control().export(&ExportQuery::default()).unwrap());
    let before = p.packed().export(&ExportQuery::default()).unwrap();
    p.publish(&p.model.traces()[..3]);
    let between = p.packed().export(&ExportQuery::default()).unwrap();
    p.publish(&p.model.traces());
    p.delete("t5");
    p.commit();
    p.packed().purge_deleted().unwrap();
    assert_eq!(testing::packs(p.packed()).len(), 2);
    let after = p.packed().export(&ExportQuery::default()).unwrap();
    assert!(lines(before) == want, "an export from before the first pack");
    assert!(lines(between) == want, "an export from between the two packs");
    assert!(lines(after) == lines(p.control().export(&ExportQuery::default()).unwrap()), "an export of the store as it is now");
}

fn io_error(e: &Error) -> (std::io::ErrorKind, String) {
    match e {
        Error::Io(e) => (e.kind(), e.to_string()),
        other => panic!("not an error of a file: {other}"),
    }
}

/// A LOST pack file. The store that had it open still reads it (the snapshot holds the file). Every later open says
/// which file is gone, and opens nothing: a store never shows a span whose text it cannot give.
#[test]
fn a_lost_pack_file_stops_the_open_with_its_name() {
    let (mut p, done) = fixed("lost", true);
    let path = pack_path(&p, &done.file);
    let kept = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // The open store has the file open: its reads are still right.
    p.same("the file is gone, the store is open");
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    testing::READ_WAIT_MS.store(300, Relaxed);
    for read_only in [false, true] {
        let Err(e) = Store::open(&p.dirs[0], Options { read_only, ..p.opts.clone() }) else { panic!("a store with a lost pack opened (read-only: {read_only})") };
        let (kind, text) = io_error(&e);
        assert_eq!(kind, std::io::ErrorKind::NotFound, "{text}");
        assert!(text.contains(&format!("pack file packs/{} is not there", done.file)) && text.contains("the store is damaged"), "{text}");
    }
    // The refused opens changed nothing: with the file back, the store opens and reads as before.
    std::fs::write(&path, &kept).unwrap();
    p.stores = Some(p.dirs.clone().map(|d| Store::open(d, p.opts.clone()).unwrap()));
    p.same("the file is back");
    testing::READ_WAIT_MS.store(10_000, Relaxed);
}

/// A file of another length than the commit names (cut, or with bytes after its end) stops the open too.
#[test]
fn a_pack_file_of_another_length_stops_the_open() {
    let (mut p, done) = fixed("cut", false);
    let path = pack_path(&p, &done.file);
    let kept = std::fs::read(&path).unwrap();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    for bytes in [&kept[..kept.len() - 1], &kept[..kept.len() / 2], &[&kept[..], &[0u8][..]].concat()[..], &[][..]] {
        std::fs::write(&path, bytes).unwrap();
        let Err(e) = Store::open(&p.dirs[0], p.opts.clone()) else { panic!("a store with a pack of {} bytes opened", bytes.len()) };
        let (kind, text) = io_error(&e);
        assert_eq!(kind, std::io::ErrorKind::InvalidData, "{text}");
        assert!(text.contains(&format!("the store is damaged: pack file packs/{}", done.file)) && text.contains(&format!("and the commit names a file of {} bytes", kept.len())), "{text}");
    }
}

/// Every span of the store with packs: its texts are those of the control, or the read is an error that names the
/// damaged file. Never another text, never an empty one. Returns (right, errors).
fn right_or_an_error(when: &str, st: &Store, p: &Pair, file: &str) -> (usize, usize) {
    let (mut right, mut errors) = (0, 0);
    let mut check = |what: String, got: Result<String>, want: String| match got {
        Ok(text) => {
            assert!(text == want, "{when}: {what} gave another text than the control ({} and {} bytes)", text.len(), want.len());
            right += 1;
        }
        Err(e) => {
            let (kind, text) = io_error(&e);
            assert_eq!(kind, std::io::ErrorKind::InvalidData, "{when}: {what}: {text}");
            assert!(text.contains(&format!("the store is damaged: pack file packs/{file}")), "{when}: {what}: {text}");
            errors += 1;
        }
    };
    for (t, s) in p.model.spans.keys() {
        check(format!("get_span {t} {s}"), st.get_span(t, s).map(|x| format!("{x:?}")), format!("{:?}", p.control().get_span(t, s).unwrap()));
    }
    for t in p.model.traces() {
        check(format!("get_trace {t}"), st.get_trace(&t).map(|x| format!("{x:?}")), format!("{:?}", p.control().get_trace(&t).unwrap()));
        let f = Filter { trace_id: Some(t.clone()), ..Default::default() };
        let export = |st: &Store| st.export(&ExportQuery { filter: f.clone() }).and_then(|e| e.collect::<Result<String>>()).map(|text| {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            lines.join("\n")
        });
        check(format!("export of {t}"), export(st), export(p.control()).unwrap());
        let page = |st: &Store| st.search_query(&SearchQuery { filter: f.clone(), limit: 100, preview_chars: Some(80), ..Default::default() }).map(|x| format!("{x:?}"));
        check(format!("previews of {t}"), page(st), page(p.control()).unwrap());
    }
    let traces = |st: &Store| st.find_traces(&TraceQuery { limit: 100, preview_chars: Some(500), ..Default::default() }).map(|x| format!("{x:?}"));
    check("find_traces with long previews".into(), traces(st), traces(p.control()).unwrap());
    (right, errors)
}

/// A DAMAGED pack file: one bit changed, at places all over the file. The store opens (nothing of a pack is read at
/// an open). A read whose frame, start text, directory or footer is damaged is an error that names the file; every
/// other read gives the right text. No read gives an empty or another text.
#[test]
fn a_damaged_pack_file_is_an_error_of_the_read_and_never_a_text() {
    let (mut p, done) = fixed("damaged", true);
    let path = pack_path(&p, &done.file);
    let good = std::fs::read(&path).unwrap();
    let control_dir = p.dirs[1].clone();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    // The control stays open for the whole test; the damaged store is opened again for each change.
    let control = Store::open(&control_dir, p.opts.clone()).unwrap();
    let dummy = Store::open(Dir::new("dummy").join("s"), p.opts.clone()).unwrap();
    p.stores = Some([dummy, control]);
    let (mut all_right, mut some_wrong, mut all_wrong) = (0, 0, 0);
    let places: Vec<usize> = (0..good.len()).step_by((good.len() / 90).max(1)).chain(good.len() - 60..good.len()).collect();
    for (n, at) in places.iter().enumerate() {
        let mut bad = good.clone();
        bad[*at] ^= 1 << (n % 8);
        std::fs::write(&path, &bad).unwrap();
        let st = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap_or_else(|e| panic!("byte {at}: a damaged pack must not stop the open: {e}"));
        let (right, errors) = right_or_an_error(&format!("bit {} of byte {at}", n % 8), &st, &p, &done.file);
        match (right, errors) {
            (_, 0) => all_right += 1, // a change that no read sees: a list, a page, or a bit that zstd does not read
            (0, _) => all_wrong += 1,
            _ => some_wrong += 1,
        }
    }
    println!("pack_docs: {} changed bits: {all_right} seen by no read of a text, {some_wrong} an error of some reads (a frame), {all_wrong} an error of every read (the start text, the directory, the footer)", places.len());
    assert!(some_wrong >= 3 && all_wrong >= 10, "the changes must reach a frame and the parts of an open: {all_right} {some_wrong} {all_wrong}");
    // The good file again: every read is right.
    std::fs::write(&path, &good).unwrap();
    let st = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
    assert_eq!(right_or_an_error("the good file", &st, &p, &done.file).1, 0);
}

/// A pack file of another pack under the right name (the same length is not the same file): the footer is compared
/// with the commit at the first read.
#[test]
fn another_pack_under_the_name_of_the_commit_is_refused() {
    let (mut p, done) = fixed("other", true);
    let path = pack_path(&p, &done.file);
    let mut bytes = std::fs::read(&path).unwrap();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    // The checksum of the footer in the tail is another one: 4 bytes, 12 before the end.
    let at = bytes.len() - 12;
    bytes[at] ^= 0x55;
    std::fs::write(&path, &bytes).unwrap();
    let st = Store::open(&p.dirs[0], p.opts.clone()).unwrap();
    let e = st.get_span("t0", "t0-s01").unwrap_err();
    let (kind, text) = io_error(&e);
    assert_eq!(kind, std::io::ErrorKind::InvalidData);
    assert!(text.contains("its footer has the checksum") && text.contains("and the commit names a file with") && text.contains("span \"t0-s01\" of trace \"t0\""), "{text}");
    // A span with no text of its own is packed too: its read is the same error, not an empty span.
    assert!(st.get_trace("t3").is_err() && st.export(&ExportQuery::default()).and_then(|e| e.collect::<Result<String>>()).is_err());
    // A list with no text reads no pack.
    assert_eq!(st.search_query(&SearchQuery { limit: 100, ..Default::default() }).unwrap().spans.len(), 48);
}

/// The limits of a trace (5.1) in the test publish: a trace with a row over 4 MiB stays live, whole, and reads as
/// before. The other traces are packed.
#[test]
fn a_trace_over_a_limit_stays_live() {
    let mut p = Pair::new("over", false, false);
    let mut big = Span::new("big", "big-s0", "model_generation", 10);
    big.input = "a long text of one row. ".repeat((4 << 20) / 24 + 10);
    let mut small = Span::new("big", "big-s1", "model_generation", 20);
    (small.input, small.output) = ("the small span of the big trace".into(), "its output".into());
    p.write(vec![big, small], false);
    let mut rng = Rng(8);
    p.write(run(&mut rng, "t0", 5, HOUR), false);
    let done = testing::publish_packs(p.packed(), &p.model.traces(), None).map_err(|e| e.to_string());
    p.commit();
    let done = done.unwrap();
    assert_eq!((done.traces.as_slice(), done.over.as_slice()), (&["t0".to_string()][..], &[("big".to_string(), "Row".to_string())][..]));
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert_eq!((rule.packed, rule.documents), (5, 7));
    for st in p.stores.as_ref().unwrap() {
        assert_eq!(st.get_span("big", "big-s0").unwrap().unwrap().input.len(), ((4 << 20) / 24 + 10) * 24);
    }
    assert_eq!(format!("{:?}", p.packed().get_trace("t0").unwrap()), format!("{:?}", p.control().get_trace("t0").unwrap()));
    assert_eq!(p.packed().get_span("big", "big-s1").unwrap(), p.control().get_span("big", "big-s1").unwrap());
}

/// Reader 13: a packed span is no candidate of the scan (it has no recipe), so the second resolver never gets one.
/// Since gate 6b a text condition finds a packed span all the same: the search inside packs answers for it
/// (docs/agent-pack-store-search.md). Before, this test was `a_text_condition_reads_no_packed_span_yet` and held a
/// count of 0.
#[test]
fn a_text_condition_finds_a_packed_span_through_its_pack() {
    let (p, _) = fixed("scan", true);
    // A word that the texts of the store have: the control finds it.
    let text = &p.model.spans[&("t2".to_string(), "t2-s00".to_string())][0].input;
    let known = text.split(' ').find(|w| w.starts_with("sysw")).expect("a made-up word of the prompt");
    let word = Filter { text: Some(Text::Words(known.into())), ..Default::default() };
    let before = testing::pack_counts(p.packed());
    let (packed, control) = (p.packed().count(&word).unwrap(), p.control().count(&word).unwrap());
    assert!(control > 0, "the control finds {known:?}");
    assert_eq!(packed, control, "a text condition finds the packed spans that the control finds");
    // The answer came from the pack: it was opened. The scan of the live part read no row of it.
    let after = testing::pack_counts(p.packed());
    assert_eq!(after[0], before[0] + 1, "the search opened the pack");
    assert_eq!(after[2], before[2], "the scan read no row of a pack");
    // And `not` around the text: every span is packed, so the two answers add up to all of them.
    let not = Filter { not: Some(Box::new(word.clone())), ..Default::default() };
    assert_eq!(p.packed().count(&not).unwrap(), p.control().count(&not).unwrap());
    assert_eq!(p.packed().count(&not).unwrap() + packed, 48);
}
