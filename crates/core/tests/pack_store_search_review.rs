//! The review of gate 6b (search in a store with packs): tests of the reviewer, not of the builder, taken over by the
//! third integration (review/pack-int3.md), which repaired finding 1 and added the test of `costAbove` alone.
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_store_search_review -- --nocapture`
//!
//! The rule: a control store gets the same writes and never a pack. Every answer must be the same.
//! Made-up text only. More seeds: `PACK_REVIEW_SEEDS=16..200`.
//!
//! What differs from `pack_store_search.rs`: a tiny alphabet (words that are parts of each other, words again and
//! again, many plain signs), the shape of the product and random shapes, copies of one span id, spans that move in
//! time, sessions, service, environment, trace ids, number attributes, the delete of a user and of a session, the
//! drop by time, packs that lose every row, readers next to deletes and updates.
#![cfg(feature = "test-next-format")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use magpiedb::internals::pack::write::{Shape, MAX_ROW, SHAPE};
use magpiedb::testing;
use magpiedb::*;
use serde_json::{json, Map, Value};

/// One step of the made-up time: 4 minutes. So the drop by time, which goes by whole hours, takes some runs.
const UNIT: i64 = 240_000;

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-pack-6b-review-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, SeqCst)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// xorshift64*: another generator than the builder's.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0xA076_1D64_78BD_642F)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 11) % n.max(1) as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.below(of.len())]
    }
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_REVIEW_SEEDS") {
        Ok(v) => {
            let (a, b) = v.split_once("..").unwrap();
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..16,
    }
}

fn opts(pieces: bool) -> Options {
    Options { commit_interval: None, durability: Durability::None, pieces, ..Default::default() }
}

fn shape(rng: &mut Rng) -> Option<Shape> {
    if rng.one_in(4) {
        return None; // the shape of the product
    }
    let frame = 256 << rng.below(6);
    Some(Shape { frame, cut: frame * (1 + rng.below(6)), page: 128 << rng.below(5), every: 1 + rng.below(6), depth: 1 + rng.below(8), level: 1, ..SHAPE })
}

/// Words that are parts of each other, so phrases repeat and near misses are everywhere.
const WORDS: [&str; 14] = ["a", "b", "ab", "aba", "abab", "ba", "bab", "A", "Ab", "\u{e9}a", "\u{df}", "\u{4f60}\u{597d}", "a1", "1"];
const SIGNS: [&str; 14] = [" ", " ", " ", " ", " ", "-", "_", ".", "/", "\\n", "\\u00e9", "\n", "\"", "  "];
const KINDS: [&str; 3] = ["model_generation", "tool_call", "agent_run"];

fn text(rng: &mut Rng, n: usize) -> String {
    let mut t = String::new();
    for _ in 0..n {
        if rng.one_in(90) {
            t.push_str(&"a".repeat(250 + rng.below(12))); // on both sides of the limit of a word
        } else {
            t.push_str(rng.pick(&WORDS));
        }
        t.push_str(rng.pick(&SIGNS));
    }
    t
}

fn spans(rng: &mut Rng, trace: &str, at: i64) -> Vec<Span> {
    let mut shared = text(rng, 40);
    let n = 1 + rng.below(9);
    let user = format!("u{}", rng.below(3));
    (0..n)
        .map(|i| {
            // A few span ids are the same in every trace.
            let mut s = Span::new(trace, format!("s{i}"), rng.pick(&KINDS), (at + rng.below(40) as i64) * UNIT);
            s.ended_at = Some(s.started_at + rng.below(9) as i64);
            s.parent_span_id = (i > 0).then(|| "s0".to_string());
            s.name = format!("n{}", rng.below(3));
            s.user_id = Some(user.clone());
            s.session_id = (!rng.one_in(3)).then(|| format!("c{}", rng.below(4)));
            s.service = rng.one_in(2).then(|| "web".to_string());
            s.environment = rng.one_in(2).then(|| "prod".to_string());
            s.tags = if rng.one_in(2) { vec!["t".into(), "x".into()] } else { vec![] };
            s.attributes = rng.one_in(2).then(|| json!({"n": rng.below(3), "f": 0.5, "deep": {"on": rng.one_in(2)}}));
            s.input_tokens = rng.below(50) as u64;
            s.cost = Some(rng.below(4) as f64);
            if rng.one_in(4) {
                s.status = Status::Error;
                let words = 1 + rng.below(4);
                s.error = Some(text(rng, words));
            }
            match rng.below(7) {
                0 => {}
                1 => s.output = shared.clone(), // the same text on the other side
                2 => (s.input, s.output) = (text(rng, 6), text(rng, 6)),
                _ => {
                    let words = rng.below(8);
                    shared.push_str(&text(rng, words));
                    s.input = shared.clone();
                    s.output = text(rng, words);
                }
            }
            s
        })
        .collect()
}

/// A part of a text by characters, so it begins and ends anywhere: in a word, on a sign.
fn cut(rng: &mut Rng, pool: &[String]) -> String {
    let t: Vec<char> = pool[rng.below(pool.len())].chars().collect();
    if t.is_empty() {
        return "a".into();
    }
    let at = if rng.one_in(8) { 0 } else { rng.below(t.len()) };
    let most = if rng.one_in(6) { 60 } else { 10 };
    let n = 1 + rng.below(most);
    t[at..(at + n).min(t.len())].iter().collect()
}

fn ask_text(rng: &mut Rng, pool: &[String]) -> Value {
    let t = if rng.one_in(6) { text(rng, 3) } else { cut(rng, pool) };
    json!({ rng.pick(&["words", "phrase", "contains", "prefix"]): t })
}

fn tree(rng: &mut Rng, pool: &[String], depth: usize) -> Value {
    let mut m = Map::new();
    if !rng.one_in(3) {
        m.insert("text".into(), ask_text(rng, pool));
    }
    for _ in 0..rng.below(3) {
        let (k, v) = match rng.below(13) {
            0 => ("kind", json!(rng.pick(&KINDS))),
            1 => ("userId", json!(format!("u{}", rng.below(3)))),
            2 => ("sessionId", json!(format!("c{}", rng.below(4)))),
            3 => ("service", json!("web")),
            4 => ("environment", json!("prod")),
            5 => ("attributes", json!({"n": rng.below(3)})),
            6 => ("attributes", json!([["f", 0.5], ["deep.on", rng.one_in(2)]])),
            7 => ("hasError", json!(rng.one_in(2))),
            8 => ("errorText", ask_text(rng, pool)),
            9 => ("traceId", json!(format!("r{}", rng.below(8)))),
            10 => ("rootOnly", json!(true)),
            11 => ("tag", json!("x")),
            _ => ("name", json!(format!("n{}", rng.below(3)))),
        };
        m.insert(k.into(), v);
    }
    if rng.one_in(3) {
        // Also empty and turned ranges.
        m.insert("from".into(), json!((rng.below(400) as i64 - 20) * UNIT));
    }
    if rng.one_in(3) {
        m.insert("to".into(), json!((rng.below(400) as i64 - 20) * UNIT));
    }
    if depth > 0 {
        if rng.one_in(3) {
            m.insert("not".into(), tree(rng, pool, depth - 1));
        }
        if rng.one_in(4) {
            let n = rng.below(4); // also an empty `or`
            m.insert("or".into(), (0..n).map(|_| tree(rng, pool, depth - 1)).collect());
        }
        if rng.one_in(4) {
            let n = 1 + rng.below(3);
            m.insert("and".into(), (0..n).map(|_| tree(rng, pool, depth - 1)).collect());
        }
    }
    Value::Object(m)
}

fn said<T: serde::Serialize>(r: Result<T>) -> String {
    r.map_or_else(|e| format!("ERROR {e}"), |v| serde_json::to_string(&v).unwrap())
}

fn read<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

fn answers(st: &Store, f: &Value, g: &Value) -> Vec<String> {
    let fl: Filter = read(f.clone());
    let mut out = vec![
        format!("count {}", said(st.count(&fl))),
        format!("list {}", said(st.search_query(&SearchQuery { filter: fl.clone(), limit: 7, preview_chars: Some(9), ..Default::default() }))),
        format!("sum {}", said(st.aggregate(&fl, GroupBy::Field(StrField::UserId), &[Metric::InputTokens]))),
        format!("quarter {}", said(st.aggregate(&fl, GroupBy::Time { bucket_ms: 100 * UNIT }, &[Metric::DurationMs]))),
    ];
    let mut export: Vec<String> = match st.export(&ExportQuery { filter: fl }).and_then(|e| e.collect::<Result<String>>()) {
        Ok(t) => t.lines().map(str::to_string).collect(),
        Err(e) => vec![format!("ERROR {e}")],
    };
    export.sort_unstable();
    out.push(format!("export {}", export.join("\n")));
    for q in [
        json!({"anySpan": [f, g]}),
        json!({"root": f, "filter": {"not": {"anySpan": [g]}}}),
        json!({"steps": [{"span": f}, {"span": g}]}),
        json!({"steps": [{"as": "x", "span": f}, {"span": g, "after": "x"}, {"span": f, "count": {"max": 2}}]}),
        json!({"steps": [{"as": "x", "span": g}, {"span": f, "childOf": "x"}]}),
        json!({"anyOf": [[{"span": f}], [{"span": g}, {"span": f, "none": true}]]}),
    ] {
        match serde_json::from_value::<TraceQuery>(q.clone()) {
            Ok(tq) => out.push(format!("traces {q} {}", said(st.find_traces(&tq)))),
            Err(e) => panic!("{q}: {e}"),
        }
    }
    let cost: Contract = read(json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"costAbove": {"span": f, "nanos": 3_000_000_000u64}}}));
    out.push(format!("cost {}", said(st.check_contract(&cost))));
    let v: VerifyQuery = read(json!({"contract": cost, "heldOut": {"anySpan": [g]}, "knownFailures": ["r1", "r2"], "knownSuccesses": ["r3"]}));
    out.push(format!("verify {}", said(st.verify_contract(&v))));
    out
}

struct Two {
    st: [Store; 2],
    pool: Vec<String>,
    dirs: [PathBuf; 2],
    _dir: Dir,
}
impl Two {
    fn new(tag: &str, pieces: bool) -> Two {
        let dir = Dir::new(tag);
        let dirs = [dir.0.join("packed"), dir.0.join("control")];
        Two { st: dirs.clone().map(|d| Store::open(d, opts(pieces)).unwrap()), pool: vec![], dirs, _dir: dir }
    }
    fn write(&mut self, spans: Vec<Span>, upsert: bool) {
        for st in &self.st {
            if upsert { st.upsert(spans.clone()) } else { st.write(spans.clone()) }.unwrap();
        }
        for s in spans {
            self.pool.extend([s.input, s.output, s.error.unwrap_or_default()].into_iter().filter(|t| !t.is_empty()));
        }
    }
    fn commit(&self) {
        self.st.iter().for_each(|s| assert!(s.commit().is_ok()));
    }
    fn traces(&self) -> Vec<String> {
        self.st[1].find_trace_ids(&TraceQuery { limit: 10_000, ..Default::default() }).unwrap().trace_ids
    }
    fn publish(&self, rng: &mut Rng, one_in: usize) {
        self.commit();
        let some: Vec<String> = self.traces().into_iter().filter(|_| one_in < 2 || rng.one_in(one_in)).collect();
        testing::publish_packs(&self.st[0], &some, shape(rng)).unwrap();
    }
    fn check(&self, when: &str, rng: &mut Rng, n: usize, t: &mut [u64; 4]) {
        let rule = testing::pack_rule(&self.st[0]).unwrap_or_else(|e| panic!("{when}: {e}"));
        t[2] += rule.dead_rows;
        t[3] += rule.packed;
        for _ in 0..n {
            let (f, g) = (tree(rng, &self.pool, 2), tree(rng, &self.pool, 1));
            let (got, want) = (answers(&self.st[0], &f, &g), answers(&self.st[1], &f, &g));
            for (a, b) in got.iter().zip(&want) {
                assert_eq!(a, b, "{when}: filter {f}\nand {g}");
            }
            t[0] += 1;
            t[1] += u64::from(!want[0].ends_with(" 0") && !want[0].contains("ERROR"));
        }
    }
}

/// Random stores, random steps in a random order, after each step random questions.
#[test]
fn a_store_with_packs_answers_as_the_control_after_any_step() {
    let mut t = [0u64; 4];
    let mut steps = [0u64; 11];
    for seed in seeds() {
        let mut rng = Rng::new(seed);
        testing::CUT_ALL.set(rng.one_in(2));
        let pieces = !rng.one_in(3);
        let mut p = Two::new(&format!("any{seed}"), pieces);
        for i in 0..8 {
            let s = spans(&mut rng, &format!("r{i}"), i * 45);
            p.write(s, false);
        }
        p.publish(&mut rng, 2);
        for turn in 0..14 {
            let step = rng.below(11);
            steps[step] += 1;
            let trace = format!("r{}", rng.below(8));
            let at = rng.below(256) as i64;
            match step {
                0 | 1 => p.publish(&mut rng, 1 + step),
                2 => {
                    // Late spans of a run that can be packed.
                    let mut s = spans(&mut rng, &trace, at);
                    s.iter_mut().for_each(|s| s.span_id = format!("late{turn}-{}", s.span_id));
                    p.write(s, false);
                }
                // The same span ids again: a replace, also with another time, kind and user.
                3 | 4 => {
                    let s = spans(&mut rng, &trace, at);
                    p.write(s, true);
                }
                // A second copy of an id with a plain write.
                5 => {
                    let s = spans(&mut rng, &trace, at);
                    p.write(s[..1].to_vec(), false);
                }
                6 => p.st.iter().for_each(|s| s.delete_trace(&trace).unwrap()),
                7 => {
                    let what = match rng.below(3) {
                        0 => DeleteTraces::UserId("u0".into()),
                        1 => DeleteTraces::SessionId("c1".into()),
                        _ => DeleteTraces::Filter(read(json!({"anySpan": [{"traceId": trace, "not": {"text": {"words": "abab"}}}]}))),
                    };
                    let r = p.st.each_ref().map(|s| said(s.delete_traces(&what).map(|r| (r.traces_deleted, r.spans_deleted))));
                    assert_eq!(r[0], r[1], "seed {seed}, {what:?}");
                }
                8 => p.st.iter().for_each(|s| drop(s.purge_deleted().unwrap())),
                9 => {
                    let at = (20 + rng.below(100) as i64) * UNIT;
                    p.st.iter().for_each(|s| drop(s.drop_before(at).unwrap()));
                }
                _ => {
                    let dirs = p.dirs.clone();
                    p.commit();
                    let old = std::mem::replace(&mut p.st, [0, 1].map(|i| Store::open(p._dir.0.join(format!("gone{turn}-{i}")), opts(pieces)).unwrap()));
                    old.into_iter().for_each(|s| s.close().unwrap());
                    p.st = dirs.map(|d| Store::open(d, opts(pieces)).unwrap());
                }
            }
            p.commit();
            p.check(&format!("seed {seed} pieces {pieces}, turn {turn} step {step}"), &mut rng, 6, &mut t);
        }
        testing::CUT_ALL.set(false);
    }
    println!("review: {} filters, {} with a row; {} dead rows and {} packed documents seen at the checks; steps {steps:?}", t[0], t[1], t[2], t[3]);
    if seeds() == (0..16) {
        assert!(t[1] > 200 && t[2] > 0 && t[3] > 0);
    }
}

fn one(trace: &str, input: String) -> Span {
    let mut s = Span::new(trace, "s", "agent_run", 5);
    s.input = input;
    s
}

/// A marker at every place around the end of a frame, of a run and of a shared text; and the largest text that a
/// pack takes, with its first and its last word, next to a text one byte larger (it stays live).
#[test]
fn a_text_at_an_edge_and_the_largest_text() {
    let mut p = Two::new("edge", true);
    for d in 0..24usize {
        // The marker crosses byte 1,024 (the frame) at another place each time. The second span shares the start.
        let fill = "ab ".repeat(400);
        let head = &fill[..1005 + d];
        let mut a = one(&format!("e{d}"), format!("{head} mark{d} edge{d} end"));
        a.output = format!("{head} back{d}");
        let mut b = a.clone();
        b.span_id = "t".into();
        b.input.push_str(&format!(" more{d} mark{d}"));
        p.write(vec![a, b], false);
    }
    let big = |bytes: usize| {
        let mut t = "firstword ".to_string();
        while t.len() < bytes - 9 {
            t.push_str("ab ");
        }
        t.truncate(bytes - 9);
        t + " lastword"
    };
    p.write(vec![one("big", big(MAX_ROW)), one("over", big(MAX_ROW + 1))], false);
    p.commit();
    let small = Shape { frame: 1024, cut: 2048, page: 128, level: 1, ..SHAPE };
    let edges: Vec<String> = (0..24).map(|d| format!("e{d}")).collect();
    testing::publish_packs(&p.st[0], &edges, Some(small)).unwrap();
    let done = testing::publish_packs(&p.st[0], &["big".into(), "over".into()], None).unwrap();
    assert_eq!((done.traces, done.over.len()), (vec!["big".to_string()], 1));
    let mut found = 0;
    for d in 0..24 {
        for q in [
            json!({"words": format!("mark{d}")}),
            json!({"phrase": format!("mark{d} edge{d}")}),
            json!({"phrase": format!("mark{d} edge{d} end more{d}")}),
            json!({"contains": format!("rk{d} edge{d} e")}),
            json!({"contains": format!("end more{d} mark{d}")}),
            json!({"prefix": format!("ab mark{d} ed")}),
            json!({"phrase": format!("ab back{d}")}),
            json!({"phrase": format!("end ab back{d}")}), // input and output are two texts
        ] {
            let f: Filter = read(json!({ "text": q }));
            let n = p.st.each_ref().map(|s| s.count(&f).unwrap());
            assert_eq!(n[0], n[1], "{f:?}");
            found += n[1];
        }
    }
    assert!(found >= 24 * 6);
    for q in ["firstword ab", "ab lastword", "firstword", "lastword", "stword ab a", "a lastword"] {
        for kind in ["phrase", "contains", "words"] {
            let f: Filter = read(json!({"text": {kind: q}}));
            let not = Filter { not: Some(Box::new(f.clone())), ..Default::default() };
            for f in [f, not] {
                let n = p.st.each_ref().map(|s| s.count(&f).unwrap());
                assert_eq!(n[0], n[1], "{f:?}");
            }
        }
    }
}

/// Packs of spans with no text, and packs whose every row is dead (by a delete, by a replace, by a drop).
#[test]
fn packs_with_no_text_and_packs_with_no_live_row() {
    let mut p = Two::new("empty", true);
    for i in 0..6 {
        let mut s = one(&format!("r{i}"), String::new());
        s.started_at = i * 10 * UNIT;
        if i >= 3 {
            s.input = "a b".into();
        }
        p.write(vec![s], false);
    }
    p.commit();
    for i in [0, 1, 3, 4, 5] {
        testing::publish_packs(&p.st[0], &[format!("r{i}")], None).unwrap();
    }
    let ask = |p: &Two, when: &str| {
        let a = json!({"text": {"words": "a"}});
        for f in [a.clone(), json!({"not": a}), json!({"or": [a, {"traceId": "r0"}]}), json!({"not": {"not": a}}), json!({"or": [], "text": {"words": "a"}}), json!({"not": {"text": {"words": "a"}, "or": []}})] {
            let r = p.st.each_ref().map(|s| answers(s, &f, &f));
            assert_eq!(r[0], r[1], "{when}: {f}");
        }
    };
    ask(&p, "packed");
    p.st.iter().for_each(|s| s.delete_trace("r3").unwrap());
    p.commit();
    ask(&p, "deleted");
    let mut s = one("r4", "b".into());
    s.started_at = 40 * UNIT;
    p.write(vec![s], true);
    p.commit();
    ask(&p, "replaced");
    p.st.iter().for_each(|s| drop(s.drop_before(45 * UNIT).unwrap()));
    p.commit();
    ask(&p, "dropped");
    p.st.iter().for_each(|s| drop(s.purge_deleted().unwrap()));
    ask(&p, "merged");
    // Every trace gone.
    p.st.iter().for_each(|s| drop(s.delete_traces(&DeleteTraces::TraceIds((0..6).map(|i| format!("r{i}")).collect())).unwrap()));
    p.commit();
    ask(&p, "nothing left");
    assert_eq!(p.st[0].count(&Filter::default()).unwrap(), 0);
}

/// Readers that ask while spans are packed, replaced, and deleted. Every state that a commit shows has a sum that
/// a reader can test: each run has one span with `mark`; a replace keeps it; a run comes and goes whole, in one
/// commit. So a count is never over the runs, `mark` and `not mark` in one export add up, and a list has no span twice.
#[test]
fn readers_next_to_a_publish_a_replace_and_a_delete() {
    let dir = Dir::new("readers");
    let st = Store::open(dir.0.join("s"), opts(true)).unwrap();
    let run = |i: usize, v: usize| -> Vec<Span> {
        (0..3)
            .map(|k| {
                let mut s = Span::new(format!("r{i}"), format!("s{k}"), "agent_run", (i * 10 + k) as i64);
                s.input = format!("a b ab {} version{v} ba", if k == 1 { "mark here" } else { "plain" });
                s
            })
            .collect()
    };
    const RUNS: usize = 12;
    for i in 0..RUNS {
        st.write(run(i, 0)).unwrap();
    }
    st.commit().unwrap();
    let (stop, asked) = (AtomicBool::new(false), AtomicU64::new(0));
    std::thread::scope(|s| {
        for r in 0..3 {
            let (st, stop, asked) = (&st, &stop, &asked);
            s.spawn(move || {
                struct Gone<'a>(&'a AtomicBool);
                impl Drop for Gone<'_> {
                    fn drop(&mut self) {
                        self.0.store(true, SeqCst)
                    }
                }
                let _gone = Gone(stop);
                let mark: Filter = read(match r {
                    0 => json!({"text": {"words": "mark"}}),
                    1 => json!({"text": {"phrase": "mark here"}}),
                    _ => json!({"text": {"contains": "ark her"}}),
                });
                while !stop.load(SeqCst) {
                    let n = st.count(&mark).unwrap();
                    assert!((RUNS as u64 - 1..=RUNS as u64).contains(&n), "{n} runs with the mark");
                    let not = Filter { not: Some(Box::new(mark.clone())), ..Default::default() };
                    let n = st.count(&not).unwrap();
                    assert!(n == 2 * RUNS as u64 || n == 2 * (RUNS as u64 - 1), "{n} spans with no mark");
                    let l = st.search_query(&SearchQuery { filter: mark.clone(), limit: 100, preview_chars: Some(99), ..Default::default() }).unwrap();
                    let mut ids: Vec<&str> = l.spans.iter().map(|s| s.trace_id.as_str()).collect();
                    ids.sort_unstable();
                    let all = ids.len();
                    ids.dedup();
                    assert_eq!(ids.len(), all, "a span two times in one list");
                    assert!(all + 1 >= RUNS);
                    // One replace gives one version to all spans of a run, in one commit.
                    let both: Filter = read(json!({"or": [mark, {"not": mark}]}));
                    let e = st.export(&ExportQuery { filter: both }).unwrap().collect::<Result<String>>().unwrap();
                    assert_eq!(e.lines().count() % 3, 0, "a part of a run");
                    asked.fetch_add(4, SeqCst);
                }
            });
        }
        let mut rng = Rng::new(77);
        for v in 1..90 {
            if stop.load(SeqCst) {
                break;
            }
            let i = rng.below(RUNS);
            match rng.below(4) {
                0 => {
                    st.delete_trace(&format!("r{i}")).unwrap();
                    st.commit().unwrap();
                    st.write(run(i, v)).unwrap();
                }
                1 => drop(st.upsert(run(i, v)).unwrap()),
                2 => drop(st.purge_deleted().unwrap()),
                _ => {}
            }
            st.commit().unwrap();
            testing::publish_packs(&st, &[format!("r{i}")], None).unwrap();
        }
        stop.store(true, SeqCst);
    });
    let rule = testing::pack_rule(&st).unwrap();
    println!("review: {} answers of 3 readers; at the end {rule:?}", asked.load(SeqCst));
    assert!(asked.load(SeqCst) > 0 && rule.dead_rows > 0);
}

/// 40 packs that each hold some spans of one long trace: a trace in many packs and in the live rows counts once in
/// a list of traces, and its steps go over the borders of the packs.
#[test]
fn one_trace_in_many_packs() {
    let mut p = Two::new("parts", true);
    for k in 0..41 {
        let mut s = Span::new("long", format!("s{k:02}"), KINDS[k % 3], k as i64);
        s.parent_span_id = (k > 0).then(|| "s00".to_string());
        s.input = format!("a w{k} b");
        s.output = format!("v{k}");
        p.write(vec![s], false);
        p.commit();
        if k < 40 {
            assert_eq!(testing::publish_packs(&p.st[0], &["long".into()], None).unwrap().rows, 1);
        }
    }
    assert_eq!(testing::pack_rule(&p.st[0]).unwrap().packs, 40);
    for i in [0, 1, 7, 38, 39] {
        for q in [
            json!({"steps": [{"as": "x", "span": {"text": {"words": format!("w{i}")}}}, {"span": {"text": {"words": format!("v{}", i + 1)}}, "after": "x"}]}),
            json!({"steps": [{"as": "x", "span": {"text": {"words": format!("w{}", i + 1)}}}, {"span": {"text": {"words": format!("v{i}")}}, "after": "x"}]}),
            json!({"steps": [{"as": "x", "span": {"text": {"words": "w0"}}}, {"span": {"text": {"words": format!("v{i}")}}, "childOf": "x"}]}),
            json!({"anySpan": [{"text": {"words": "a"}}, {"text": {"phrase": format!("a w{i} b")}}]}),
            json!({"root": {"text": {"words": format!("w{i}")}}}),
        ] {
            let tq: TraceQuery = read(q.clone());
            let r = p.st.each_ref().map(|s| said(s.find_traces(&tq)));
            assert_eq!(r[0], r[1], "{q}");
        }
    }
}

/// A level with a text that no span has and an `errorText` in parts of words, over 16,384 different words in the
/// errors of one segment. The engine stops at the text and never opens the words of the errors, so the control
/// answers 0. The search of packs asked the condition on facts FIRST, in every segment, and refused. Now it asks the
/// error text after the time range, the other facts and the texts, and only in a segment that has a document left
/// (D-pack-int3-2). A `not` comes last, as in the engine.
#[test]
fn a_filter_that_the_control_answers_is_not_refused() {
    let p = errors_of_many_words("limit");
    let mut other = Vec::new();
    for f in [
        json!({"text": {"words": "nowhere"}, "errorText": {"contains": "z q"}}),
        json!({"kind": "none", "text": {"words": "a"}, "errorText": {"contains": "z q"}}),
        json!({"from": 100, "text": {"words": "a"}, "errorText": {"contains": "z q"}}),
        json!({"to": 0, "errorText": {"contains": "z q"}, "or": [{"text": {"words": "a"}}, {"kind": "tool_call"}]}),
        json!({"text": {"words": "nowhere"}, "not": {"errorText": {"contains": "z q"}}}),
        json!({"and": [{"from": 100, "text": {"words": "a"}}], "errorText": {"contains": "z q"}}),
        json!({"or": [{"from": 100, "text": {"words": "a"}, "errorText": {"contains": "z q"}}, {"text": {"phrase": "a b"}}]}),
        // Refused by both: a document is left.
        json!({"text": {"words": "a"}, "errorText": {"contains": "z q"}}),
        json!({"text": {"words": "a"}, "not": {"errorText": {"contains": "z q"}}}),
    ] {
        let fl: Filter = read(f.clone());
        let r = p.st.each_ref().map(|s| said(s.count(&fl)));
        println!("review: {f}\n  with packs: {}\n  the control: {}", r[0], r[1]);
        if r[0] != r[1] {
            other.push(f);
        }
    }
    assert!(other.is_empty(), "with packs another answer than the control for {other:?}");
}

/// The one case that is left of finding 1. A phrase of ten words is longer than the lists of a pack: they say "maybe"
/// for a row that has its first nine words and its last nine words, and not the phrase. The error text is asked
/// before the texts of such rows are read, so packs refuse where the control says 0. A refusal, never an answer.
#[test]
fn a_refusal_that_only_packs_give_is_left() {
    let mut p = Two::new("left", true);
    let ten = ["w0", "w1", "w2", "w3", "w4", "w5", "w6", "w7", "w8", "w9"];
    let spans = errors_of_many_words_spans(&format!("{} apart {}", ten[..9].join(" "), ten[1..].join(" ")));
    p.write(spans, false);
    p.commit();
    testing::publish_packs(&p.st[0], &p.traces(), None).unwrap();
    let phrase = json!({"text": {"phrase": ten.join(" ")}});
    let r = p.st.each_ref().map(|s| s.count(&read(phrase.clone())).unwrap());
    assert_eq!(r, [0, 0]);
    let mut both = phrase;
    both["errorText"] = json!({"contains": "z q"});
    assert_eq!(p.st[1].count(&read(both.clone())).unwrap(), 0);
    assert!(matches!(p.st[0].count(&read(both)), Err(Error::InvalidQuery(_))), "packs answer now: say so in agent-pack-store-search.md, Refusals");
}

/// The spans of `costAbove` of a contract come from packs and from live runs. A run whose cost is over the bound only
/// with its packed spans fails the contract, and one whose costly span has another text does not.
#[test]
fn the_cost_of_a_contract_counts_packed_spans() {
    let mut p = Two::new("cost", true);
    // (the text, the cost) of the spans of each run. The bound is 10 dollars.
    for (trace, spans) in [("both", [("pay now", 6), ("pay later", 6)]), ("packed", [("pay now", 11), ("a b", 1)]), ("under", [("pay now", 4), ("a b", 50)]), ("live", [("pay now", 7), ("pay later", 7)])] {
        let spans = spans.iter().enumerate().map(|(i, (text, cost))| {
            let mut s = one(trace, text.to_string());
            (s.span_id, s.cost) = (format!("s{i}"), Some(f64::from(*cost)));
            s
        });
        p.write(spans.collect(), false);
    }
    p.commit();
    testing::publish_packs(&p.st[0], &["both".into(), "packed".into(), "under".into()], None).unwrap();
    // One more live span of a packed run: a cost of both kinds of rows.
    let mut late = one("under", "pay again".into());
    (late.span_id, late.cost) = ("late".into(), Some(7.0));
    p.write(vec![late], false);
    p.commit();
    for (text, over) in [(json!({"words": "pay"}), vec!["both", "live", "packed", "under"]), (json!({"phrase": "pay now"}), vec!["packed"]), (json!({"contains": "ay lat"}), vec![])] {
        let c: Contract = read(json!({"version": 1, "scope": {}, "mode": "forbid", "predicate": {"costAbove": {"span": {"text": text}, "nanos": 10_000_000_000u64}}}));
        let r = p.st.each_ref().map(|s| said(s.check_contract(&c)));
        assert_eq!(r[0], r[1], "{text}");
        for t in ["both", "packed", "under", "live"] {
            assert_eq!(r[1].contains(&format!("\"{t}\"")), over.contains(&t), "{text}: run {t} in {}", r[1]);
        }
    }
}

/// Two damaged packs of three: the error names the first one of the commit in every order, a delete by such a filter
/// fails at the call, and the store still takes writes, deletes and questions after it.
#[test]
fn a_store_goes_on_after_a_delete_that_a_damaged_pack_stopped() {
    let dir = Dir::new("damage");
    let path = dir.0.join("s");
    let st = Store::open(&path, opts(true)).unwrap();
    let mut files = Vec::new();
    for i in 0..3 {
        // Every word is in every row, so only the text can say if they follow each other.
        let mut two = vec![one(&format!("r{i}"), "ab ba a1 ".repeat(30)), one(&format!("r{i}"), "ba ab a1 ".repeat(30))];
        two[1].span_id = "t".into();
        st.write(two).unwrap();
        st.commit().unwrap();
        files.push(testing::publish_packs(&st, &[format!("r{i}")], Some(Shape { depth: 1, blocks: 0, ..SHAPE })).unwrap().file);
    }
    st.close().unwrap();
    for f in &files[1..] {
        let file = internals::live_folder(&path).unwrap().join("packs").join(f);
        let mut bytes = std::fs::read(&file).unwrap();
        let at = bytes.len() / 10;
        bytes[at] ^= 0x55;
        std::fs::write(&file, &bytes).unwrap();
    }
    let st = Store::open(&path, opts(true)).unwrap();
    let q = json!({"text": {"contains": "ab ba a"}});
    for order in 0..20 {
        let before = testing::pack_search_order(1 + order as usize % 4, order);
        let r = st.count(&read(q.clone()));
        testing::pack_search_order(before.0, before.1);
        let e = r.unwrap_err().to_string();
        assert!(e.contains(&files[1]), "order {order}: {e}");
    }
    let what = DeleteTraces::Filter(read(json!({"not": {"anySpan": [q]}})));
    assert!(st.delete_traces(&what).is_err());
    st.write(vec![one("new", "ab".into())]).unwrap();
    st.delete_trace("r2").unwrap();
    st.delete_trace("r1").unwrap();
    st.commit().unwrap();
    // The two damaged packs have no live row now: they are not asked. Of run r0 one span has the words in this order.
    assert_eq!(st.count(&read(q)).unwrap(), 1);
    st.close().unwrap();
    Store::open(&path, opts(true)).unwrap().close().unwrap();
}

/// 20 spans with 20,000 different words in their errors.
fn errors_of_many_words_spans(input: &str) -> Vec<Span> {
    let all = (0..20).map(|i| {
        let mut s = one(&format!("r{i:02}"), input.into());
        s.error = Some((0..1000).map(|k| format!("q{:x}z ", i * 1000 + k)).collect());
        s
    });
    all.collect()
}

/// Those spans, packed, in one segment.
fn errors_of_many_words(tag: &str) -> Two {
    let mut p = Two::new(tag, true);
    p.write(errors_of_many_words_spans("a b"), false);
    p.commit();
    let traces = p.traces();
    testing::publish_packs(&p.st[0], &traces, None).unwrap();
    p
}

/// A filter that both stores refuse: with packs it is a refusal too (HTTP 400), never a damaged pack.
#[test]
fn a_refusal_of_a_condition_on_facts_stays_a_refusal() {
    let p = errors_of_many_words("refusal");
    // Both refuse this one, with the same words: a refusal, not a damaged pack.
    let all: Filter = read(json!({"text": {"words": "a"}, "errorText": {"contains": "z q"}}));
    assert!(p.st.iter().all(|s| matches!(s.count(&all), Err(Error::InvalidQuery(_)))));
}
