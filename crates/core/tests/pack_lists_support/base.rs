// The helpers of `tests/pack_store_search.rs` (gate 6b), lines 13 to 375, copied for the tests of gate 7
// (`tests/pack_lists.rs`, `tests/pack_lists_memory.rs`): the made-up runs, the pair of a store with packs and its
// control, the random filters. A test file takes them in with `include!`. Change both copies together.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;
use serde_json::{json, Value};

const HOUR: i64 = 3_600_000;

/// A folder of this test alone, removed when the guard goes.
struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let d = std::env::temp_dir().join(format!("magpie-pack-store-search-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// SplitMix64.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_STORE_SEARCH_SEEDS") {
        Ok(v) => {
            let (a, b) = v.split_once("..").expect("PACK_STORE_SEARCH_SEEDS=from..to");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..12,
    }
}

/// Small frames and short runs: a small store has many frames, and a border of a time range cuts some of them.
fn small_shape() -> Shape {
    Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE }
}

const KINDS: [&str; 3] = ["model_generation", "tool_call", "agent_run"];
const MODELS: [&str; 3] = ["m-small", "m-large", "m-other"];
const USERS: [&str; 4] = ["u0", "u1", "u2", "u3"];
const TAGS: [&str; 4] = ["red", "green", "blue", "prod"];
const PLANS: [&str; 2] = ["pro", "free"];
const NAMES: [&str; 4] = ["plan", "search", "answer", "check"];

/// Made-up words from a small list, so a question often has rows. Some parts are hard for the words of a text:
/// letters that change with their case, signs of several bytes, a JSON escape, a word too long to index.
fn words(rng: &mut Rng, least: usize, more: usize) -> String {
    let n = least + rng.below(more);
    let mut t = String::new();
    for i in 0..n {
        match rng.below(60) {
            0 => t.push_str("Stra\u{df}e \u{130}stanbul \u{212a}elvin "),
            1 => t.push_str("\u{4f60}\u{597d}\u{4e16}\u{754c} caf\u{e9} \u{1f600} "),
            2 => t.push_str(&format!("{{\"k{i}\": \"line\\nnext\\ttab\"}} ")),
            3 => t.push_str(&format!("{} ", "x".repeat(300))),
            4 => t.push('\n'),
            5 => t.push_str(&format!("getUser{}ById(order_{}) ", rng.below(9), rng.below(9))),
            6 => t.push_str(&format!("mail{}@example.com ", rng.below(9))),
            _ => t.push_str(&format!("kw{} ", rng.below(140))),
        }
    }
    t
}

/// The spans of one run: a chat that grows (each step sends its history again, so a store with pieces has
/// pointers), tool calls with their own outputs, failed spans with an error text, spans with no text.
fn run(rng: &mut Rng, trace: &str, steps: usize, at: i64) -> Vec<Span> {
    let steps = if steps == 0 { 3 + rng.below(6) } else { steps };
    let system = words(rng, 20, 160);
    let over_hours = rng.one_in(3);
    let (user, session) = (*rng.pick(&USERS), format!("s{}", rng.below(3)));
    let mut history = system.clone();
    let mut out = Vec::new();
    for i in 0..steps {
        let start = at + i as i64 * if over_hours { HOUR / 3 } else { 1_000 } + rng.below(3) as i64;
        let mut s = Span::new(trace, format!("{trace}-s{i:02}"), if i == 0 { "agent_run" } else { *rng.pick(&KINDS[..2]) }, start);
        s.ended_at = Some(start + 5 + rng.below(50) as i64);
        s.name = rng.pick(&NAMES).to_string();
        s.parent_span_id = (i > 0 && !rng.one_in(8)).then(|| format!("{trace}-s00"));
        s.session_id = Some(session.clone());
        s.user_id = Some(user.to_string());
        s.model = (s.kind == "model_generation").then(|| rng.pick(&MODELS).to_string());
        s.tags = TAGS.iter().filter(|_| rng.one_in(4)).map(|t| t.to_string()).collect();
        s.input_tokens = rng.below(900) as u64;
        s.output_tokens = rng.below(300) as u64;
        s.attributes = rng.one_in(3).then(|| json!({"plan": *rng.pick(&PLANS), "tries": rng.below(3)}));
        if rng.one_in(5) {
            s.status = Status::Error;
            s.error = Some(format!("timeout after {} ms: {}", rng.below(4) * 100, words(rng, 3, 1)));
        }
        match rng.below(8) {
            0 => {} // no text
            1 => s.output = words(rng, 1, 30),
            2 => s.input = words(rng, 1, 30),
            _ => {
                s.input = history.clone();
                s.output = words(rng, 3, 40);
                history.push_str(&s.output);
                history.push_str(&words(rng, 2, 12));
            }
        }
        out.push(s);
    }
    out
}

/// One store with packs and its control: both get every call.
struct Pair {
    stores: Option<[Store; 2]>,
    dirs: [PathBuf; 2],
    opts: Options,
    /// Every text that was ever written, also of spans that were replaced or deleted since: the questions come
    /// from them.
    pool: Vec<String>,
    traces: BTreeSet<String>,
    _dir: Dir,
}

impl Pair {
    fn new(tag: &str, pieces: bool) -> Pair {
        let dir = Dir::new(tag);
        let dirs = [dir.0.join("packed"), dir.0.join("control")];
        let opts = Options { commit_interval: None, durability: Durability::None, pieces, ..Default::default() };
        let stores = dirs.clone().map(|d| Store::open(d, opts.clone()).unwrap());
        Pair { stores: Some(stores), dirs, opts, pool: Vec::new(), traces: BTreeSet::new(), _dir: dir }
    }
    fn packed(&self) -> &Store {
        &self.stores.as_ref().unwrap()[0]
    }
    fn control(&self) -> &Store {
        &self.stores.as_ref().unwrap()[1]
    }
    fn both(&self) -> &[Store; 2] {
        self.stores.as_ref().unwrap()
    }
    fn write(&mut self, spans: Vec<Span>, upsert: bool) {
        for st in self.both() {
            if upsert { st.upsert(spans.clone()) } else { st.write(spans.clone()) }.unwrap();
        }
        for s in spans {
            self.traces.insert(s.trace_id);
            self.pool.extend([s.input, s.output].into_iter().filter(|t| !t.is_empty()));
            self.pool.extend(s.error);
        }
    }
    fn commit(&self) {
        for st in self.both() {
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
    fn live_traces(&self) -> Vec<String> {
        let all = self.control().find_trace_ids(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap();
        all.trace_ids
    }
}

/// Some runs, with scores, in both stores.
fn traffic(p: &mut Pair, rng: &mut Rng, tag: &str, traces: usize) {
    for t in 0..traces {
        let trace = format!("{tag}{t}");
        let at = (t as i64 + rng.below(3) as i64) * HOUR / 2;
        let spans = run(rng, &trace, 0, at);
        p.write(spans, false);
        let scores: Vec<Score> = serde_json::from_value(json!([{"traceId": trace, "name": "quality", "value": rng.below(100) as f64 / 100.0, "at": t as i64 * 1000}])).unwrap();
        for st in p.both() {
            st.write_scores(scores.clone()).unwrap();
        }
        if rng.one_in(3) {
            p.commit();
        }
    }
    p.commit();
}

/// A piece of a text that was written: the words of a question. `kind`: 0 one word, 1 two words apart, 2 a phrase,
/// 3 the start of a word, 4 a part inside a word, 5 a phrase whose ends are parts of words, 6 a word that no text has.
fn text_of(rng: &mut Rng, pool: &[String], kind: usize) -> Value {
    let cut = |t: &str, from: usize, to: usize| -> String { t.chars().skip(from).take(to.saturating_sub(from)).collect() };
    let tokens = |rng: &mut Rng, n: usize| -> Vec<String> {
        for _ in 0..20 {
            let all: Vec<&str> = rng.pick(pool).split_whitespace().collect();
            if all.len() >= n {
                let at = rng.below(all.len() - n + 1);
                return all[at..at + n].iter().map(|w| w.to_string()).collect();
            }
        }
        vec!["kw1".to_string(); n]
    };
    match kind {
        0 => json!({"words": tokens(rng, 1)[0]}),
        1 => json!({"words": format!("{} {}", tokens(rng, 1)[0], tokens(rng, 1)[0])}),
        2 => {
            let n = 2 + rng.below(4);
            json!({"phrase": tokens(rng, n).join(" ")})
        }
        3 => {
            let n = 1 + rng.below(3);
            let mut t = tokens(rng, n);
            let last = t.pop().unwrap();
            let keep = 1 + rng.below(last.chars().count());
            t.push(cut(&last, 0, keep));
            json!({"prefix": t.join(" ")})
        }
        4 => {
            let w = &tokens(rng, 1)[0];
            let n = w.chars().count();
            let from = rng.below(n);
            json!({"contains": cut(w, from, from + 1 + rng.below(n - from))})
        }
        5 => {
            let n = 2 + rng.below(3);
            let mut t = tokens(rng, n);
            let first = t.remove(0);
            let from = rng.below(first.chars().count());
            t.insert(0, cut(&first, from, usize::MAX));
            let last = t.pop().unwrap();
            let keep = 1 + rng.below(last.chars().count());
            t.push(cut(&last, 0, keep));
            json!({"contains": t.join(" ")})
        }
        _ => json!({"words": format!("zzq{}", rng.below(50))}),
    }
}

/// One level of a filter: some conditions, most often with a text. `texts` counts the kinds of text that were made.
fn level(rng: &mut Rng, pool: &[String], texts: &mut [u64; 7]) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    if !rng.one_in(4) {
        let kind = rng.below(7);
        texts[kind] += 1;
        m.insert("text".into(), text_of(rng, pool, kind));
    }
    if rng.one_in(5) {
        m.insert("kind".into(), json!(*rng.pick(&KINDS)));
    }
    if rng.one_in(10) {
        m.insert("model".into(), json!(*rng.pick(&MODELS)));
    }
    if rng.one_in(8) {
        m.insert("userId".into(), json!(*rng.pick(&USERS)));
    }
    if rng.one_in(10) {
        m.insert("tag".into(), json!(*rng.pick(&TAGS)));
    }
    if rng.one_in(10) {
        m.insert("name".into(), json!(*rng.pick(&NAMES)));
    }
    if rng.one_in(8) {
        m.insert("hasError".into(), json!(rng.one_in(2)));
    }
    if rng.one_in(16) {
        m.insert("rootOnly".into(), json!(true));
    }
    if rng.one_in(16) {
        m.insert("attributes".into(), json!({"plan": *rng.pick(&PLANS)}));
    }
    if rng.one_in(12) {
        m.insert("errorText".into(), json!({"words": *rng.pick(&["timeout", "ms", "kw7"])}));
    }
    if rng.one_in(4) {
        // Borders inside the runs: a frame of a pack is cut by them.
        let a = rng.below(8) as i64 * HOUR / 2 + rng.below(3) as i64 * 1_000 + rng.below(3) as i64;
        match rng.below(3) {
            0 => m.insert("from".into(), json!(a)),
            1 => m.insert("to".into(), json!(a)),
            _ => {
                m.insert("from".into(), json!(a));
                m.insert("to".into(), json!(a + (1 + rng.below(5)) as i64 * HOUR / 2))
            }
        };
    }
    m
}

/// A filter that is a tree, to 3 levels: `and`, `or` and `not` around levels.
fn tree(rng: &mut Rng, pool: &[String], depth: usize, texts: &mut [u64; 7]) -> Value {
    let mut m = level(rng, pool, texts);
    if depth < 3 {
        if rng.one_in(4) {
            let n = 1 + rng.below(2);
            m.insert("and".into(), Value::Array((0..n).map(|_| tree(rng, pool, depth + 1, texts)).collect()));
        }
        if rng.one_in(4) {
            let n = 1 + rng.below(3);
            m.insert("or".into(), Value::Array((0..n).map(|_| tree(rng, pool, depth + 1, texts)).collect()));
        }
        if rng.one_in(3) {
            m.insert("not".into(), tree(rng, pool, depth + 1, texts));
        }
    }
    Value::Object(m)
}

fn has_text(f: &Value) -> bool {
    match f {
        Value::Object(m) => m.iter().any(|(k, v)| k == "text" || (k != "attributes" && has_text(v))),
        Value::Array(a) => a.iter().any(has_text),
        _ => false,
    }
}

fn filter(f: &Value) -> Filter {
    serde_json::from_value(f.clone()).unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn said<T: serde::Serialize>(r: Result<T>) -> String {
    match r {
        Ok(v) => serde_json::to_string(&v).unwrap(),
        Err(e) => format!("ERROR {e}"),
    }
}

fn lines(e: Result<Export>) -> String {
    let text: Result<String> = e.and_then(|e| e.collect());
    match text {
        Ok(text) => {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            lines.join("\n")
        }
        Err(e) => format!("ERROR {e}"),
    }
}

/// EVERY caller that decides something by a text condition and changes nothing, each with a name
