//! The joins of scores (`any_score` of a trace query, `aggregate_scores` with a side of the traces) after F195 against the
//! joins before it (`testing::ScoreJoin::Before`), and the work of one trace with a score condition, in counts.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};

use magpiedb::testing::{ScoreJoin, ID_SET_WALK, SCORE_JOIN, SCORE_WORK, SPREAD_DOCS, TERM_FILES};
use magpiedb::*;

/// `SCORE_WORK` counts the whole process.
static ALONE: Mutex<()> = Mutex::new(());
fn alone() -> MutexGuard<'static, ()> {
    ALONE.lock().unwrap_or_else(|e| e.into_inner())
}

struct Dir(std::path::PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("magpie-score-joins-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// splitmix64
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize].clone()
    }
}

/// 80 ids: one the start of another, signs before letters, 2 to 4 bytes a character, too long for a term. The last 20
/// have no span.
fn trace_id(n: u64) -> String {
    match n % 6 {
        _ if n == 77 || n == 17 => {
            testing::OLD_IDS.set(true); // a store of an older build can have it
            "L".repeat(65_531 + n as usize % 2)
        }
        0 => "a".repeat(1 + n as usize / 6),
        1 => format!("{:016x}", Rng(n).next()),
        2 => format!("t{n}"),
        3 => format!("t-{n:03}"),
        4 => format!("é{n}"),
        _ => format!("🪶\u{0}{n}"),
    }
}

const NAMES: [&str; 3] = ["q", "quality", "é"];
const VALUES: [f64; 8] = [0.0, -0.0, 0.3, 0.30000000000000004, -1.5, 1.0, 1e300, -1e-300];
const LABELS: [&str; 4] = ["pass", "fail", "pa", ""];

fn span(r: &mut Rng) -> Span {
    let mut s = Span::new(trace_id(r.below(60)), format!("s{}", r.below(4)), r.pick(&["agent_run", "tool_call"]), 1_000 + r.below(20) as i64);
    s.name = format!("name {}", r.below(3));
    s.user_id = r.chance(85).then(|| format!("u{}", r.below(12)));
    s.session_id = r.chance(50).then(|| format!("session {}", r.below(5)));
    s.parent_span_id = r.chance(40).then(|| "s0".to_string());
    s.model = r.chance(50).then(|| format!("m{}", r.below(3)));
    s.environment = r.chance(50).then(|| r.pick(&["prod", "dev"]).to_string());
    s.status = if r.chance(15) { Status::Error } else { Status::Ok };
    s.attributes = r.chance(60).then(|| serde_json::json!({"v": r.below(3), "w": {"x": "y"}}));
    s
}

fn score(r: &mut Rng) -> Score {
    let mut s = Score::new(trace_id(r.below(80)), r.pick(&NAMES), r.pick(&VALUES), 1_000 + r.below(30) as i64);
    if r.chance(12) {
        (s.trace_id, s.session_id) = (String::new(), Some(format!("session {}", r.below(5))));
    } else {
        s.span_id = r.chance(40).then(|| format!("s{}", r.below(4)));
    }
    s.label = r.chance(50).then(|| r.pick(&LABELS).to_string());
    if s.label.as_deref().is_some_and(|l| !l.is_empty()) && r.chance(50) {
        s.score_type = Some(ScoreType::Category);
    }
    s.source = r.chance(40).then(|| r.pick(&["human", "judge"]).to_string());
    s.author_id = r.chance(30).then(|| format!("a{}", r.below(2)));
    s.eval_id = r.chance(30).then(|| {
        if r.chance(10) {
            testing::OLD_IDS.set(true); // a store of an older build can have such a key
            "E".repeat(65_531)
        } else {
            format!("e{}", r.below(2))
        }
    });
    s
}

fn score_filter(r: &mut Rng) -> ScoreFilter {
    let ends = [0.0, -0.0, 0.3, 1.0, -1.5, 1e300, f64::INFINITY, f64::NEG_INFINITY, f64::NAN];
    ScoreFilter {
        name: r.pick(&["q", "q", "quality", "é", "nothing"]).into(),
        min: r.chance(25).then(|| r.pick(&ends)),
        max: r.chance(25).then(|| r.pick(&ends)),
        label: r.chance(15).then(|| r.pick(&["pass", "fail", "pa", "no", ""]).to_string()),
        source: r.chance(10).then(|| "human".to_string()),
        author_id: r.chance(8).then(|| "a1".to_string()),
        eval_id: r.chance(8).then(|| if r.chance(30) { "E".repeat(65_531) } else { "e1".to_string() }),
        from: r.chance(15).then(|| 1_000 + r.below(32) as i64),
        to: r.chance(15).then(|| 1_000 + r.below(32) as i64),
    }
}

/// Every shape: one narrow condition or several, none, joins of spans and of roots next to it, `and`, `or`, `not`.
fn trace_filter(r: &mut Rng, depth: u32) -> TraceFilter {
    let mut f = TraceFilter::default();
    if r.chance(50) {
        // one condition alone: most often some trace meets it
        match r.below(4) {
            0 => f.trace_id = Some(trace_id(r.below(80))),
            1 => f.environment = Some("prod".into()),
            _ => f.user_id = Some(format!("u{}", r.below(13))),
        }
        return f;
    }
    if r.chance(30) {
        f.trace_id = Some(trace_id(r.below(82)));
    }
    if r.chance(45) {
        f.user_id = Some(format!("u{}", r.below(13)));
    }
    if r.chance(15) {
        f.session_id = Some(format!("session {}", r.below(6)));
    }
    if r.chance(10) {
        f.name = Some(format!("name {}", r.below(4)));
    }
    if r.chance(10) {
        f.environment = Some("prod".into());
    }
    if r.chance(10) {
        f.has_error = Some(r.chance(50));
    }
    if r.chance(15) {
        (f.from, f.to) = (Some(1_000 + r.below(20) as i64), r.chance(50).then(|| 1_000 + r.below(25) as i64));
    }
    if r.chance(8) {
        f.span_count = Some(NumRange { min: Some(1 + r.below(4)), max: None });
    }
    if r.chance(12) {
        // two conditions on one span: a join
        f.any_span = vec![Filter { name: Some(format!("name {}", r.below(3))), model: Some("m1".into()), ..Default::default() }];
    }
    if r.chance(10) {
        f.root = Some(Filter { model: Some(format!("m{}", r.below(3))), ..Default::default() });
    }
    if r.chance(45) {
        f.any_score = (0..1 + r.below(3)).map(|_| score_filter(r)).collect();
    }
    if depth < 2 {
        if r.chance(12) {
            f.and = vec![trace_filter(r, depth + 1)];
        }
        if r.chance(12) {
            f.or = Some((0..r.below(4)).map(|_| trace_filter(r, depth + 1)).collect());
        }
        if r.chance(12) {
            f.not = Some(Box::new(trace_filter(r, depth + 1)));
        }
    }
    f
}

fn said<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Ok(x) => format!("{x:?}"),
        Err(e) => format!("error: {e}"),
    }
}

/// The answer of before, and that every other way gives it too.
fn same(ctx: &str, call: &dyn Fn() -> String) -> String {
    SCORE_JOIN.set(ScoreJoin::Before);
    let want = call();
    for join in [ScoreJoin::Product, ScoreJoin::Few, ScoreJoin::All] {
        for walk in [None, Some(false), Some(true)] {
            (SCORE_JOIN.set(join), ID_SET_WALK.set(walk));
            let got = call();
            assert!(got == want, "{ctx}, {join:?}, walk {walk:?}\n now {got}\n before {want}");
        }
    }
    (SCORE_JOIN.set(ScoreJoin::Product), ID_SET_WALK.set(None));
    TERM_FILES.set(Some(|_| false));
    assert!(call() == want, "{ctx}: no term file in memory");
    TERM_FILES.set(None);
    want
}

#[test]
fn every_join_gives_the_answer_of_before() {
    let _alone = alone();
    let seeds: u64 = std::env::var("MAGPIE_SCORE_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(5);
    let (mut asked, mut found, mut few, mut summed, mut most) = (0, 0, 0, 0, 0);
    for seed in 0..seeds {
        let r = &mut Rng(seed);
        let dir = Dir::new(&format!("random-{seed}"));
        let mut st = Store::open(&dir.0, opts()).unwrap();
        SPREAD_DOCS.set(r.pick(&[0, 1_000_000]));
        for step in 0..14 {
            for _ in 0..r.below(3) {
                st.upsert((0..r.below(30)).map(|_| span(r)).collect::<Vec<_>>()).unwrap();
            }
            // the pool is small: many of them replace a score
            st.write_scores((0..r.below(60)).map(|_| score(r)).collect::<Vec<_>>()).unwrap();
            if r.chance(25) {
                st.delete_trace(&trace_id(r.below(80))).unwrap();
            }
            st.commit().unwrap();
            if r.chance(10) {
                st.purge_deleted().unwrap();
            }
            if step == 9 {
                st.close().unwrap();
                st = Store::open(&dir.0, opts()).unwrap();
            }
            most = most.max(st.segments().unwrap().iter().filter(|s| s.index == "traces").count());
            for i in 0..12 {
                let ctx = format!("seed {seed}, step {step}, query {i}");
                let mut q = TraceQuery { filter: trace_filter(r, 0), limit: r.pick(&[0, 1, 5, 100]), ..Default::default() };
                if r.chance(70) {
                    q.any_score = (0..1 + r.below(2)).map(|_| score_filter(r)).collect();
                }
                if r.chance(10) {
                    q.steps = vec![Step { span: Filter { kind: Some("tool_call".into()), ..Default::default() }, ..Default::default() }];
                }
                let held = SCORE_WORK[3].load(Relaxed);
                let l = same(&format!("{ctx}: {q:?}"), &|| said(st.find_traces(&q)));
                few += u64::from(SCORE_WORK[3].load(Relaxed) > held);
                asked += 1;
                found += u64::from(!l.starts_with("TraceList { count: 0,"));

                let group = |r: &mut Rng| match r.below(4) {
                    0 => ScoreGroupBy::RootAttribute(r.pick(&["v", "w.x", "no"]).into()),
                    _ => ScoreGroupBy::TraceField(r.pick(&[TraceField::Model, TraceField::UserId, TraceField::Name, TraceField::Environment])),
                };
                let mut a = ScoreAggregateQuery { score: score_filter(r), traces: r.chance(75).then(|| trace_filter(r, 0)), percentiles: vec![50.0], ..Default::default() };
                match r.below(4) {
                    0 => {}
                    1 => a.group_by = ScoreGroupBy::Time { bucket_ms: 7 },
                    2 => a.group_by = group(r),
                    _ => (a.group_by, a.then_by, a.limit) = (ScoreGroupBy::Time { bucket_ms: 7 }, Some(group(r)), Some(2)),
                }
                summed += u64::from(same(&format!("{ctx}: {a:?}"), &|| said(st.aggregate_scores(&a))) != "[]");
            }
        }
        st.close().unwrap();
        // The same files, opened to read only.
        let st = Store::open(&dir.0, Options { read_only: true, ..opts() }).unwrap();
        for _ in 0..10 {
            let q = TraceQuery { filter: trace_filter(r, 0), any_score: vec![score_filter(r)], ..Default::default() };
            same(&format!("seed {seed}, read only: {q:?}"), &|| said(st.find_traces(&q)));
        }
    }
    SPREAD_DOCS.set(1_000_000);
    println!("{asked} lists, {found} with a trace, {few} with a join of scores; {summed} sums with a row; at most {most} segments");
    assert!(found * 10 > asked && few * 3 > asked && summed * 10 > asked && most >= 5, "the random stores are too poor");
}

/// A condition that is refused while its join runs: the error comes, or not, as before. It comes when some trace of the
/// store has the score, also when no trace of the few has it.
#[test]
fn a_refused_join_is_refused_as_before() {
    let _alone = alone();
    let dir = Dir::new("refused");
    let st = Store::open(&dir.0, opts()).unwrap();
    let mut long = Span::new("long", "s", "agent_run", 1);
    long.input = (0..16_384).map(|i| format!("w{i}x")).chain(["stop".to_string()]).collect::<Vec<_>>().join(" ");
    let of = |t: &str, u: &str| {
        let mut s = Span::new(t, "s", "agent_run", 2);
        s.user_id = Some(u.into());
        s
    };
    st.write(vec![long, of("a", "scored"), of("b", "plain")]).unwrap();
    st.write_scores((0..200).map(|i| Score::new("a", "q", 0.5, i)).chain((0..200).map(|i| Score::new(format!("x{i}"), "q", 0.5, i)))).unwrap();
    st.commit().unwrap();
    let words = Filter { text: Some(Text::contains("x stop")), ..Default::default() };
    let mut refused = 0;
    for user in ["scored", "plain", "nobody"] {
        for name in ["q", "nothing"] {
            let score = ScoreFilter { name: name.into(), ..Default::default() };
            let f = |f: TraceFilter| TraceFilter { user_id: Some(user.into()), ..f };
            let one = || TraceFilter { root: Some(words.clone()), ..Default::default() };
            for filter in [f(one()), f(TraceFilter { not: Some(Box::new(one())), ..Default::default() }), f(TraceFilter { or: Some(vec![one()]), ..Default::default() })] {
                let q = TraceQuery { filter: filter.clone(), any_score: vec![score.clone()], ..Default::default() };
                let got = same(&format!("{q:?}"), &|| said(st.find_traces(&q)));
                assert_eq!(got.contains("16384"), name == "q", "{got}");
                let a = ScoreAggregateQuery { score: score.clone(), traces: Some(filter), ..Default::default() };
                let got = same(&format!("{a:?}"), &|| said(st.aggregate_scores(&a)));
                assert_eq!(got.contains("16384"), name == "q", "{got}");
                refused += u64::from(name == "q");
            }
        }
    }
    assert_eq!(refused, 9);
}

/// A text of more than 65,530 bytes is in the column and not in the terms: a condition on it finds nothing, as before.
#[test]
fn a_text_too_long_for_a_term_is_not_found() {
    let _alone = alone();
    let dir = Dir::new("long");
    let st = Store::open(&dir.0, opts()).unwrap();
    st.write(vec![Span::new("a", "s", "agent_run", 1)]).unwrap();
    let of = |n: usize| "E".repeat(n);
    testing::OLD_IDS.set(true); // a store of an older build can have it: the key of both scores is too long
    for n in [65_530, 65_531] {
        let mut s = Score::new("a", format!("q{n}"), 0.5, 1);
        s.eval_id = Some(of(n));
        st.write_scores(vec![s]).unwrap();
    }
    st.commit().unwrap();
    for (n, count) in [(65_530, 1), (65_531, 0)] {
        let score = ScoreFilter { name: format!("q{n}"), eval_id: Some(of(n)), ..Default::default() };
        let q = TraceQuery { filter: TraceFilter { trace_id: Some("a".into()), ..Default::default() }, any_score: vec![score], ..Default::default() };
        same("a long eval id", &|| said(st.find_traces(&q)));
        assert_eq!(st.find_traces(&q).unwrap().count, count, "{n} bytes");
    }
}

/// What a call did: ids looked up, terms walked, lists read, ids and rows held.
fn work(call: impl FnOnce() -> u64) -> (u64, [u64; 4]) {
    SCORE_WORK.iter().for_each(|n| n.store(0, Relaxed));
    let answer = call();
    (answer, std::array::from_fn(|i| SCORE_WORK[i].load(Relaxed)))
}

/// One trace, or one user of two traces, with a score condition: the same work with 300 scored traces and with 6,000.
#[test]
fn a_few_traces_cost_the_same_in_a_large_store() {
    let _alone = alone();
    TERM_FILES.set(Some(|_| true));
    let of = |traces: usize| {
        let dir = Dir::new(&format!("work-{traces}"));
        let st = Store::open(&dir.0, opts()).unwrap();
        for part in (0..traces).collect::<Vec<_>>().chunks(traces / 3) {
            st.write(part.iter().map(|i| {
                let mut s = Span::new(format!("t{i}"), "s", "agent_run", *i as i64);
                s.user_id = Some(format!("u{}", i / 2));
                s
            })).unwrap();
            st.write_scores(part.iter().map(|i| Score::new(format!("t{i}"), "q", (i % 2) as f64, 5))).unwrap();
            st.commit().unwrap();
        }
        assert_eq!(st.segments().unwrap().iter().filter(|s| s.index == "traces").count(), 3);
        let low = || ScoreFilter { name: "q".into(), max: Some(0.3), ..Default::default() };
        let one = TraceFilter { trace_id: Some("t6".into()), ..Default::default() };
        let user = TraceFilter { user_id: Some("u3".into()), ..Default::default() };
        let mut all = vec![];
        for (filter, join) in [(&one, ScoreJoin::Product), (&user, ScoreJoin::Product), (&one, ScoreJoin::Before)] {
            SCORE_JOIN.set(join);
            let q = TraceQuery { filter: filter.clone(), any_score: vec![low()], ..Default::default() };
            all.push(work(|| st.find_traces(&q).unwrap().count));
            let a = ScoreAggregateQuery { score: low(), traces: Some(filter.clone()), ..Default::default() };
            all.push(work(|| st.aggregate_scores(&a).unwrap()[0].count));
        }
        SCORE_JOIN.set(ScoreJoin::Product);
        println!("{traces} scored traces: {all:?}");
        assert!(all.iter().all(|(n, _)| *n == 1));
        all
    };
    let (small, large) = (of(300), of(6_000));
    TERM_FILES.set(None);
    assert_eq!(small[..4], large[..4]);
    // The control: the way of before holds the id of every scored trace, and this test sees it.
    assert_eq!((small[4].1[3], large[4].1[3]), (150, 3_000));
}

/// `STORE=<a store that no server has open> TRACE=<id, or none: the newest> USER=<id> SCORE=<name> WAY=before|all|few|product CASE=<name> N=<n> COLD=<1: ask the system what is in memory>`:
/// one call N times, for a count of its instructions by valgrind (N=20 less N=0). results/10wh-scores/count.sh.
#[test]
#[ignore = "a measurement"]
fn count() {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let st = Store::open(var("STORE"), Options { read_only: true, ..opts() }).unwrap();
    SCORE_JOIN.set(match &*var("WAY") {
        "before" => ScoreJoin::Before,
        "all" => ScoreJoin::All,
        "few" => ScoreJoin::Few,
        _ => ScoreJoin::Product,
    });
    // The files of the store count as in memory, whatever the other programs of the machine left there.
    TERM_FILES.set((var("COLD") != "1").then_some(|_| true));
    ID_SET_WALK.set(match &*var("WALK") {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    });
    let s = |max| ScoreFilter { name: var("SCORE"), max, ..Default::default() };
    let newest = || st.find_trace_ids(&TraceQuery { limit: 1, ..Default::default() }).unwrap().trace_ids.remove(0);
    let one = TraceFilter { trace_id: Some(if var("TRACE").is_empty() { newest() } else { var("TRACE") }), ..Default::default() };
    let user = TraceFilter { user_id: Some(var("USER")), ..Default::default() };
    let find = |filter: &TraceFilter, any_score| st.find_traces(&TraceQuery { filter: filter.clone(), any_score, ..Default::default() }).unwrap().count;
    let sum = |traces, group_by| st.aggregate_scores(&ScoreAggregateQuery { score: s(None), traces, group_by, ..Default::default() }).unwrap().iter().map(|r| r.count).sum::<u64>();
    let case = || match &*var("CASE") {
        "one-trace" => find(&one, vec![s(None)]),
        "one-user" => find(&user, vec![s(Some(0.3))]),
        "one-user-rare" => find(&user, vec![s(Some(0.0001))]),
        "all-low" => find(&TraceFilter::default(), vec![s(Some(0.3))]),
        "all" => find(&TraceFilter::default(), vec![s(None)]),
        "sum-user" => sum(Some(user.clone()), ScoreGroupBy::All),
        "sum-by-name" => sum(None, ScoreGroupBy::TraceField(TraceField::Name)),
        _ => find(&user, vec![]),
    };
    let (_, w) = work(&case);
    let t = std::time::Instant::now();
    let n: u32 = var("N").parse().unwrap_or(0);
    let answer = (0..n).map(|_| case()).last();
    println!("{} {}: answer {answer:?}, work {w:?}, wall {:?}, segments {}", var("CASE"), var("WAY"), t.elapsed() / n.max(1), st.segments().unwrap().iter().filter(|s| s.index == "traces").count());
}
