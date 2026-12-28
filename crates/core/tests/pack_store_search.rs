//! The tight pack, gate 6b: search in a store with packs (ANU-157; docs/pack-design.md sections 8 and 13;
//! docs/agent-pack-store-search.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_store_search -- --nocapture`
//!
//! THE RULE OF THESE TESTS: a control store gets the same writes and never a pack. Every caller that decides
//! something by a text condition gives the answer of the control. The stop rule of the gate: one wrong count, a
//! count that depends on the order of the packs, one deleted trace that the control keeps.
//!
//! Made-up text only. More seeds: `PACK_STORE_SEARCH_SEEDS=12..200`.
#![cfg(feature = "test-next-format")]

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
/// (docs/agent-pack-store-search.md, "The callers"). `f` and `g` are filters on spans. `deep`: the slow callers too.
fn asks(st: &Store, f: &Value, g: &Value, deep: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let fl = filter(f);
    // 1: the count.
    out.push(("count".into(), said(st.count(&fl))));
    out.push(("count on 3 search threads".into(), said(testing::count_on_threads(st, &fl, 3))));
    // 2: lists of spans, every page, both orders, and a page with previews.
    for sort in [Sort::Newest, Sort::Oldest] {
        let (mut cursor, mut rows, mut pages) = (None, Vec::new(), 0);
        loop {
            match st.search_query(&SearchQuery { filter: fl.clone(), sort, limit: 6, cursor: cursor.take(), preview_chars: None }) {
                Ok(list) => {
                    rows.extend(list.spans.into_iter().map(|s| format!("{}/{}@{}", s.trace_id, s.span_id, s.started_at)));
                    pages += 1;
                    match list.next_cursor {
                        Some(c) => cursor = Some(c),
                        None => break,
                    }
                }
                Err(e) => {
                    rows.push(format!("ERROR {e}"));
                    break;
                }
            }
        }
        out.push((format!("search_query, {sort:?}, {pages} pages"), rows.join(" ")));
    }
    out.push(("search_query with previews".into(), said(st.search_query(&SearchQuery { filter: fl.clone(), limit: 4, preview_chars: Some(40), ..Default::default() }))));
    // 3: sums with a filter.
    out.push(("aggregate by kind".into(), said(st.aggregate(&fl, GroupBy::Field(StrField::Kind), &[Metric::InputTokens, Metric::DurationMs, Metric::ErrorCount]))));
    out.push(("aggregate by hour".into(), said(st.aggregate(&fl, GroupBy::Time { bucket_ms: HOUR }, &[Metric::OutputTokens]))));
    // 4: the export with a filter.
    out.push(("export".into(), lines(st.export(&ExportQuery { filter: fl.clone() }))));
    // 5: lists of traces: a span that meets the filter, the root, `not` and `or` around it, steps.
    let trace_queries = [
        ("any span", json!({"anySpan": [f], "limit": 1000})),
        ("two spans", json!({"anySpan": [f, g], "limit": 1000})),
        ("root", json!({"root": f, "limit": 1000})),
        ("not any span", json!({"filter": {"not": {"anySpan": [f]}}, "limit": 1000})),
        ("or", json!({"filter": {"or": [{"anySpan": [f]}, {"anySpan": [g]}]}, "limit": 1000})),
        ("filter and root", json!({"filter": {"anySpan": [g], "root": f}, "limit": 1000})),
        ("steps", json!({"steps": [{"span": f}, {"span": g}], "limit": 1000})),
        ("a step that is not there", json!({"steps": [{"span": g}, {"span": f, "none": true}], "limit": 1000})),
    ];
    for (name, q) in &trace_queries {
        let tq: TraceQuery = serde_json::from_value(q.clone()).unwrap_or_else(|e| panic!("{q}: {e}"));
        out.push((format!("find_traces, {name}"), said(st.find_traces(&tq))));
        out.push((format!("find_trace_ids, {name}"), said(st.find_trace_ids(&tq))));
        // The numbers of the newest traces (`internals::TraceReader`, the saved views of the server).
        let mut numbers = Vec::new();
        let newest = internals::TraceReader::new(st).and_then(|mut r| r.newest(&tq, 5, &mut numbers));
        // They come in no order: the order of the documents is another one in each store.
        let mut numbers: Vec<String> = numbers.iter().map(|n| format!("{n:?}")).collect();
        numbers.sort();
        out.push((format!("TraceReader::newest, {name}"), format!("{:?} {numbers:?}", newest.map_err(|e| e.to_string()))));
    }
    // 6: scores by a filter of traces.
    let scores: ScoreAggregateQuery = serde_json::from_value(json!({"score": {"name": "quality"}, "traces": {"anySpan": [f]}})).unwrap();
    out.push(("aggregate_scores".into(), said(st.aggregate_scores(&scores))));
    if deep {
        // 7: contracts: the scope, the span of `forEach`, the span of a step.
        for (name, c) in [
            ("scope", json!({"version": 1, "scope": {"anySpan": [f]}, "mode": "forbid", "predicate": {"steps": [{"span": g}]}})),
            ("step", json!({"version": 1, "scope": {}, "mode": "require", "predicate": {"steps": [{"span": f}]}})),
            ("forEach", json!({"version": 1, "scope": {}, "mode": "forbid", "forEach": {"as": "x", "span": f}, "predicate": {"steps": [{"span": g, "after": "x"}]}})),
        ] {
            match serde_json::from_value::<Contract>(c.clone()) {
                Ok(c) => out.push((format!("check_contract, {name}"), said(st.check_contract(&c)))),
                Err(e) => panic!("{c}: {e}"),
            }
            // The two other doors of a contract: several at one commit, and a verify with known runs.
            let more: Vec<Contract> = serde_json::from_value(json!([c, c])).unwrap();
            out.push((format!("check_contracts, {name}"), said(st.check_contracts(&more))));
            let known = st.find_trace_ids(&TraceQuery { limit: 2, sort: Sort::Oldest, ..Default::default() }).unwrap().trace_ids;
            let verify: VerifyQuery = serde_json::from_value(json!({"contract": c, "knownFailures": known[..known.len().min(1)], "knownSuccesses": known[known.len().min(1)..]})).unwrap();
            out.push((format!("verify_contract, {name}"), said(st.verify_contract(&verify))));
        }
        // 8: `why`: the runs of group A come from the filter. Its work part has a clock in it.
        let q: WhyQuery = serde_json::from_value(json!({"a": {"anySpan": [f]}, "b": {"anySpan": [g]}})).unwrap();
        let answer = st.why_traces(&q).map(|a| {
            let mut v = serde_json::to_value(a).unwrap();
            v.as_object_mut().unwrap().remove("work");
            v
        });
        out.push(("why_traces".into(), said(answer)));
    }
    out
}

/// Stops at the first answer that differs.
fn same(when: &str, f: &Value, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the names of the answers, filter {f}");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(120)..(at + 120).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs for the filter {f}\nwith packs ({} bytes): {:?}\nthe control ({} bytes): {:?}", a.len(), show(a), b.len(), show(b));
        }
    }
}

/// What the random test counted.
#[derive(Default)]
struct Totals {
    filters: u64,
    with_text: u64,
    with_rows: u64,
    refused: u64,
    answers: u64,
    orders: u64,
    deletes: u64,
    deleted_traces: u64,
    texts: [u64; 7],
    packed: u64,
    dead_rows: u64,
    packs: u64,
    /// In the stores with packs: segments answered by the pass over the word lists, by the direct path, by the fast
    /// search of pieces, by the scan.
    live_paths: [u64; 4],
}

impl Totals {
    fn add_live_paths(&mut self, st: &Store) {
        for (sum, n) in self.live_paths.iter_mut().zip(live_paths(st)) {
            *sum += n;
        }
    }
}

/// What the fast paths of the live part did in one store since it opened (`testing::WORD_NAMES`, `FAST_NAMES`).
fn live_paths(st: &Store) -> [u64; 4] {
    let (w, fast) = (testing::word_counts(st), testing::fast_counts(st));
    [w[3], fast[15], fast[0] + fast[1] + fast[2], fast[3] + fast[4] + fast[5] + fast[6]]
}

/// `n` random filters: every caller on the store with packs (and on `also`, a read-only store that follows it)
/// against the control, and the count again with another number of threads and another order of the packs.
fn check(when: &str, p: &Pair, also: Option<&Store>, rng: &mut Rng, n: usize, t: &mut Totals) {
    let rule = testing::pack_rule(p.packed()).unwrap_or_else(|e| panic!("{when}: {e}"));
    (t.packed, t.dead_rows, t.packs) = (t.packed + rule.packed, t.dead_rows + rule.dead_rows, t.packs + rule.packs);
    for i in 0..n {
        let (f, g) = (tree(rng, &p.pool, 1, &mut t.texts), tree(rng, &p.pool, 2, &mut t.texts));
        let deep = i % 6 == 0;
        let want = asks(p.control(), &f, &g, deep);
        let got = asks(p.packed(), &f, &g, deep);
        same(when, &f, &got, &want);
        if let Some(reader) = also {
            same(&format!("{when}, the read-only store"), &f, &asks(reader, &f, &g, deep), &want);
        }
        t.filters += 1;
        t.answers += want.len() as u64;
        t.with_text += u64::from(has_text(&f));
        t.refused += u64::from(want[0].1.starts_with("ERROR"));
        t.with_rows += u64::from(want[0].1 != "0" && !want[0].1.starts_with("ERROR"));
        // The same count with 1 to 8 threads, in another order of the packs (8.7, change a).
        let (threads, order) = (1 + rng.below(8), rng.next() | 1);
        let before = testing::pack_search_order(threads, order);
        let again = said(p.packed().count(&filter(&f)));
        testing::pack_search_order(before.0, before.1);
        assert_eq!(again, want[0].1, "{when}: the count with {threads} threads and the order {order:x}, filter {f}");
        t.orders += 1;
    }
}

/// A delete by a filter with a text, in both stores: the same report, and the same traces are left.
fn delete(when: &str, p: &mut Pair, rng: &mut Rng, t: &mut Totals) {
    for round in 0..3 {
        // A filter that takes some traces and leaves some, when one is found in 30 tries.
        let mut chosen = None;
        for _ in 0..30 {
            let f = tree(rng, &p.pool, 2, &mut t.texts);
            let tf = match round {
                0 => json!({"anySpan": [f]}),
                1 => json!({"not": {"anySpan": [f]}}),
                _ => json!({"anySpan": [{"not": f}], "from": 0}),
            };
            let q: TraceQuery = serde_json::from_value(json!({"filter": tf, "limit": 0})).unwrap();
            let all = p.control().find_traces(&TraceQuery { limit: 0, ..Default::default() }).unwrap().count;
            if has_text(&f) && p.control().find_traces(&q).is_ok_and(|l| l.count > 0 && l.count < all.min(4)) {
                chosen = Some(tf);
                break;
            }
        }
        let Some(tf) = chosen else { continue };
        let what = DeleteTraces::Filter(serde_json::from_value(tf.clone()).unwrap());
        let reports: Vec<String> = p.both().iter().map(|st| said(st.delete_traces(&what).map(|r| (r.traces_deleted, r.spans_deleted, r.scores_deleted)))).collect();
        assert_eq!(reports[0], reports[1], "{when}: the report of the delete by {tf}");
        let left: Vec<Vec<String>> = p.both().iter().map(|st| st.find_trace_ids(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().trace_ids).collect();
        assert_eq!(left[0], left[1], "{when}: the traces that the delete by {tf} left");
        let spans: Vec<u64> = p.both().iter().map(|st| st.count(&Filter::default()).unwrap()).collect();
        assert_eq!(spans[0], spans[1], "{when}: the spans that the delete by {tf} left");
        t.deletes += 1;
        t.deleted_traces += serde_json::from_str::<(u64, u64, u64)>(&reports[1]).map_or(0, |r| r.0);
    }
}

/// The property test of the gate. Random runs with pieces on and off; packs of some traces; replaced spans, late
/// spans and deleted traces of packed runs (dead rows); a second and a third pack; a delete by a filter; a merge;
/// a reopen; a read-only store that follows. After each step: random filters, every caller, against the control.
#[test]
fn every_caller_gives_the_answer_of_the_control() {
    let mut t = Totals::default();
    let before = testing::pack_search_counts();
    for seed in seeds() {
        let mut rng = Rng(0x5EED_0000 + seed);
        let pieces = seed % 3 != 0;
        testing::CUT_ALL.set(seed % 2 == 0);
        let mut p = Pair::new(&format!("prop{seed}"), pieces);
        let when = |step: &str| format!("seed {seed} (pieces {pieces}), {step}");
        let n_traces = 6 + rng.below(6);
        traffic(&mut p, &mut rng, "a", n_traces);
        check(&when("no pack yet"), &p, None, &mut rng, 4, &mut t);

        // The first pack: some traces. The others stay live.
        let all = p.live_traces();
        let first: Vec<String> = all.iter().filter(|_| !rng.one_in(3)).cloned().collect();
        p.publish(&first);
        check(&when("after the first pack"), &p, None, &mut rng, 14, &mut t);

        // Dead rows: packed spans that are replaced (the same text, another text, no text), a packed trace that is
        // deleted. And late spans of packed runs, and new runs: live rows next to packed ones in one trace.
        for trace in first.iter().take(4) {
            let mut spans = p.control().get_trace(trace).unwrap();
            spans.truncate(1 + rng.below(3));
            for s in &mut spans {
                match rng.below(3) {
                    0 => {}
                    1 => (s.input, s.output) = (words(&mut rng, 12, 1), words(&mut rng, 30, 1)),
                    _ => (s.input, s.output) = (String::new(), String::new()),
                }
            }
            p.write(spans, true);
            let late = run(&mut rng, trace, 2, 9 * HOUR).into_iter().map(|mut s| {
                s.span_id = format!("late-{}", s.span_id);
                s
            });
            p.write(late.collect(), false);
        }
        if let Some(gone) = first.last() {
            for st in p.both() {
                st.delete_trace(gone).unwrap();
            }
        }
        traffic(&mut p, &mut rng, "b", 3);
        check(&when("after writes to packed runs"), &p, None, &mut rng, 14, &mut t);

        // The second pack: some of what is live now. A third one of one run alone.
        let all = p.live_traces();
        let second: Vec<String> = all.iter().filter(|_| rng.one_in(2)).cloned().collect();
        p.publish(&second);
        p.publish(&all[..1]);
        check(&when("after the third pack"), &p, None, &mut rng, 14, &mut t);

        // A delete by a filter with a text: the data loss of finding L1 was here.
        delete(&when("the delete by a filter"), &mut p, &mut rng, &mut t);
        check(&when("after the delete by a filter"), &p, None, &mut rng, 8, &mut t);

        // A merge: the segments with a deleted document are written again.
        if seed % 2 == 1 {
            for st in p.both() {
                st.purge_deleted().unwrap();
            }
            check(&when("after a merge"), &p, None, &mut rng, 8, &mut t);
        }
        t.add_live_paths(p.packed()); // the counts of a store start again at an open
        p.reopen();
        // A read-only store on the folder of the writer: its answers at this commit, and after one more pack.
        let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts.clone() }).unwrap();
        check(&when("after a reopen"), &p, Some(&reader), &mut rng, 8, &mut t);
        traffic(&mut p, &mut rng, "c", 2);
        p.publish(&p.live_traces());
        reader.refresh().unwrap();
        check(&when("every run packed"), &p, Some(&reader), &mut rng, 8, &mut t);
        drop(reader);
        testing::CUT_ALL.set(false);
        // The fast paths of the live part ran in the store with packs (D-pack-6b-3): the pass over the word lists,
        // the direct path of a level with a key, the scan of texts with pointers.
        t.add_live_paths(p.packed());
    }
    let after = testing::pack_search_counts();
    let searched: Vec<String> = testing::PACK_SEARCH_NAMES.iter().zip(after.iter().zip(before)).map(|(name, (a, b))| format!("{name}: {}", a - b)).collect();
    println!(
        "pack_store_search: {} filters ({} with a text, {} with a row in the control, {} refused by both), {} answers compared, {} counts in another order; {} deletes by a filter took {} traces; kinds of text {:?}; at the checks: {} packed documents, {} dead rows, {} packs",
        t.filters, t.with_text, t.with_rows, t.refused, t.answers, t.orders, t.deletes, t.deleted_traces, t.texts, t.packed, t.dead_rows, t.packs
    );
    println!("pack_store_search: the live part of the stores with packs: {} segments answered by the pass over the word lists, {} by the direct path of a level with a key, {} by the fast search of pieces, {} by the scan", t.live_paths[0], t.live_paths[1], t.live_paths[2], t.live_paths[3]);
    println!("pack_store_search: the searches of packs of this process (all tests of the file): {}", searched.join("; "));
    if seeds() == (0..12) {
        // The cases must not get fewer.
        assert!(t.with_text >= 500 && t.with_rows >= 200, "too few filters with a text or with a row");
        assert!(t.texts.iter().all(|n| *n >= 100), "a kind of text was asked too seldom: {:?}", t.texts);
        assert!(t.dead_rows > 0 && t.packed > 0 && t.deletes >= 12 && t.deleted_traces > 0);
        assert!(t.live_paths[..3].iter().all(|n| *n > 0), "a fast path of the live part never ran next to packs: {:?}", t.live_paths);
    }
}

/// One example of `testdata/query-examples.json` on one store: the call of the library for its `call`, and the
/// answer as JSON, or the error.
fn example(st: &Store, call: &str, arg: &Value) -> std::result::Result<Value, String> {
    fn read<T: serde::de::DeserializeOwned>(arg: &Value) -> std::result::Result<T, String> {
        serde_json::from_value(arg.clone()).map_err(|e| format!("the argument: {e}"))
    }
    fn out<T: serde::Serialize>(r: Result<T>) -> std::result::Result<Value, String> {
        r.map(|v| serde_json::to_value(v).unwrap()).map_err(|e| e.to_string())
    }
    let id = || arg.as_str().unwrap_or_default().to_string();
    let part = |name: &str| arg[name].as_str().unwrap_or_default().to_string();
    match call {
        "search" => out(st.search_query(&read::<SearchQuery>(arg)?).map(|l| l.spans)),
        "searchPage" => out(st.search_query(&read::<SearchQuery>(arg)?)),
        "count" => out(st.count(&read::<Filter>(arg)?)),
        "findTraces" => out(st.find_traces(&read::<TraceQuery>(arg)?)),
        "aggregate" => out(st.aggregate_query(&read::<AggregateQuery>(arg)?)),
        "getTrace" => out(st.get_trace(&id())),
        "traceSpans" => out(st.trace_spans(&read::<TraceSpansQuery>(arg)?)),
        "getSpan" => out(st.get_span(&part("traceId"), &part("spanId"))),
        "getScores" => out(st.get_scores(&id())),
        "getSessionScores" => out(st.get_session_scores(&id())),
        "aggregateScores" => out(st.aggregate_scores(&read::<ScoreAggregateQuery>(arg)?)),
        "findSessions" => out(st.find_sessions(&read::<SessionQuery>(arg)?)),
        "getSession" => out(st.get_session(&id())),
        "checkContract" => out(st.check_contract(&read::<Contract>(arg)?)),
        "verifyContract" => out(st.verify_contract(&read::<VerifyQuery>(arg)?)),
        "diffTraces" => out(st.diff_traces(&read::<DiffQuery>(arg)?)),
        "whyTraces" => out(st.why_traces(&read::<WhyQuery>(arg)?)).map(|mut v| {
            v.as_object_mut().unwrap().remove("work"); // it has a clock in it
            v
        }),
        "writeScores" => {
            let n = out(st.write_scores(read::<Vec<Score>>(arg)?));
            st.commit().unwrap();
            n
        }
        "write" => {
            let n = out(st.write(read::<Vec<Span>>(arg)?));
            st.commit().unwrap();
            n
        }
        other => panic!("unknown call {other}"),
    }
}

/// The shared query examples (`testdata/query-examples.json`: the examples that the server, the Node package and
/// the Python package run) on a store with packs, each against the control. Two ways: every span packed, also the
/// spans that an example writes; and only the first and the third run packed.
#[test]
fn the_shared_query_examples_have_the_answers_of_the_control() {
    let file: Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
    let examples = file["examples"].as_array().unwrap();
    for all in [true, false] {
        let mut p = Pair::new(&format!("examples{all}"), true);
        p.write(serde_json::from_value(file["spans"].clone()).unwrap(), false);
        let scores: Vec<Score> = serde_json::from_value(file["scores"].clone()).unwrap();
        for st in p.both() {
            st.write_scores(scores.clone()).unwrap();
        }
        let publish = |p: &Pair| {
            p.commit();
            let traces: Vec<String> = p.live_traces().into_iter().enumerate().filter(|(i, _)| all || i % 2 == 0).map(|(_, t)| t).collect();
            p.publish(&traces)
        };
        let first = publish(&p);
        assert!(first.rows > 0 && first.over.is_empty());
        let (mut with_text, mut as_the_file, mut errors) = (0, 0, 0);
        for ex in examples {
            let (name, call, arg) = (ex["name"].as_str().unwrap(), ex["call"].as_str().unwrap(), &ex["arg"]);
            let control = example(p.control(), call, arg);
            let packed = example(p.packed(), call, arg);
            assert_eq!(packed, control, "every span packed: {all}; example {name:?}");
            if call == "write" && all {
                publish(&p);
            }
            with_text += u64::from(has_text(arg));
            errors += u64::from(control.is_err());
            // The answer of the file too, where the library gives the form of the file as it is.
            if let (Ok(got), Some(want)) = (&control, ex.get("answer")) {
                if matches!(call, "count" | "search" | "searchPage" | "findTraces") {
                    assert_eq!(got, want, "example {name:?}: the control against the file");
                    as_the_file += 1;
                }
            }
            if let (Err(got), Some(want)) = (&control, ex["error"].as_str()) {
                assert!(got.contains(want) || call == "write" || call == "writeScores" || got.starts_with("the argument"), "example {name:?}: {got:?} does not have {want:?}");
            }
        }
        let rule = testing::pack_rule(p.packed()).unwrap();
        println!(
            "pack_store_search: the shared examples, every span packed: {all}: {} examples, {with_text} with a text condition, {errors} refused by both, {as_the_file} compared with the answer of the file too; at the end {} of {} documents packed, {} packs, {} dead rows",
            examples.len(),
            rule.packed,
            rule.documents,
            rule.packs,
            rule.dead_rows
        );
        assert!(with_text >= 50 && rule.packed > 0);
        assert!(!all || rule.packed == rule.documents);
    }
}

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}

/// Three small runs in both stores: `a` says "keep alfa", `b` says "keep beta", `c` says "other gamma". One span each.
fn three(tag: &str) -> Pair {
    let mut p = Pair::new(tag, true);
    for (i, (t, text)) in [("a", "keep alfa"), ("b", "keep beta"), ("c", "other gamma")].into_iter().enumerate() {
        let mut s = Span::new(t, "s", "agent_run", i as i64 * HOUR);
        s.input = format!("please {text} now");
        p.write(vec![s], false);
    }
    p.commit();
    p
}

/// A pack that no live document names is not asked, and a time range that no frame of a pack is in reads no byte
/// of it (design 8.2, step 1). The answers stay those of the control.
#[test]
fn a_pack_with_no_row_inside_is_not_read() {
    let p = three("inside");
    p.publish(&["a".to_string()]);
    p.publish(&["b".to_string()]);
    let run = |f: &Filter| {
        let before = testing::pack_search_counts();
        let n = p.packed().count(f).unwrap();
        assert_eq!(n, p.control().count(f).unwrap(), "{f:?}");
        let after = testing::pack_search_counts();
        (n, std::array::from_fn::<u64, 8, _>(|i| after[i] - before[i]))
    };
    // Other tests of this file ask packs at the same time: the counts of this test are lower bounds.
    let (n, c) = run(&word("keep"));
    assert_eq!(n, 2);
    assert!(c[0] >= 1 && c[1] >= 2, "both packs are asked: {c:?}");
    // The hour of run b alone: the pack of run a has no row inside.
    let (n, c) = run(&Filter { from: Some(HOUR), to: Some(2 * HOUR), ..word("keep") });
    assert_eq!(n, 1);
    assert!(c[3] >= 1, "the pack of run a is left out with no byte read: {c:?}");
    // Run a is deleted: its pack has no live row, and is not asked.
    for st in p.both() {
        st.delete_trace("a").unwrap();
        st.commit().unwrap();
    }
    let (n, c) = run(&word("keep"));
    assert_eq!(n, 1);
    assert!(c[2] >= 1, "the pack of the deleted run is not asked: {c:?}");
    let (n, _) = run(&Filter { not: Some(Box::new(word("alfa"))), ..Default::default() });
    assert_eq!(n, 2, "the deleted run is not counted under `not`");
}

/// A replaced packed span: its old row is dead. The old text is found by nobody, the new text by the live part,
/// and `not` around the old text counts the span once.
#[test]
fn a_dead_row_is_never_counted() {
    let mut p = three("dead");
    p.publish(&["a".to_string(), "b".to_string(), "c".to_string()]);
    let mut s = Span::new("a", "s", "agent_run", 0);
    s.input = "please keep delta now".into();
    p.write(vec![s], true);
    p.commit();
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert_eq!((rule.packed, rule.dead_rows, rule.documents), (2, 1, 3));
    for (f, want) in [
        (word("alfa"), 0),
        (word("delta"), 1),
        (word("keep"), 2),
        (Filter { not: Some(Box::new(word("alfa"))), ..Default::default() }, 3),
        (Filter { not: Some(Box::new(word("keep"))), ..Default::default() }, 1),
        (Filter { or: Some(vec![word("alfa"), word("delta"), word("gamma")]), ..Default::default() }, 2),
    ] {
        assert_eq!(p.control().count(&f).unwrap(), want, "the control, {f:?}");
        assert_eq!(p.packed().count(&f).unwrap(), want, "with packs, {f:?}");
    }
}

/// A damaged pack is an error of the call, also under `not`: never a smaller count, and a delete by a filter
/// deletes nothing (section 0, rule 5).
#[test]
fn a_damaged_pack_is_an_error_and_a_delete_takes_nothing() {
    let mut p = three("damage");
    let done = p.publish(&["a".to_string(), "b".to_string()]);
    // Close, change one byte of each frame, open again: the footer still fits the commit.
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let path = internals::live_folder(&p.dirs[0]).unwrap().join("packs").join(&done.file);
    let mut bytes = std::fs::read(&path).unwrap();
    // The frames come first in the file (design 3.2): a byte in the first tenth is in a frame.
    let at = bytes.len() / 10;
    bytes[at] ^= 0x55;
    std::fs::write(&path, &bytes).unwrap();
    p.stores = Some(p.dirs.clone().map(|d| Store::open(d, p.opts.clone()).unwrap()));
    let not = Filter { not: Some(Box::new(word("alfa"))), ..Default::default() };
    let mut failed = 0;
    for f in [word("keep"), word("alfa"), not.clone(), Filter { text: Some(Text::Contains("eep al".into())), ..Default::default() }] {
        match p.packed().count(&f) {
            Err(e) => {
                failed += 1;
                assert!(e.to_string().contains(&done.file), "the error names the file: {e}");
            }
            // The lists alone answered, and they are not damaged: then the count is the count of the control.
            Ok(n) => assert_eq!(n, p.control().count(&f).unwrap(), "{f:?}"),
        }
    }
    assert!(failed > 0, "a question that must look at the text of the damaged frame fails");
    // The delete of every run that does not say "eep al" inside a word: an error, and every run is still there.
    let what = DeleteTraces::Filter(serde_json::from_value(json!({"not": {"anySpan": [{"text": {"contains": "eep al"}}]}})).unwrap());
    let r = p.packed().delete_traces(&what);
    assert!(r.is_err(), "the delete fails: {r:?}");
    assert_eq!(p.packed().count(&Filter::default()).unwrap(), 3, "nothing was deleted");
    assert_eq!(p.control().delete_traces(&what).unwrap().traces_deleted, 2);
}

/// 40 runs for `why`: 20 with the tag `bad` that say "the broken marker", 20 with the tag `good` that say "the fine
/// marker". Nothing else tells the two groups apart.
fn why_runs(tag: &str) -> Pair {
    let mut p = Pair::new(tag, true);
    let mut rng = Rng(7);
    for t in 0..40 {
        let bad = t % 2 == 0;
        let mut spans = run(&mut rng, &format!("w{t:02}"), 3, t as i64 * 1000);
        for s in &mut spans {
            s.status = Status::Unset;
            s.error = None;
            (s.user_id, s.session_id, s.model, s.attributes) = (Some("u0".into()), None, None, None);
            (s.name, s.input) = ("step".into(), String::new());
            s.tags = vec![if bad { "bad".to_string() } else { "good".to_string() }];
            // In the output: `why` cannot count with the index who wrote a text of an input.
            s.output = format!("{} {}", if bad { "the broken marker" } else { "the fine marker" }, words(&mut rng, 5, 5));
        }
        p.write(spans, false);
    }
    p.commit();
    p
}

fn why_answer(st: &Store, max_runs: Option<usize>) -> Value {
    let mut q = json!({"a": {"filter": {"tag": "bad"}, "anySpan": [{"text": {"words": "broken"}}]}, "b": {"filter": {"tag": "good"}}});
    if let Some(n) = max_runs {
        q["maxRuns"] = json!(n);
    }
    let mut v = serde_json::to_value(st.why_traces(&serde_json::from_value(q).unwrap()).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("work");
    v
}

fn why_facts(v: &Value) -> Vec<Value> {
    v["facts"].as_array().into_iter().chain(v["errors"].as_array()).flatten().cloned().collect()
}

fn of_a_text_word(fact: &Value) -> bool {
    fact["parts"].as_array().unwrap().iter().any(|p| matches!(p["kind"].as_str(), Some("word" | "phrase")) && matches!(p["field"].as_str(), Some("input" | "output" | "toolResult")))
}

/// `why` counts a word of a text on every run with the index, when it read only a sample of the runs. With packs
/// the index cannot count a word of one text field (D-pack-6b-5): such a fact keeps the counts of the sample and
/// says so. A count that says "all runs" is the count of the control.
///
/// The hard case: ONE run of the first group is packed, and `why` did not read it. Then the index agrees with every
/// run that was read, and a count by the index is one too low. Each of the 20 runs is the packed one in its turn,
/// so in some turns the packed run is not in the sample of 10.
#[test]
fn why_says_what_it_could_not_count_on_every_run() {
    // Every run packed, every run read: the answer of the control.
    let p = why_runs("why-all");
    p.publish(&p.live_traces());
    assert_eq!(why_answer(p.packed(), None), why_answer(p.control(), None));
    let control = why_answer(p.control(), Some(10));
    let in_control: Vec<Value> = why_facts(&control).into_iter().filter(of_a_text_word).collect();
    assert!(in_control.iter().any(|f| f["allRuns"] == json!(true)), "the control counts a fact of a text word on every run: {control}");
    drop(p);
    let (mut text_facts, mut counted) = (0, 0);
    for one in 0..20 {
        let p = why_runs(&format!("why-{one}"));
        let done = p.publish(&[format!("w{:02}", one * 2)]);
        assert_eq!(done.traces.len(), 1);
        let (packed, control) = (why_answer(p.packed(), Some(10)), why_answer(p.control(), Some(10)));
        assert_eq!((&packed["a"]["runs"], &packed["b"]["runs"]), (&control["a"]["runs"], &control["b"]["runs"]), "the groups, with run {one} packed");
        for f in why_facts(&packed) {
            if of_a_text_word(&f) {
                text_facts += 1;
                assert_eq!(f["allRuns"], json!(false), "run {one} packed: a word of a text is not counted on every run with packs: {f}");
            } else if f["allRuns"] == json!(true) {
                counted += 1;
                if let Some(c) = why_facts(&control).into_iter().find(|c| c["parts"] == f["parts"] && c["allRuns"] == json!(true)) {
                    assert_eq!((&f["a"], &f["b"]), (&c["a"], &c["b"]), "run {one} packed: a count on every run is the count of the control: {f}");
                }
            }
        }
    }
    println!("pack_store_search: why with a sample of 10 of 20 runs, each run packed in its turn: {text_facts} facts of a text word (all counted on the sample), {counted} other facts counted on every run");
    assert!(text_facts >= 20, "each turn has a fact of a text word");
}

/// Change (a) of 8.7: the packs are asked at once. 12 packs (one for each run), and each of 60 random filters with
/// 1 to 8 threads in three orders of the packs: one count, the count of the control.
#[test]
fn the_count_is_the_same_in_every_order_of_the_packs_and_with_1_to_8_threads() {
    let mut p = Pair::new("orders", true);
    let mut rng = Rng(0xA11);
    traffic(&mut p, &mut rng, "o", 12);
    for trace in p.live_traces() {
        p.publish(&[trace]);
    }
    // Dead rows in some packs, and a pack with no live row.
    for st in p.both() {
        st.delete_trace("o3").unwrap();
    }
    let mut again = p.control().get_trace("o5").unwrap();
    again.truncate(2);
    for s in &mut again {
        s.input = words(&mut rng, 20, 1);
    }
    p.write(again, true);
    p.commit();
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert!(rule.packs == 12 && rule.dead_rows > 0, "{rule:?}");
    let (mut texts, mut with_rows, mut counts) = ([0u64; 7], 0, 0);
    for _ in 0..60 {
        let f = tree(&mut rng, &p.pool, 1, &mut texts);
        let fl = filter(&f);
        let want = said(p.control().count(&fl));
        with_rows += u64::from(want != "0" && !want.starts_with("ERROR"));
        for threads in 1..=8 {
            for order in [0, rng.next() | 1, rng.next() | 1] {
                let before = testing::pack_search_order(threads, order);
                let got = said(p.packed().count(&fl));
                testing::pack_search_order(before.0, before.1);
                assert_eq!(got, want, "{threads} threads, the order {order:x}, filter {f}");
                counts += 1;
            }
        }
    }
    println!("pack_store_search: 12 packs, {} dead rows: 60 filters ({with_rows} with a row), {counts} counts with 1 to 8 threads in 3 orders, all as the control", rule.dead_rows);
    assert!(with_rows >= 15);
}

/// The fast paths of the live part (D-pack-6b-3) next to packed spans: the pass over the word lists (`Words`), the
/// direct path of a level with a key (`Narrow`), and the scan of texts with pointers. Runs with packed spans, with
/// live spans, and with both in one run. Each path is seen to run, and each answer is the answer of the control.
#[test]
fn the_fast_paths_of_the_live_part_stay_right_next_to_packed_spans() {
    for direct in [false, true] {
        let mut p = Pair::new(&format!("fast{direct}"), true);
        testing::CUT_ALL.set(true);
        let mut rng = Rng(0xFA57 + u64::from(direct));
        traffic(&mut p, &mut rng, "f", 10);
        let all = p.live_traces();
        p.publish(&all[..5]);
        // Late spans of packed runs: live rows that share nothing with the packed text of their run (design 6.3).
        for trace in &all[..3] {
            let late = run(&mut rng, trace, 3, 20 * HOUR).into_iter().map(|mut s| {
                s.span_id = format!("late-{}", s.span_id);
                s
            });
            p.write(late.collect(), false);
        }
        p.commit();
        if direct {
            for st in p.both() {
                testing::narrow(st, testing::Narrow::Direct);
            }
        }
        let before = live_paths(p.packed());
        let (mut asked, mut with_rows) = (0, 0);
        for i in 0..400 {
            let mut texts = [0u64; 7];
            // A FLAT level: a text of words or a phrase, most often with a key and a time range.
            let mut m = serde_json::Map::new();
            m.insert("text".into(), text_of(&mut rng, &p.pool, [0, 1, 2][i % 3]));
            if i % 4 != 0 {
                match rng.below(4) {
                    0 => m.insert("kind".into(), json!(*rng.pick(&KINDS))),
                    1 => m.insert("userId".into(), json!(*rng.pick(&USERS))),
                    2 => m.insert("name".into(), json!(*rng.pick(&NAMES))),
                    _ => m.insert("hasError".into(), json!(false)),
                };
            }
            if rng.one_in(4) {
                m.insert("from".into(), json!(rng.below(6) as i64 * HOUR / 2));
            }
            let f = Value::Object(m);
            let g = tree(&mut rng, &p.pool, 3, &mut texts);
            let want = asks(p.control(), &f, &g, false);
            same(&format!("direct path forced: {direct}"), &f, &asks(p.packed(), &f, &g, false), &want);
            asked += 1;
            with_rows += u64::from(want[0].1 != "0");
        }
        let after = live_paths(p.packed());
        let [pass, direct_path, pieces, scan]: [u64; 4] = std::array::from_fn(|i| after[i] - before[i]);
        println!("pack_store_search: the fast paths next to packs (direct path forced: {direct}): {asked} flat filters, {with_rows} with a row; segments answered by the pass over the word lists {pass}, by the direct path {direct_path}, by the fast search of pieces {pieces}, by the scan {scan}");
        assert!(with_rows >= 80, "filters with a row: {with_rows}");
        // With the direct path forced, a level with a key never takes the pass over the word lists.
        assert!(if direct { direct_path > 0 } else { pass > 0 && direct_path > 0 }, "the pass ran {pass} times, the direct path {direct_path} times");
        testing::CUT_ALL.set(false);
    }
}

/// Readers count while the writer moves spans into packs, one run in each commit, with other writes between. A
/// span with the mark is live in one snapshot and packed in the next: it is counted once in each, never twice and
/// never not at all. And no reader gets a query of one snapshot on another (D-pack-6b-2).
#[test]
fn readers_count_the_same_while_spans_move_into_packs() {
    let dir = Dir::new("moving");
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let st = Store::open(dir.0.join("store"), opts.clone()).unwrap();
    let mut rng = Rng(0x30B);
    const RUNS: usize = 24;
    for t in 0..RUNS {
        let mut spans = run(&mut rng, &format!("m{t:02}"), 3, t as i64 * 1000);
        spans[1].input = format!("{} anchormark {}", words(&mut rng, 5, 5), words(&mut rng, 5, 5));
        for (i, s) in spans.iter_mut().enumerate() {
            if i != 1 {
                (s.input, s.output) = (s.input.replace("anchormark", ""), s.output.replace("anchormark", ""));
            }
            s.status = Status::Unset;
            s.error = None;
        }
        st.write(spans).unwrap();
    }
    st.commit().unwrap();
    let reader = Store::open(dir.0.join("store"), Options { read_only: true, ..opts }).unwrap();
    let mark = word("anchormark");
    let not_mark = Filter { not: Some(Box::new(mark.clone())), kind: Some("agent_run".into()), ..Default::default() };
    let traces: TraceQuery = serde_json::from_value(json!({"anySpan": [{"text": {"words": "anchormark"}}], "limit": 0})).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    let asked = AtomicU64::new(0);
    // Set when a reader ends, also by a failed check: then the writer must not wait for its answers.
    let gone = std::sync::atomic::AtomicBool::new(false);
    struct Gone<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for Gone<'_> {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }
    std::thread::scope(|scope| {
        for who in 0..3 {
            let (st, reader, done, asked, gone, mark, not_mark, traces) = (&st, &reader, &done, &asked, &gone, &mark, &not_mark, &traces);
            scope.spawn(move || {
                let _gone = Gone(gone);
                while !done.load(Relaxed) {
                    // Two readers ask the store of the writer, one a read-only store that follows it.
                    let on = if who == 2 { reader } else { st };
                    if who == 2 {
                        on.refresh().unwrap();
                    }
                    assert_eq!(on.count(mark).unwrap(), RUNS as u64, "the spans with the mark");
                    assert_eq!(on.find_traces(traces).unwrap().count, RUNS as u64, "the runs with the mark");
                    // The first span of each run is an `agent_run` with no mark: the runs of this test, and the others.
                    assert!(on.count(not_mark).unwrap() >= RUNS as u64, "the first spans, which have no mark");
                    asked.fetch_add(3, Relaxed);
                }
            });
        }
        for t in 0..RUNS {
            testing::publish_packs(&st, &[format!("m{t:02}")], Some(small_shape())).unwrap();
            // Other writes between: a new run with no mark, a replaced span of a packed run, a deleted run.
            let other = run(&mut rng, &format!("x{t:02}"), 2, 500_000 + t as i64).into_iter().map(|mut s| {
                (s.input, s.output) = (s.input.replace("anchormark", ""), s.output.replace("anchormark", ""));
                s
            });
            st.write(other.collect::<Vec<_>>()).unwrap();
            if t % 3 == 0 {
                let mut again = st.get_span(&format!("m{t:02}"), &format!("m{t:02}-s02")).unwrap().unwrap();
                again.output = words(&mut rng, 6, 1);
                st.upsert(vec![again]).unwrap();
            }
            if t % 4 == 3 {
                st.delete_trace(&format!("x{:02}", t - 1)).unwrap();
            }
            st.commit().unwrap();
        }
        // Each reader asks the last snapshot too.
        let at = asked.load(Relaxed);
        while asked.load(Relaxed) < at + 30 && !gone.load(Relaxed) {
            std::thread::yield_now();
        }
        done.store(true, Relaxed);
    });
    let rule = testing::pack_rule(&st).unwrap();
    println!("pack_store_search: {} answers of 3 readers while {} packs were published; at the end {} packed documents, {} dead rows", asked.load(Relaxed), rule.packs, rule.packed, rule.dead_rows);
    assert_eq!(rule.packs, RUNS as u64);
    assert!(rule.dead_rows > 0);
    assert_eq!(st.count(&mark).unwrap(), RUNS as u64);
}
