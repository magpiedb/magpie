//! The reviewer's own tests of gate 3 of the tight pack (ANU-157). `review/run.sh` copies them into
//! `crates/core/tests/` of a scratch worktree. They share no code with `pack_docs.rs`.
//!
//! One store gets packs, the control never does. Both get the same calls. More seeds: `REVIEW_SEEDS=0..200`.
#![cfg(feature = "test-next-format")]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::*;

const H: i64 = 3_600_000;

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("rev-pack-{}-{}", std::process::id(), N.fetch_add(1, SeqCst)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// SplitMix64.
#[derive(Clone)]
struct R(u64);
impl R {
    fn n(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % below.max(1) as u64) as usize
    }
    fn text(&mut self, words: usize) -> String {
        let mut t = String::new();
        for _ in 0..words {
            match self.n(30) {
                0 => t.push_str("\0\u{1}\r\n"),
                1 => t.push_str("\u{fffd}e\u{301}\u{200d}\u{1f469}\u{200d}\u{1f4bb} "),
                2 => t.push_str("\u{23a}\u{1e9e}\u{130}\u{212a}"),
                3 => t.push_str("\\n\\\"{}[]"),
                4 => t.push_str(&"long".repeat(80)),
                5 => t.push_str(&format!("mail{}@example.com ", self.n(9))),
                _ => t.push_str(&format!("w{}{}", self.n(700), [" ", ". ", ", ", "\n", "  "][self.n(5)])),
            }
        }
        t
    }
}

fn shape(r: &mut R) -> Option<Shape> {
    match r.n(3) {
        0 => None,
        1 => Some(Shape { frame: 1 << 10, cut: 3 << 10, page: 1 << 10, level: 1, ..SHAPE }),
        _ => Some(Shape { frame: 8 << 10, cut: 16 << 10, page: 2 << 10, level: 3, ..SHAPE }),
    }
}

type Known = BTreeSet<(String, String)>;

fn sorted(e: Export) -> Vec<String> {
    let t: String = e.collect::<Result<_>>().unwrap();
    let mut l: Vec<String> = t.lines().map(str::to_string).collect();
    l.sort();
    l
}

/// The known limit D142 of main (docs/DESIGN-UPGRADE.md): a preview of a trace over 200 characters can be of either copy
/// of a span id that was written twice, when both texts have the same first 200 characters (review_two_copies.rs shows
/// it with no pack). So in a trace with two copies of an id only the first 200 characters are compared.
fn known_limit(st: &Store, mut l: Vec<TraceRef>) -> Vec<TraceRef> {
    for t in &mut l {
        let spans = st.get_trace(&t.trace_id).unwrap();
        if spans.iter().map(|s| &s.span_id).collect::<BTreeSet<_>>().len() < spans.len() {
            for p in [&mut t.input_preview, &mut t.output_preview] {
                *p = p.take().map(|p| p.chars().take(200).collect());
            }
        }
    }
    l
}

/// Every public read that gives a text or a number, as (name, answer).
fn reads(st: &Store, known: &Known) -> Vec<(String, String)> {
    let mut o: Vec<(String, String)> = Vec::new();
    let traces: BTreeSet<&str> = known.iter().map(|k| k.0.as_str()).collect();
    o.push(("export".into(), sorted(st.export(&ExportQuery::default()).unwrap()).join("\n")));
    let bad = Filter { has_error: Some(true), ..Default::default() };
    o.push(("export errors".into(), sorted(st.export(&ExportQuery { filter: bad.clone() }).unwrap()).join("\n")));
    for (t, s) in known {
        o.push((format!("get_span {t}/{s}"), format!("{:?}", st.get_span(t, s).unwrap())));
    }
    for t in &traces {
        o.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t).unwrap())));
        o.push((format!("scores {t}"), format!("{:?}", st.get_scores(t).unwrap())));
        let ids: Vec<&str> = known.iter().filter(|k| k.0 == **t).map(|k| k.1.as_str()).rev().collect();
        o.push((format!("map_spans {t}"), format!("{:?}", internals::map_spans(st, t, &ids, |s| (s.input.clone(), s.output.clone())).unwrap())));
        let mut c = None;
        loop {
            let l = st.trace_spans(&TraceSpansQuery { trace_id: t.to_string(), limit: 3, cursor: c }).unwrap();
            o.push((format!("trace_spans {t}"), serde_json::to_string(&l).unwrap()));
            c = l.next_cursor;
            if c.is_none() {
                break;
            }
        }
    }
    for (n, limit) in [(1, 7), (200, 1000), (201, 5), (5000, 1000)] {
        for sort in [Sort::Newest, Sort::Oldest] {
            let mut c = None;
            loop {
                let l = st.search_query(&SearchQuery { limit, sort, cursor: c, preview_chars: Some(n), ..Default::default() }).unwrap();
                o.push((format!("search {n} {sort:?}"), format!("{:?}", l.spans)));
                c = l.next_cursor;
                if c.is_none() {
                    break;
                }
            }
            let mut c = None;
            loop {
                let l = st.find_traces(&TraceQuery { limit: limit.min(100), sort, cursor: c, preview_chars: Some(n), ..Default::default() }).unwrap();
                o.push((format!("find_traces {n} {sort:?}"), format!("{:?}", known_limit(st, l.traces))));
                c = l.next_cursor;
                if c.is_none() {
                    break;
                }
            }
        }
    }
    let mut c = None;
    loop {
        let l = st.find_sessions(&SessionQuery { limit: 2, cursor: c, ..Default::default() }).unwrap();
        o.push(("find_sessions".into(), serde_json::to_string(&l).unwrap()));
        c = l.next_cursor;
        if c.is_none() {
            break;
        }
    }
    for i in 0..3 {
        o.push((format!("get_session {i}"), serde_json::to_string(&st.get_session(&format!("se{i}")).unwrap()).unwrap()));
    }
    let t: Vec<&&str> = traces.iter().collect();
    for p in t.windows(2).step_by(2).take(4) {
        let q = DiffQuery { a: p[0].to_string(), b: p[1].to_string(), preview_chars: Some(150), ..Default::default() };
        o.push((format!("diff {} {}", p[0], p[1]), serde_json::to_string(&st.diff_traces(&q).unwrap()).unwrap()));
    }
    if t.len() >= 2 {
        let g = |x: &[&&str]| WhyGroup { trace_ids: Some(x.iter().map(|t| t.to_string()).collect()), ..Default::default() };
        let (a, b) = t.split_at(t.len() / 2);
        let mut v = serde_json::to_value(st.why_traces(&WhyQuery { a: g(a), b: Some(g(b)), compare: WhyCompare::Whole, ..Default::default() }).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("work");
        o.push(("why".into(), v.to_string()));
    }
    for by in [StrField::Kind, StrField::UserId, StrField::Model] {
        o.push((format!("sums {by:?}"), format!("{:?}", st.aggregate(&Filter::default(), GroupBy::Field(by), &[Metric::InputTokens, Metric::DurationMs, Metric::ErrorCount]).unwrap())));
    }
    o.push(("sum of errors".into(), format!("{:?}", st.aggregate(&bad, GroupBy::Field(StrField::Name), &[Metric::OutputTokens]).unwrap())));
    let tf = TraceFilter { any_span: vec![bad], any_score: vec![], ..Default::default() };
    o.push(("traces with an error".into(), format!("{:?}", known_limit(st, st.find_traces(&TraceQuery { filter: tf, limit: 100, preview_chars: Some(300), ..Default::default() }).unwrap().traces))));
    o
}

fn same(when: &str, a: &[(String, String)], b: &[(String, String)]) {
    for (x, y) in a.iter().zip(b) {
        if x != y {
            if std::env::var("REVIEW_DUMP").is_ok() {
                std::fs::write("/tmp/t/dump-p", &x.1).unwrap();
                std::fs::write("/tmp/t/dump-c", &y.1).unwrap();
            }
            let at = x.1.bytes().zip(y.1.bytes()).position(|(p, q)| p != q).unwrap_or(x.1.len().min(y.1.len()));
            let cut = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(100)..(at + 100).min(t.len())]).into_owned();
            panic!("{when}: {} / {} differ at byte {at}:\n  packs:   {:?}\n  control: {:?}", x.0, y.0, cut(&x.1), cut(&y.1));
        }
    }
    assert_eq!(a.len(), b.len(), "{when}: number of answers");
}

fn opts(pieces: bool, mask: bool) -> Options {
    let mask = mask.then(|| serde_json::from_value(serde_json::json!({"rules": [{"builtin": "email"}]})).unwrap());
    Options { commit_interval: None, durability: Durability::Os, pieces, mask, ..Default::default() }
}

fn seeds() -> std::ops::Range<u64> {
    let v = std::env::var("REVIEW_SEEDS").unwrap_or("0..30".into());
    let (a, b) = v.split_once("..").unwrap();
    a.parse().unwrap()..b.parse().unwrap()
}

/// A random list of calls, with a pack at any moment, and every read after each few calls.
#[test]
fn random_calls_with_packs_at_any_moment() {
    let mut done: BTreeMap<&str, u64> = BTreeMap::new();
    for seed in seeds() {
        let mut r = R(seed * 7919 + 13);
        let tmp = Tmp::new();
        let dirs = [tmp.0.join("p"), tmp.0.join("c")];
        let mask = seed % 4 == 0;
        let mut pieces = seed % 3 != 0;
        testing::CUT_ALL.set(seed % 2 == 0);
        testing::DIRTY.set(1); // the stores keep references, so a rebuild can be asked for at any time (also with pieces off)
        let mut st: Vec<Store> = dirs.iter().map(|d| Store::open(d, opts(pieces, mask)).unwrap()).collect();
        let mut follow: Option<Store> = None;
        let mut known = Known::new();
        let mut last: BTreeMap<(String, String), Span> = BTreeMap::new();
        let mut hist: BTreeMap<String, String> = BTreeMap::new();
        for step in 0..60 {
            let mut did = |what: &'static str| *done.entry(what).or_default() += 1;
            match r.n(24) {
                0..=8 => {
                    // Spans of one trace: a growing prompt, late, early or at an equal moment.
                    let t = format!("t{}", r.n(9));
                    let h = hist.entry(t.clone()).or_insert_with(|| r.text(150));
                    let mut spans = Vec::new();
                    for _ in 0..1 + r.n(4) {
                        let id = format!("s{}", r.n(1000));
                        let mut s = Span::new(t.clone(), id.clone(), ["model_generation", "tool_call", "agent"][r.n(3)], r.n(5) as i64 * H / 2 + r.n(4) as i64 - H);
                        s.name = format!("n{}", r.n(4));
                        s.session_id = (r.n(3) > 0).then(|| format!("se{}", r.n(3)));
                        s.user_id = (r.n(3) > 0).then(|| format!("us{}", r.n(3)));
                        s.model = (r.n(2) > 0).then(|| "m1".into());
                        s.ended_at = (r.n(4) > 0).then_some(s.started_at + r.n(5000) as i64);
                        s.input_tokens = r.n(100) as u64;
                        s.output_tokens = r.n(100) as u64;
                        s.parent_span_id = (r.n(3) > 0).then(|| format!("s{}", r.n(1000)));
                        s.attributes = (r.n(3) == 0).then(|| serde_json::json!({"k": r.n(5), "deep": {"x": "y"}}));
                        if r.n(6) == 0 {
                            s.status = Status::Error;
                            s.error = Some(format!("boom {}", r.n(4)));
                        }
                        s.input = match r.n(6) { 0 => String::new(), 1 => " \n".into(), _ => h.clone() };
                        s.output = match r.n(5) { 0 => String::new(), 1 => h.clone(), _ => { let n = r.n(60); r.text(n) } };
                        let more = r.n(40);
                        h.push_str(&r.text(more));
                        known.insert((t.clone(), id.clone()));
                        last.insert((t.clone(), id), s.clone());
                        spans.push(s);
                    }
                    for s in &st {
                        s.write(spans.clone()).unwrap();
                    }
                    did("write");
                }
                9..=11 if !last.is_empty() => {
                    let i = r.n(last.len());
                    let (_, s) = last.iter().nth(i).unwrap();
                    let mut s = s.clone();
                    match r.n(5) {
                        0 => {}
                        1 => s.input = r.text(80),
                        2 => s.output.clear(),
                        3 => (s.started_at, s.ended_at) = (s.started_at + H, s.ended_at.map(|t| t + H)),
                        _ => (s.input, s.output) = (s.output, s.input),
                    }
                    last.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
                    let copy = r.n(2) == 0; // a second copy of the id, or a replaced span
                    for x in &st {
                        if copy { x.write(vec![s.clone()]).unwrap() } else { x.upsert(vec![s.clone()]).unwrap() };
                    }
                    did(if copy { "second copy" } else { "replaced" });
                }
                12 => {
                    let t = format!("t{}", r.n(9));
                    st.iter().for_each(|s| s.delete_trace(&t).unwrap());
                    known.retain(|k| k.0 != t);
                    last.retain(|k, _| k.0 != t);
                    did("delete_trace");
                }
                13 => {
                    let what = match r.n(3) {
                        0 => DeleteTraces::UserId("us1".into()),
                        1 => DeleteTraces::Filter(TraceFilter { any_span: vec![Filter { has_error: Some(true), kind: Some("agent".into()), ..Default::default() }], ..Default::default() }),
                        _ => DeleteTraces::SessionId("se2".into()),
                    };
                    let n: Vec<_> = st.iter().map(|s| { let d = s.delete_traces(&what).unwrap(); (d.traces_deleted, d.spans_deleted, d.scores_deleted) }).collect();
                    assert_eq!(n[0], n[1], "seed {seed} step {step}: {what:?}");
                    // Which traces went: the control says it. (The spans are looked at by the ids that are left.)
                    let gone: Vec<_> = known.iter().filter(|k| st[1].get_span(&k.0, &k.1).unwrap().is_none()).cloned().collect();
                    for k in gone {
                        known.remove(&k);
                        last.remove(&k);
                        assert!(st[0].get_span(&k.0, &k.1).unwrap().is_none(), "seed {seed}: {k:?} is still there");
                    }
                    did("delete by a filter");
                }
                14 => {
                    let cut = (r.n(3) as i64 - 1) * H;
                    let n: Vec<_> = st.iter().map(|s| { let d = s.drop_before(cut).unwrap(); (d.spans_dropped, d.traces_dropped, d.traces_cut) }).collect();
                    assert_eq!(n[0], n[1], "seed {seed} step {step}: a drop");
                    let gone: Vec<_> = known.iter().filter(|k| st[1].get_span(&k.0, &k.1).unwrap().is_none()).cloned().collect();
                    for k in gone {
                        known.remove(&k);
                        last.remove(&k);
                    }
                    did("drop");
                }
                15 if !known.is_empty() => {
                    let i = r.n(known.len());
                    let k = known.iter().nth(i).unwrap().clone();
                    let mut sc = Score::new(k.0, format!("q{}", r.n(3)), r.n(10) as f64, 5);
                    sc.span_id = (r.n(2) == 0).then_some(k.1);
                    st.iter().for_each(|s| _ = s.write_scores(vec![sc.clone()]).unwrap());
                    did("score");
                }
                16 => {
                    let how = r.n(2) as u64; // 1: every write from now on writes its hour again
                    st.iter().for_each(|s| _ = testing::dirty(s, how));
                    did("rebuild on or off");
                }
                17 => {
                    st.iter().for_each(|s| _ = s.purge_deleted().unwrap());
                    did("merge (purge)");
                }
                18 => {
                    if r.n(2) == 0 {
                        st.drain(..).for_each(|s| s.close().unwrap());
                    } else {
                        st.clear(); // dropped with writes that no commit has: the log gives them back
                    }
                    pieces ^= r.n(2) == 0;
                    st = dirs.iter().map(|d| Store::open(d, opts(pieces, mask)).unwrap()).collect();
                    did("reopen");
                }
                19..=21 => {
                    let all: BTreeSet<String> = known.iter().map(|k| k.0.clone()).collect();
                    let some: Vec<String> = all.into_iter().filter(|_| r.n(3) > 0).collect();
                    st[1].commit().unwrap();
                    let form = shape(&mut r);
                    if std::env::var("REVIEW_NO_PACKS").is_ok() {
                        st[0].commit().unwrap(); // two stores with no pack: is a difference of the packs at all?
                        continue;
                    }
                    let p = testing::publish_packs(&st[0], &some, form).unwrap();
                    assert!(p.over.is_empty());
                    did(if p.pack.is_some() { "pack" } else { "pack of nothing" });
                }
                _ => {
                    st.iter().for_each(|s| assert!(s.commit().is_ok()));
                    did("commit");
                }
            }
            if step % 6 == 5 {
                st.iter().for_each(|s| assert!(s.commit().is_ok()));
                let when = format!("seed {seed} step {step}");
                let want = reads(&st[1], &known);
                same(&when, &reads(&st[0], &known), &want);
                testing::pack_rule(&st[0]).unwrap_or_else(|e| panic!("{when}: {e}"));
                let f = follow.get_or_insert_with(|| Store::open(&dirs[0], Options { read_only: true, ..opts(true, false) }).unwrap());
                f.refresh().unwrap();
                same(&format!("{when}, a follower"), &reads(f, &known), &want);
                *done.entry("whole compare").or_default() += 2;
                *done.entry("answers compared").or_default() += 2 * want.len() as u64;
            }
        }
        let rule = testing::pack_rule(&st[0]).unwrap();
        *done.entry("packed documents at the end").or_default() += rule.packed;
        *done.entry("dead rows at the end").or_default() += rule.dead_rows;
        testing::CUT_ALL.set(false);
        testing::DIRTY.set(0);
    }
    println!("review random: {done:?}");
}

fn fixed(tag: u64, traces: usize) -> Vec<Span> {
    let mut r = R(tag);
    let mut out = Vec::new();
    for t in 0..traces {
        let mut h = r.text(300);
        for i in 0..6 {
            let mut s = Span::new(format!("t{t}"), format!("t{t}s{i}"), "model_generation", t as i64 * H / 3 + i * 10);
            s.session_id = Some(format!("se{}", t % 3));
            (s.input, s.output) = (h.clone(), r.text(50));
            h.push_str(&s.output);
            out.push(s);
        }
    }
    out
}

fn known(spans: &[Span]) -> Known {
    spans.iter().map(|s| (s.trace_id.clone(), s.span_id.clone())).collect()
}

/// Two reader threads on the writer's store and one on a read-only store, while packs are published, segments are
/// merged and spans of other traces come. The answers for the first traces never change.
#[test]
fn readers_on_threads_over_publishes() {
    let tmp = Tmp::new();
    let spans = fixed(5, 12);
    let st = Store::open(tmp.0.join("s"), opts(true, false)).unwrap();
    for c in spans.chunks(9) {
        st.write(c.to_vec()).unwrap();
        st.commit().unwrap();
    }
    let ro = Store::open(tmp.0.join("s"), Options { read_only: true, ..opts(true, false) }).unwrap();
    let texts: BTreeMap<(String, String), (String, String)> = spans.iter().map(|s| ((s.trace_id.clone(), s.span_id.clone()), (s.input.clone(), s.output.clone()))).collect();
    let trace: Vec<String> = (0..12).map(|t| format!("{:?}", st.get_trace(&format!("t{t}")).unwrap())).collect();
    let ids: Vec<String> = (0..12).map(|t| format!("t{t}")).collect();
    let (stop, rounds) = (AtomicBool::new(false), AtomicU64::new(0));
    std::thread::scope(|sc| {
        for (n, s) in [&st, &st, &ro].into_iter().enumerate() {
            let (stop, rounds, texts, trace, spans) = (&stop, &rounds, &texts, &trace, &spans);
            sc.spawn(move || {
                let mut r = R(n as u64);
                while !stop.load(SeqCst) {
                    if n == 2 {
                        s.refresh().unwrap();
                    }
                    let one = &spans[r.n(spans.len())];
                    let got = s.get_span(&one.trace_id, &one.span_id).unwrap().unwrap();
                    assert!(got.input == one.input && got.output == one.output);
                    let t = r.n(12);
                    assert!(format!("{:?}", s.get_trace(&format!("t{t}")).unwrap()) == trace[t]);
                    if r.n(6) == 0 {
                        let mut seen = 0;
                        for line in s.export(&ExportQuery::default()).unwrap().collect::<Result<String>>().unwrap().lines() {
                            let x: Span = serde_json::from_str(line).unwrap();
                            if let Some(w) = texts.get(&(x.trace_id, x.span_id)) {
                                assert!(*w == (x.input, x.output));
                                seen += 1;
                            }
                        }
                        assert_eq!(seen, texts.len());
                    }
                    let q = SearchQuery { filter: Filter { trace_id: Some(format!("t{t}")), ..Default::default() }, limit: 100, preview_chars: Some(400), ..Default::default() };
                    for h in s.search_query(&q).unwrap().spans {
                        let w = &texts[&(h.trace_id.clone(), h.span_id.clone())];
                        assert_eq!(h.input_preview.as_deref(), Some(&*w.0.chars().take(400).collect::<String>()));
                    }
                    rounds.fetch_add(1, SeqCst);
                }
            });
        }
        let mut r = R(99);
        for round in 0..if std::env::var("REVIEW_SHORT").is_ok() { 6 } else { 24 } {
            let mut more = fixed(1000 + round, 2);
            more.iter_mut().for_each(|s| s.trace_id = format!("x{round}{}", s.trace_id));
            st.write(more).unwrap();
            let chosen: Vec<String> = if round < 12 { vec![ids[round as usize].clone()] } else { (0..round - 11).map(|n| format!("x{n}t0")).collect() };
            assert!(testing::publish_packs(&st, &chosen, shape(&mut r)).unwrap().pack.is_some());
            if round % 5 == 4 {
                st.purge_deleted().unwrap();
            }
        }
        stop.store(true, SeqCst);
    });
    let n = rounds.load(SeqCst);
    println!("review threads: {n} rounds of reads");
    assert!(n >= 3);
    same("at the end", &reads(&ro, &known(&spans)), &{ ro.refresh().unwrap(); reads(&st, &known(&spans)) });
}

/// A follower that is open while a pack file goes away: its answers go on, a new pack that is not there is an error
/// of the refresh with the name of the file, and the snapshot before it still reads.
#[test]
fn a_follower_and_a_lost_new_pack() {
    let tmp = Tmp::new();
    let spans = fixed(6, 4);
    let st = Store::open(tmp.0.join("s"), opts(true, false)).unwrap();
    st.write(spans.clone()).unwrap();
    st.commit().unwrap();
    testing::publish_packs(&st, &["t0".into(), "t1".into()], None).unwrap();
    let ro = Store::open(tmp.0.join("s"), Options { read_only: true, ..opts(true, false) }).unwrap();
    let want = reads(&ro, &known(&spans));
    let p = testing::publish_packs(&st, &["t2".into(), "t3".into()], None).unwrap();
    let path = internals::live_folder(tmp.0.join("s")).unwrap().join("packs").join(&p.file);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    testing::READ_WAIT_MS.store(300, SeqCst);
    let e = ro.refresh().unwrap_err().to_string();
    testing::READ_WAIT_MS.store(10_000, SeqCst);
    assert!(e.contains(&p.file), "{e}");
    same("the snapshot before", &reads(&ro, &known(&spans)), &want);
    std::fs::write(&path, bytes).unwrap();
    ro.refresh().unwrap();
    same("the file came back", &reads(&ro, &known(&spans)), &want);
    assert_eq!(testing::packs(&ro).len(), 2);
}

// ---- A file that is wrong BEHIND right checksums ----

fn crc(b: &[u8]) -> u32 {
    // CRC-32 of zlib, bit by bit: the test takes nothing from the code under test.
    !b.iter().fold(!0u32, |mut c, x| {
        c ^= *x as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
        c
    })
}

struct Part {
    kind: u16,
    flags: u16,
    plain: u64,
    bytes: Vec<u8>,
}

fn parts(b: &[u8]) -> (Vec<u8>, Vec<Part>) {
    let n = b.len();
    let flen = u32::from_le_bytes(b[n - 16..n - 12].try_into().unwrap()) as usize;
    let foot = &b[n - 16 - flen..n - 16];
    let g = |a: usize| u64::from_le_bytes(foot[a..a + 8].try_into().unwrap());
    let list = (0..(flen - 44) / 32)
        .map(|i| {
            let a = 44 + i * 32;
            let (at, len) = (g(a + 8) as usize, g(a + 16) as usize);
            Part { kind: u16::from_le_bytes([foot[a], foot[a + 1]]), flags: u16::from_le_bytes([foot[a + 2], foot[a + 3]]), plain: g(a + 24), bytes: b[at..at + len].to_vec() }
        })
        .collect();
    (foot[..44].to_vec(), list)
}

/// The file again, every checksum right. Returns the bytes and the checksum of the footer.
fn seal(head: &[u8], list: &[Part]) -> (Vec<u8>, u32) {
    let (mut out, mut foot) = (Vec::new(), head.to_vec());
    for p in list {
        foot.extend(p.kind.to_le_bytes());
        foot.extend(p.flags.to_le_bytes());
        foot.extend(crc(&p.bytes).to_le_bytes());
        foot.extend((out.len() as u64).to_le_bytes());
        foot.extend((p.bytes.len() as u64).to_le_bytes());
        foot.extend(p.plain.to_le_bytes());
        out.extend(&p.bytes);
    }
    let c = crc(&foot);
    out.extend(&foot);
    out.extend((foot.len() as u32).to_le_bytes());
    out.extend(c.to_le_bytes());
    out.extend(b"MAGPACK\0");
    (out, c)
}

/// Writes the file under a new name of the commit's own list: its length and its checksum in the payload are right.
fn name_it(live: &Path, file: &str, bytes: &[u8], c: u32) {
    std::fs::write(live.join("packs").join(file), bytes).unwrap();
    let meta = live.join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
    let mut p: serde_json::Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["packs"][0]["len"] = bytes.len().into();
    p["packs"][0]["crc"] = c.into();
    m["payload"] = p.to_string().into();
    std::fs::write(&meta, serde_json::to_vec(&m).unwrap()).unwrap();
}

#[test]
fn damage_behind_right_checksums() {
    let tmp = Tmp::new();
    let spans = fixed(8, 5);
    let dir = tmp.0.join("s");
    let st = Store::open(&dir, opts(true, false)).unwrap();
    st.write(spans.clone()).unwrap();
    let p = testing::publish_packs(&st, &(0..5).map(|t| format!("t{t}")).collect::<Vec<_>>(), Some(Shape { frame: 4 << 10, cut: 8 << 10, page: 1 << 10, level: 3, ..SHAPE })).unwrap();
    st.close().unwrap();
    let live = internals::live_folder(&dir).unwrap();
    let good = std::fs::read(live.join("packs").join(&p.file)).unwrap();
    // The rebuilt file with no change reads right: the tool of this test is right.
    let (head, list) = parts(&good);
    let (again, c) = seal(&head, &list);
    assert_eq!(again, good);
    let look = |what: &str| -> [u64; 3] {
        let mut n = [0; 3]; // right texts, errors, other texts
        let st = match Store::open(&dir, Options { read_only: true, ..opts(true, false) }) {
            Ok(st) => st,
            Err(e) => panic!("{what}: the open reads nothing of a pack: {e}"),
        };
        for s in &spans {
            match st.get_span(&s.trace_id, &s.span_id) {
                Ok(Some(g)) if g.input == s.input && g.output == s.output => n[0] += 1,
                Ok(Some(_)) => n[2] += 1,
                Ok(None) => panic!("{what}: a span is gone"),
                Err(e) => {
                    assert!(e.to_string().contains(&p.file), "{what}: {e}");
                    n[1] += 1;
                }
            }
        }
        let _ = st.export(&ExportQuery::default()).unwrap().collect::<Result<String>>();
        let _ = st.get_trace("t1");
        let _ = st.search_query(&SearchQuery { limit: 100, preview_chars: Some(50), ..Default::default() });
        n
    };
    name_it(&live, &p.file, &again, c);
    assert_eq!(look("no change"), [spans.len() as u64, 0, 0]);
    let mut r = R(3);
    let mut sums: BTreeMap<String, [u64; 4]> = BTreeMap::new();
    for i in 0..400 {
        let (mut head, mut list) = parts(&good);
        let kind = [0, 1, 2, 3, 3, 3][i % 6]; // the numbers of the footer, the frames, the start text, the directory
        let what = match kind {
            0 => {
                let at = 4 * r.n(11);
                head[at + r.n(2)] ^= 1 << r.n(8);
                "footer".to_string()
            }
            1 => {
                // A bit of the packed frames, and the checksum of the frame in the directory made right.
                let f = list.iter().position(|p| p.kind == 1).unwrap();
                let d = list.iter().position(|p| p.kind == 3).unwrap();
                let mut dir = zstd::decode_all(&list[d].bytes[..]).unwrap();
                // Frames stand one after the other, each one zstd frame.
                let (mut at, all, mut frames) = (0, list[f].bytes.clone(), Vec::new());
                while at < all.len() {
                    let n = zstd::zstd_safe::find_frame_compressed_size(&all[at..]).unwrap();
                    frames.push(at..at + n);
                    at += n;
                }
                let one = frames[r.n(frames.len())].clone();
                let old = crc(&all[one.clone()]).to_le_bytes();
                list[f].bytes[one.start + r.n(one.len())] ^= 1 << r.n(8);
                let new = crc(&list[f].bytes[one]).to_le_bytes();
                let at = dir.windows(4).position(|w| w == old).unwrap();
                dir[at..at + 4].copy_from_slice(&new);
                list[d].bytes = zstd::encode_all(&dir[..], 3).unwrap();
                "frame".to_string()
            }
            k => {
                let d = list.iter().position(|p| p.kind == k).unwrap();
                let mut plain = zstd::decode_all(&list[d].bytes[..]).unwrap();
                let at = r.n(plain.len());
                plain[at] ^= 1 << r.n(8);
                list[d].bytes = zstd::encode_all(&plain[..], 3).unwrap();
                if k == 2 { "start text" } else { "directory" }.to_string()
            }
        };
        let (bytes, c) = seal(&head, &list);
        name_it(&live, &p.file, &bytes, c);
        let n = look(&format!("change {i} of the {what}"));
        let s = sums.entry(what).or_default();
        (0..3).for_each(|k| s[k] += n[k]);
        s[3] += 1;
    }
    println!("review behind checksums: part -> [right texts, errors, other texts, changed files]: {sums:?}");
}

/// Names of a pack in the payload that are paths, or not of the form.
#[test]
fn a_wrong_name_in_the_payload_opens_nothing() {
    let tmp = Tmp::new();
    let dir = tmp.0.join("s");
    let st = Store::open(&dir, opts(true, false)).unwrap();
    st.write(fixed(8, 2)).unwrap();
    testing::publish_packs(&st, &["t0".into()], None).unwrap();
    st.close().unwrap();
    let meta = internals::live_folder(&dir).unwrap().join("meta.json");
    let good = std::fs::read(&meta).unwrap();
    let edit = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut m: serde_json::Value = serde_json::from_slice(&good).unwrap();
        let mut p: serde_json::Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
        f(&mut p);
        m["payload"] = p.to_string().into();
        std::fs::write(&meta, serde_json::to_vec(&m).unwrap()).unwrap();
        [true, false].map(|read_only| Store::open(&dir, Options { read_only, ..opts(true, false) }).err().map(|e| e.to_string()))
    };
    testing::READ_WAIT_MS.store(200, SeqCst);
    for name in ["../meta.json", "0-0-../../../../etc.pack", "0-0-0123456789ABCDEF.pack", "0-0-0123456789abcdef.pack/", "1-0-0123456789abcdef.pack", ""] {
        let e = edit(&|p| p["packs"][0]["file"] = name.into());
        assert!(e.iter().all(|e| e.as_ref().is_some_and(|e| e.contains("the store is damaged"))), "{name:?}: {e:?}");
    }
    let e = edit(&|p| p["packs"] = serde_json::json!([p["packs"][0], p["packs"][0]]));
    assert!(e.iter().all(|e| e.as_ref().is_some_and(|e| e.contains("out of order"))), "{e:?}");
    // The list is gone, the documents are not: an error of the read, not an empty text.
    let _ = edit(&|p| drop(p.as_object_mut().unwrap().remove("packs")));
    std::fs::write(&meta, &good).unwrap();
    let _ = edit(&|p| drop(p.as_object_mut().unwrap().remove("packs")));
    let st = Store::open(&dir, Options { read_only: true, ..opts(true, false) }).unwrap();
    assert!(st.get_span("t0", "t0s1").unwrap_err().to_string().contains("the store is damaged"));
    assert!(st.get_trace("t0").is_err());
    testing::READ_WAIT_MS.store(10_000, SeqCst);
}

/// A drop, a delete, a replaced packed span and a late span that stop BETWEEN their two commits (the traces index has
/// it, the span index has not). The next open ends them. The pack list must go on in the payload of that open.
#[test]
fn a_stop_between_the_two_commits_keeps_the_packs() {
    // With no write log the payload that the open writes is the LAST one: no replay commits again and hides a lost list.
    for (how, log) in [("drop", true), ("delete", true), ("replaced", true), ("late", true), ("drop", false), ("delete", false)] {
        for pieces in [true, false] {
            let opts = |pieces, mask| Options { durability: if log { Durability::Os } else { Durability::None }, ..opts(pieces, mask) };
            let tmp = Tmp::new();
            let spans = fixed(9, 6); // 6 traces, from hour 0 to hour 1.7
            let mut st: Vec<Store> = ["p", "c"].iter().map(|d| Store::open(tmp.0.join(d), opts(pieces, false)).unwrap()).collect();
            st.iter().for_each(|s| assert!(s.write(spans.clone()).is_ok() && s.commit().is_ok()));
            testing::publish_packs(&st[0], &(0..5).map(|t| format!("t{t}")).collect::<Vec<_>>(), None).unwrap();
            let named = testing::packs(&st[0]);
            let mut new = spans[7].clone();
            new.input = "another text".into();
            if how == "late" {
                (new.span_id, new.started_at) = ("late".into(), new.started_at - 1);
            }
            let act = |s: &Store| -> Result<()> {
                match how {
                    "drop" => s.drop_before(H).map(|_| ()),
                    "delete" => s.delete_traces(&DeleteTraces::TraceIds(vec!["t1".into(), "t5".into()])).map(|_| ()),
                    _ => s.upsert(vec![new.clone()]).and_then(|_| s.commit()).map(|_| ()),
                }
            };
            act(&st[1]).unwrap();
            testing::fail_commits(&st[0], 1, 1);
            let e = act(&st[0]);
            assert!(e.is_err(), "{how}: the stop did not come");
            st.clear();
            for open in 0..2 {
                st = ["p", "c"].iter().map(|d| Store::open(tmp.0.join(d), opts(pieces, false)).unwrap()).collect();
                st.iter().for_each(|s| assert!(s.commit().is_ok()));
                assert_eq!(testing::packs(&st[0]), named, "{how}, pieces {pieces}, open {open}: the packs of the store");
                testing::pack_rule(&st[0]).unwrap();
                let left: Known = known(&spans).into_iter().chain([(new.trace_id.clone(), new.span_id.clone())]).filter(|k| st[1].get_span(&k.0, &k.1).unwrap().is_some()).collect();
                same(&format!("{how}, pieces {pieces}, open {open}"), &reads(&st[0], &left), &reads(&st[1], &left));
                st.clear();
            }
        }
    }
}
