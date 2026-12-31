// The helpers of the tests of the documents of packs (`pack_docs.rs`, gate 3) and of the pack job (gate 5): a store with
// packs and its control, the reads of every text, made-up runs. A test file takes them in with `include!`. This is the one
// copy. The store with packs can have options of its own (`Pair::with`).

const HOUR: i64 = 3_600_000;

/// A folder of this test alone, removed when the guard goes.
struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let d = std::env::temp_dir().join(format!("magpie-pack-job-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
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
    opts: [Options; 2],
    model: Model,
    _dir: Dir,
}

impl Pair {
    fn new(tag: &str, pieces: bool, cut_all: bool) -> Pair {
        Pair::with(tag, options(pieces), None, cut_all)
    }
    /// `packed`: the options of the store with packs, when they are not those of the control.
    fn with(tag: &str, opts: Options, packed: Option<Options>, cut_all: bool) -> Pair {
        let dir = Dir::new(tag);
        let dirs = [dir.join("packed"), dir.join("control")];
        testing::CUT_ALL.set(cut_all);
        let opts = [packed.unwrap_or_else(|| opts.clone()), opts];
        let stores = [Store::open(&dirs[0], opts[0].clone()).unwrap(), Store::open(&dirs[1], opts[1].clone()).unwrap()];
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
        self.stores = Some([Store::open(&self.dirs[0], self.opts[0].clone()).unwrap(), Store::open(&self.dirs[1], self.opts[1].clone()).unwrap()]);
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
